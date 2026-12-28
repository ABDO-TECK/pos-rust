param(
  [Parameter(Mandatory = $true)]
  [string]$Version,
  [string]$CacheDir = "installer-cache",
  [string]$StagingDir = "installer-staging"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Download-WithRetry {
  param(
    [Parameter(Mandatory = $true)][string]$Url,
    [Parameter(Mandatory = $true)][string]$Destination,
    [int]$MaxAttempts = 3
  )
  if ((Test-Path $Destination) -and ((Get-Item $Destination).Length -gt 0)) {
    Write-Host "Using cached: $Destination ($([math]::Round((Get-Item $Destination).Length / 1MB, 2)) MB)"
    return
  }

  $parent = Split-Path -Parent $Destination
  if ($parent -and -not (Test-Path $parent)) {
    New-Item -ItemType Directory -Force -Path $parent | Out-Null
  }

  for ($attempt = 1; $attempt -le $MaxAttempts; $attempt++) {
    try {
      Write-Host "Downloading [$attempt/$MaxAttempts]: $Url"
      $tmpFile = "$Destination.download"
      if (Test-Path $tmpFile) { Remove-Item $tmpFile -Force }
      Invoke-WebRequest -Uri $Url -OutFile $tmpFile -UseBasicParsing -MaximumRedirection 10 -TimeoutSec 300
      if (-not (Test-Path $tmpFile) -or (Get-Item $tmpFile).Length -eq 0) {
        throw "Downloaded file is empty: $Url"
      }
      Move-Item -Path $tmpFile -Destination $Destination -Force
      Write-Host "Saved: $Destination ($([math]::Round((Get-Item $Destination).Length / 1MB, 2)) MB)"
      return
    } catch {
      Write-Warning "Attempt $attempt failed for ${Url}: $($_.Exception.Message)"
      if ($attempt -eq $MaxAttempts) { throw }
      Start-Sleep -Seconds (5 * $attempt)
    }
  }
}

$repoRoot = (Get-Location).Path
$cacheFull = [System.IO.Path]::GetFullPath((Join-Path $repoRoot $CacheDir))
$stagingFull = [System.IO.Path]::GetFullPath((Join-Path $repoRoot $StagingDir))

New-Item -ItemType Directory -Force -Path $cacheFull | Out-Null
if (Test-Path $stagingFull) {
  Remove-Item -Path $stagingFull -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $stagingFull | Out-Null

# 1. Download (or reuse cached) official prerequisites
$pgZipUrl = "https://get.enterprisedb.com/postgresql/postgresql-16.9-1-windows-x64-binaries.zip"
$vcRedistUrl = "https://aka.ms/vs/17/release/vc_redist.x64.exe"
$webView2Url = "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

$pgZipPath = Join-Path $cacheFull "postgresql-16.9-1-windows-x64-binaries.zip"
$vcRedistPath = Join-Path $cacheFull "vc_redist.x64.exe"
$webView2Path = Join-Path $cacheFull "MicrosoftEdgeWebview2Setup.exe"

Download-WithRetry -Url $pgZipUrl -Destination $pgZipPath
Download-WithRetry -Url $vcRedistUrl -Destination $vcRedistPath
Download-WithRetry -Url $webView2Url -Destination $webView2Path

# 2. Extract and aggressively trim portable PostgreSQL 16
$extractTemp = Join-Path ([System.IO.Path]::GetTempPath()) ("pos-pg16-extract-" + [guid]::NewGuid().ToString("N"))
try {
  Write-Host "Extracting PostgreSQL 16 binaries..."
  Expand-Archive -Path $pgZipPath -DestinationPath $extractTemp -Force
  $pgSrc = Join-Path $extractTemp "pgsql"
  if (-not (Test-Path $pgSrc)) {
    throw "Expected 'pgsql' folder inside PostgreSQL archive at $pgSrc"
  }

  $pgDest = Join-Path $stagingFull "runtime\postgres"
  $pgDestBin = Join-Path $pgDest "bin"
  $pgDestLib = Join-Path $pgDest "lib"
  $pgDestShare = Join-Path $pgDest "share"
  New-Item -ItemType Directory -Force -Path $pgDestBin, $pgDestLib, $pgDestShare | Out-Null

  $keepExes = @(
    "postgres.exe",
    "pg_ctl.exe",
    "initdb.exe",
    "psql.exe",
    "pg_dump.exe",
    "pg_restore.exe",
    "pg_isready.exe"
  )
  foreach ($exe in $keepExes) {
    $srcExe = Join-Path (Join-Path $pgSrc "bin") $exe
    if (Test-Path $srcExe) {
      Copy-Item -Path $srcExe -Destination $pgDestBin -Force
    }
  }
  Get-ChildItem -Path (Join-Path $pgSrc "bin") -Filter "*.dll" -File | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $pgDestBin -Force
  }

  # Copy all runtime extension DLLs (keeps pg_trgm.dll, plpgsql.dll, utf8_and_*.dll, etc.)
  Get-ChildItem -Path (Join-Path $pgSrc "lib") -Filter "*.dll" -File | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $pgDestLib -Force
  }

  # Copy share directory excluding man/doc and trimming locales except ar*/en*
  $srcShare = Join-Path $pgSrc "share"
  Get-ChildItem -Path $srcShare | ForEach-Object {
    if ($_.Name -in @("man", "doc")) { return }
    $target = Join-Path $pgDestShare $_.Name
    if ($_.PSIsContainer) {
      Copy-Item -Path $_.FullName -Destination $target -Recurse -Force
    } else {
      Copy-Item -Path $_.FullName -Destination $target -Force
    }
  }

  $localeDir = Join-Path $pgDestShare "locale"
  if (Test-Path $localeDir) {
    Get-ChildItem -Path $localeDir -Directory | ForEach-Object {
      if ($_.Name -notlike "ar*" -and $_.Name -notlike "en*") {
        Remove-Item -Path $_.FullName -Recurse -Force
      }
    }
  }
} finally {
  if (Test-Path $extractTemp) {
    Remove-Item -Path $extractTemp -Recurse -Force -ErrorAction SilentlyContinue
  }
}

