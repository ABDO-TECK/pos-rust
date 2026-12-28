param(
  [Parameter(Mandatory = $true)]
  [string]$Version,
  [Parameter(Mandatory = $true)]
  [string]$Channel,
  [string]$StagingDir = "installer-staging",
  [string]$OutputDir = "release-artifacts",
  [string]$Repo = "ABDO-TECK/pos-rust"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Ensure-Tool {
  param(
    [Parameter(Mandatory = $true)][string]$CommandName,
    [Parameter(Mandatory = $true)][string]$ChocoPackage,
    [string[]]$FallbackPaths = @()
  )
  $found = Get-Command $CommandName -ErrorAction SilentlyContinue
  if ($found) { return $found.Source }

  foreach ($candidate in $FallbackPaths) {
    if (Test-Path $candidate) { return $candidate }
  }

  Write-Host "$CommandName not found, installing $ChocoPackage via Chocolatey..."
  choco install $ChocoPackage -y --no-progress | Out-Host
  if ($LASTEXITCODE -ne 0) {
    throw "Failed to install $ChocoPackage"
  }

  # Refresh PATH for current session
  $machinePath = [System.Environment]::GetEnvironmentVariable("Path", "Machine")
  $userPath = [System.Environment]::GetEnvironmentVariable("Path", "User")
  $env:Path = "$machinePath;$userPath"

  $found = Get-Command $CommandName -ErrorAction SilentlyContinue
  if ($found) { return $found.Source }
  foreach ($candidate in $FallbackPaths) {
    if (Test-Path $candidate) { return $candidate }
  }
  throw "Could not locate $CommandName after installing $ChocoPackage"
}

function Parse-SemVerKey {
  param([string]$TagOrVersion)
  $clean = $TagOrVersion.Trim().TrimStart("v")
  $parts = $clean -split "-", 2
  $core = $parts[0] -split "\."
  if ($core.Count -ne 3) { return $null }
  $maj = 0; $min = 0; $pat = 0
  if (-not ([int]::TryParse($core[0], [ref]$maj) -and [int]::TryParse($core[1], [ref]$min) -and [int]::TryParse($core[2], [ref]$pat))) {
    return $null
  }
  $pre = if ($parts.Count -gt 1) { $parts[1] } else { $null }
  return [PSCustomObject]@{
    Major = $maj
    Minor = $min
    Patch = $pat
    Pre   = $pre
    Raw   = $clean
  }
}

function Compare-SemVer {
  param($A, $B)
  if ($A.Major -ne $B.Major) { return $A.Major.CompareTo($B.Major) }
  if ($A.Minor -ne $B.Minor) { return $A.Minor.CompareTo($B.Minor) }
  if ($A.Patch -ne $B.Patch) { return $A.Patch.CompareTo($B.Patch) }
  if ($null -eq $A.Pre -and $null -eq $B.Pre) { return 0 }
  if ($null -eq $A.Pre) { return 1 }
  if ($null -eq $B.Pre) { return -1 }

  $ap = $A.Pre -split "\."
  $bp = $B.Pre -split "\."
  $len = [Math]::Min($ap.Count, $bp.Count)
  for ($i = 0; $i -lt $len; $i++) {
    $an = 0; $bn = 0
    $aIsNum = [int]::TryParse($ap[$i], [ref]$an)
    $bIsNum = [int]::TryParse($bp[$i], [ref]$bn)
    if ($aIsNum -and $bIsNum) {
      if ($an -ne $bn) { return $an.CompareTo($bn) }
    } elseif ($aIsNum) {
      return -1
    } elseif ($bIsNum) {
      return 1
    } else {
      $cmp = [string]::CompareOrdinal($ap[$i], $bp[$i])
      if ($cmp -ne 0) { return $cmp }
    }
  }
  return $ap.Count.CompareTo($bp.Count)
}

function Get-FileSha256Hex {
  param([string]$FilePath)
  return (Get-FileHash -Algorithm SHA256 -Path $FilePath).Hash.ToLowerInvariant()
}

function Get-DirectoryManifestHash {
  param([string]$DirPath)
  if (-not (Test-Path $DirPath)) { return $null }
  $root = (Resolve-Path $DirPath).Path.TrimEnd("\") + "\"
  $lines = Get-ChildItem -Path $DirPath -Recurse -File | Sort-Object FullName | ForEach-Object {
    $rel = $_.FullName.Substring($root.Length).Replace("\", "/")
    $hash = Get-FileSha256Hex -FilePath $_.FullName
    "$rel|$($_.Length)|$hash"
  }
  $combined = ($lines -join "`n")
  $bytes = [System.Text.Encoding]::UTF8.GetBytes($combined)
  $sha = [System.Security.Cryptography.SHA256]::Create()
  try {
    return ([System.BitConverter]::ToString($sha.ComputeHash($bytes))).Replace("-", "").ToLowerInvariant()
  } finally {
    $sha.Dispose()
  }
}

$xdelta3 = Ensure-Tool -CommandName "xdelta3" -ChocoPackage "xdelta3" -FallbackPaths @(
  "C:\ProgramData\chocolatey\bin\xdelta3.exe",
  "C:\Program Files\xdelta3\xdelta3.exe"
)
$zstd = Ensure-Tool -CommandName "zstd" -ChocoPackage "zstandard" -FallbackPaths @(
  "C:\ProgramData\chocolatey\bin\zstd.exe",
  "C:\Program Files\zstd\zstd.exe"
)
Write-Host "Using xdelta3: $xdelta3"
Write-Host "Using zstd:    $zstd"

$repoRoot = (Get-Location).Path
$stagingFull = [System.IO.Path]::GetFullPath((Join-Path $repoRoot $StagingDir))
$outFull = [System.IO.Path]::GetFullPath((Join-Path $repoRoot $OutputDir))
New-Item -ItemType Directory -Force -Path $outFull | Out-Null

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("pos-delta-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $workDir | Out-Null

try {
  # 1. Pack deterministic tar of current app payload & compress with zstd -19
  $newTar = Join-Path $workDir "new-payload.tar"
  Write-Host "Packing deterministic app payload from $stagingFull..."
  node scripts/pack-app-payload.mjs --src $stagingFull --out $newTar | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "pack-app-payload.mjs failed for current build" }
  node scripts/pack-app-payload.mjs --verify $newTar | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "Deterministic tar verification failed for current build" }

  $newTarSize = (Get-Item $newTar).Length
  $newTarSha = Get-FileSha256Hex -FilePath $newTar

  $payloadFileName = "POS-Desktop-AppPayload-$Version-x64.tar.zst"
  $payloadPath = Join-Path $outFull $payloadFileName
  Write-Host "Compressing app payload with zstd -19 -> $payloadFileName"
  & $zstd -19 -f -q $newTar -o $payloadPath
  if ($LASTEXITCODE -ne 0) { throw "zstd compression failed" }
  $payloadSize = (Get-Item $payloadPath).Length
  $payloadSha = Get-FileSha256Hex -FilePath $payloadPath

  # 2. Compute embedded PostgreSQL runtime fingerprint
  $pgRuntimeHash = Get-DirectoryManifestHash -DirPath (Join-Path $stagingFull "runtime\postgres")

  # 3. Locate previous release strictly lower than $Version
  $curVer = Parse-SemVerKey -TagOrVersion $Version
  if ($null -eq $curVer) { throw "Invalid current SemVer: $Version" }

  $prevRelease = $null
  $ghAvailable = $null -ne (Get-Command "gh" -ErrorAction SilentlyContinue)
  if ($ghAvailable) {
    try {
      $releasesJson = & gh release list --repo $Repo --limit 30 --json tagName,isDraft,isPrerelease 2>$null
      if ($LASTEXITCODE -eq 0 -and $releasesJson) {
        $allReleases = $releasesJson | ConvertFrom-Json
        $candidates = @()
        foreach ($rel in $allReleases) {
          if ($rel.isDraft) { continue }
          $v = Parse-SemVerKey -TagOrVersion $rel.tagName
          if ($null -eq $v) { continue }
          if ((Compare-SemVer $v $curVer) -lt 0) {
            $candidates += [PSCustomObject]@{
              Tag    = $rel.tagName
              VerObj = $v
              Ver    = $v.Raw
            }
          }
        }
        if ($candidates.Count -gt 0) {
          $prevRelease = $candidates[0]
          for ($i = 1; $i -lt $candidates.Count; $i++) {
            if ((Compare-SemVer $candidates[$i].VerObj $prevRelease.VerObj) -gt 0) {
              $prevRelease = $candidates[$i]
            }
          }
        }
      }
    } catch {
      Write-Warning "Could not query previous releases via gh: $($_.Exception.Message)"
    }
  }

  $deltaMeta = $null
  if ($null -ne $prevRelease) {
    $prevTag = $prevRelease.Tag
    $prevVer = $prevRelease.Ver
    Write-Host "Found previous release for binary delta base: $prevTag ($prevVer)"

    $prevTar = Join-Path $workDir "prev-payload.tar"
    $prevDownloadDir = Join-Path $workDir "prev-dl"
    New-Item -ItemType Directory -Force -Path $prevDownloadDir | Out-Null

    $prevPayloadName = "POS-Desktop-AppPayload-$prevVer-x64.tar.zst"
    & gh release download $prevTag --repo $Repo --pattern $prevPayloadName --dir $prevDownloadDir 2>$null
    $prevZst = Join-Path $prevDownloadDir $prevPayloadName

    if ((Test-Path $prevZst) -and ((Get-Item $prevZst).Length -gt 0)) {
      Write-Host "Using previous AppPayload asset: $prevPayloadName"
      & $zstd -d -f -q $prevZst -o $prevTar
      if ($LASTEXITCODE -ne 0) { throw "Failed to decompress $prevPayloadName" }
    } else {
      # Fallback for upgrading from pre-delta releases (e.g., v0.1.0-beta.1)
      $prevSetupName = "POS-Desktop-Setup-$prevVer-x64.exe"
      Write-Host "Previous AppPayload not found; falling back to $prevSetupName"
      & gh release download $prevTag --repo $Repo --pattern $prevSetupName --dir $prevDownloadDir
      if ($LASTEXITCODE -ne 0) { throw "Could not download previous setup $prevSetupName from $prevTag" }
      $prevSetupPath = Join-Path $prevDownloadDir $prevSetupName
      $prevExtractDir = Join-Path $workDir "prev-install"
      New-Item -ItemType Directory -Force -Path $prevExtractDir | Out-Null

      $installProc = Start-Process -FilePath $prevSetupPath -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=`"$prevExtractDir`"" -Wait -PassThru
      if ($installProc.ExitCode -ne 0) {
        throw "Silent install of previous release $prevSetupName failed with exit code $($installProc.ExitCode)"
      }
      try {
        node scripts/pack-app-payload.mjs --src $prevExtractDir --out $prevTar | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "Failed to pack previous installed payload" }
      } finally {
        $uninstExe = Join-Path $prevExtractDir "unins000.exe"
        if (Test-Path $uninstExe) {
          Start-Process -FilePath $uninstExe -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -Wait | Out-Null
        }
      }
    }

    node scripts/pack-app-payload.mjs --verify $prevTar | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Previous tar verification failed" }

    $prevTarSha = Get-FileSha256Hex -FilePath $prevTar
    $deltaFileName = "POS-Desktop-Delta-$prevVer-to-$Version-x64.xdelta"
    $deltaPath = Join-Path $outFull $deltaFileName

    Write-Host "Generating xdelta3 binary delta -> $deltaFileName"
    & $xdelta3 -9 -e -f -s $prevTar $newTar $deltaPath
    if ($LASTEXITCODE -ne 0) { throw "xdelta3 delta generation failed" }

    # MANDATORY round-trip verification
    $reconstructed = Join-Path $workDir "reconstructed.tar"
    Write-Host "Verifying round-trip xdelta3 reconstruction..."
    & $xdelta3 -d -f -s $prevTar $deltaPath $reconstructed
    if ($LASTEXITCODE -ne 0) { throw "xdelta3 reconstruction failed!" }
    $reconstructedSha = Get-FileSha256Hex -FilePath $reconstructed
    if ($reconstructedSha -ne $newTarSha) {
      throw "CRITICAL: Binary delta round-trip SHA-256 mismatch! expected=$newTarSha got=$reconstructedSha"
    }
    Write-Host "Binary delta round-trip SHA-256 VERIFIED: $reconstructedSha"

    $deltaSize = (Get-Item $deltaPath).Length
    $deltaSha = Get-FileSha256Hex -FilePath $deltaPath
    $setupPathRef = Join-Path $outFull "POS-Desktop-Setup-$Version-x64.exe"
    $fullSizeRef = if (Test-Path $setupPathRef) { (Get-Item $setupPathRef).Length } else { $newTarSize }
    $savings = if ($fullSizeRef -gt 0) { [math]::Round((1 - ($deltaSize / $fullSizeRef)) * 100, 2) } else { 0.0 }

    $deltaMeta = [ordered]@{
      from_version      = $prevVer
      from_tag          = $prevTag
      format            = "xdelta3-vcdiff"
      filename          = $deltaFileName
      size              = $deltaSize
      sha256            = $deltaSha
      source_tar_sha256 = $prevTarSha
      target_tar_sha256 = $newTarSha
      savings_percent   = $savings
      url               = "https://github.com/$Repo/releases/download/v$Version/$deltaFileName"
    }
  } else {
    Write-Warning "No previous published release found; binary_delta will be null in update-manifest.json."
  }

  # 4. Build update-manifest.json covering BOTH Full Setup (new users) and Binary Delta (existing users)
  $setupFileName = "POS-Desktop-Setup-$Version-x64.exe"
  $setupFullPath = Join-Path $outFull $setupFileName
  if (-not (Test-Path $setupFullPath)) {
    throw "Full setup installer not found: $setupFullPath"
  }
  $cliPath = Join-Path $outFull "pos-cli.exe"
  if (-not (Test-Path $cliPath)) {
    throw "pos-cli.exe not found in $outFull"
  }

  $tag = "v$Version"
  $manifest = [ordered]@{
    schema_version          = 1
    version                 = $Version
    channel                 = $Channel
    tag                     = $tag
    generated_at            = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    runtime_postgres_sha256 = $pgRuntimeHash
    full_installer          = [ordered]@{
      filename = $setupFileName
      size     = (Get-Item $setupFullPath).Length
      sha256   = Get-FileSha256Hex -FilePath $setupFullPath
      url      = "https://github.com/$Repo/releases/download/$tag/$setupFileName"
    }
    app_payload             = [ordered]@{
      filename                = $payloadFileName
      size                    = $payloadSize
      sha256                  = $payloadSha
      uncompressed_tar_sha256 = $newTarSha
      uncompressed_tar_size   = $newTarSize
      url                     = "https://github.com/$Repo/releases/download/$tag/$payloadFileName"
    }
    binary_delta            = $deltaMeta
    cli                     = [ordered]@{
      filename = "pos-cli.exe"
      size     = (Get-Item $cliPath).Length
      sha256   = Get-FileSha256Hex -FilePath $cliPath
      url      = "https://github.com/$Repo/releases/download/$tag/pos-cli.exe"
    }
  }

  $manifestPath = Join-Path $outFull "update-manifest.json"
  $manifest | ConvertTo-Json -Depth 6 | Set-Content -Path $manifestPath -Encoding utf8
  Write-Host "Wrote $manifestPath"
} finally {
  if (Test-Path $workDir) {
    Remove-Item -Path $workDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