# 3. Copy application layout
Write-Host "Staging POS Desktop v$Version payload..."
New-Item -ItemType Directory -Force -Path `
  (Join-Path $stagingFull "bin"), `
  (Join-Path $stagingFull "frontend"), `
  (Join-Path $stagingFull "migrations"), `
  (Join-Path $stagingFull "docs"), `
  (Join-Path $stagingFull "prerequisites") | Out-Null

Copy-Item -Path "target\release\pos-desktop.exe" -Destination (Join-Path $stagingFull "pos-desktop.exe") -Force
Copy-Item -Path "target\release\pos-cli.exe" -Destination (Join-Path $stagingFull "bin\pos-cli.exe") -Force

# Bundle the REAL standalone xdelta3.exe (never the Chocolatey shim under \chocolatey\bin\)
# so existing desktop installations can apply verified Binary Delta updates locally & online.
function Resolve-StandaloneXdelta3 {
  $chocoLib = "C:\ProgramData\chocolatey\lib\xdelta3"
  if (Test-Path $chocoLib) {
    $candidates = @(
      Get-ChildItem -Path $chocoLib -Recurse -File -Filter "xdelta3*.exe" -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch "\\chocolatey\\bin\\" -and $_.Length -gt 65536 } |
        Sort-Object Length -Descending
    )
    if ($candidates.Count -gt 0) {
      return $candidates[0].FullName
    }
  }
  if ((Test-Path "C:\Program Files\xdelta3\xdelta3.exe") -and ((Get-Item "C:\Program Files\xdelta3\xdelta3.exe").Length -gt 65536)) {
    return "C:\Program Files\xdelta3\xdelta3.exe"
  }
  $cmd = Get-Command "xdelta3" -ErrorAction SilentlyContinue
  if ($cmd -and ($cmd.Source -notmatch "\\chocolatey\\bin\\") -and ((Get-Item $cmd.Source).Length -gt 65536)) {
    return $cmd.Source
  }
  return $null
}

$xdeltaPath = Resolve-StandaloneXdelta3
if (-not $xdeltaPath) {
  Write-Host "Standalone xdelta3.exe not found, installing via Chocolatey..."
  choco install xdelta3 -y --no-progress | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "Failed to install xdelta3" }
  $xdeltaPath = Resolve-StandaloneXdelta3
}
if (-not $xdeltaPath -or -not (Test-Path $xdeltaPath)) {
  throw "Could not locate standalone xdelta3.exe (refusing to bundle Chocolatey shim)!"
}
$bundledXdelta = Join-Path $stagingFull "bin\xdelta3.exe"
Copy-Item -Path $xdeltaPath -Destination $bundledXdelta -Force
$bundledSize = (Get-Item $bundledXdelta).Length
if ($bundledSize -le 65536) {
  throw "Bundled bin\xdelta3.exe is suspiciously small ($bundledSize bytes) — refusing to package shim!"
}
$xdProc = Start-Process -FilePath $bundledXdelta -ArgumentList "-V" -NoNewWindow -Wait -PassThru
if ($xdProc.ExitCode -ne 0) {
  throw "Bundled bin\xdelta3.exe failed standalone '-V' check (exit code $($xdProc.ExitCode))!"
}
Write-Host "Bundled standalone xdelta3.exe from $xdeltaPath ($bundledSize bytes)"
Copy-Item -Path "frontend\dist\*" -Destination (Join-Path $stagingFull "frontend") -Recurse -Force
Copy-Item -Path "migrations\*.sql" -Destination (Join-Path $stagingFull "migrations") -Force
Copy-Item -Path "README.md" -Destination (Join-Path $stagingFull "docs\README.md") -Force
Copy-Item -Path "docs\INSTALLATION.md" -Destination (Join-Path $stagingFull "docs\INSTALLATION.md") -Force
Copy-Item -Path $vcRedistPath -Destination (Join-Path $stagingFull "prerequisites\vc_redist.x64.exe") -Force
Copy-Item -Path $webView2Path -Destination (Join-Path $stagingFull "prerequisites\MicrosoftEdgeWebview2Setup.exe") -Force

# 4. Verify critical files
$requiredFiles = @(
  "pos-desktop.exe",
  "bin\pos-cli.exe",
  "bin\xdelta3.exe",
  "runtime\postgres\bin\postgres.exe",
  "runtime\postgres\bin\initdb.exe",
  "runtime\postgres\bin\pg_ctl.exe",
  "runtime\postgres\bin\psql.exe",
  "runtime\postgres\bin\pg_dump.exe",
  "runtime\postgres\bin\pg_restore.exe",
  "runtime\postgres\lib\pg_trgm.dll",
  "frontend\index.html",
  "migrations\20260101000001_initial_schema.sql",
  "prerequisites\vc_redist.x64.exe",
  "prerequisites\MicrosoftEdgeWebview2Setup.exe"
)

foreach ($rel in $requiredFiles) {
  $full = Join-Path $stagingFull $rel
  if (-not (Test-Path $full)) {
    throw "Missing required staged file: $rel"
  }
}

# 5. Size breakdown summary
Write-Host "`n=== Staged Payload Size Breakdown ==="
Get-ChildItem -Path $stagingFull | Sort-Object Name | ForEach-Object {
  if ($_.PSIsContainer) {
    $bytes = (Get-ChildItem -Path $_.FullName -Recurse -File | Measure-Object -Property Length -Sum).Sum
  } else {
    $bytes = $_.Length
  }
  "{0,-22} {1,8:N2} MB" -f $_.Name, ($bytes / 1MB)
}
$totalBytes = (Get-ChildItem -Path $stagingFull -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host ("{0,-22} {1,8:N2} MB" -f "TOTAL STAGED", ($totalBytes / 1MB))
