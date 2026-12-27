param(
  [Parameter(Mandatory = $true)]
  [string]$InstallerPath,
  [Parameter(Mandatory = $true)]
  [string]$ExpectedVersion
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$installerFull = [System.IO.Path]::GetFullPath($InstallerPath)
if (-not (Test-Path $installerFull)) {
  throw "Installer not found: $installerFull"
}

$testDir = Join-Path ([System.IO.Path]::GetTempPath()) ("pos-inno-verify-" + [guid]::NewGuid().ToString("N"))
$programDataRoot = Join-Path $env:ProgramData "POS System"

try {
  Write-Host "1/4 Running silent install into $testDir..."
  $proc = Start-Process -FilePath $installerFull -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=`"$testDir`"" -Wait -PassThru
  if ($proc.ExitCode -ne 0) {
    throw "Silent install failed with exit code $($proc.ExitCode)"
  }

  Write-Host "2/4 Verifying installed multi-folder layout and ProgramData directories..."
  $expectedFiles = @(
    "pos-desktop.exe",
    "unins000.exe",
    "bin\pos-cli.exe",
    "runtime\postgres\bin\postgres.exe",
    "runtime\postgres\bin\pg_ctl.exe",
    "runtime\postgres\bin\initdb.exe",
    "runtime\postgres\bin\psql.exe",
    "runtime\postgres\bin\pg_dump.exe",
    "runtime\postgres\bin\pg_restore.exe",
    "runtime\postgres\lib\pg_trgm.dll",
    "frontend\index.html",
    "frontend\splash.html",
    "frontend\recovery.html",
    "migrations\20260101000001_initial_schema.sql",
    "docs\README.md",
    "docs\INSTALLATION.md"
  )
  foreach ($rel in $expectedFiles) {
    $full = Join-Path $testDir $rel
    if (-not (Test-Path $full)) {
      throw "Missing installed file: $rel ($full)"
    }
  }

  foreach ($sub in @("pgdata", "backups", "logs", "temp")) {
    $dataDir = Join-Path $programDataRoot $sub
    if (-not (Test-Path $dataDir)) {
      throw "Missing persistent data directory: $dataDir"
    }
  }

  Write-Host "3/4 Checking installed pos-cli.exe version..."
  $reported = (& (Join-Path $testDir "bin\pos-cli.exe") version).Trim()
  if ($LASTEXITCODE -ne 0) {
    throw "pos-cli.exe version failed with exit code $LASTEXITCODE"
  }
  if ($reported -ne $ExpectedVersion) {
    throw "Version mismatch: expected '$ExpectedVersion', got '$reported'"
  }
  Write-Host "pos-cli.exe version OK: $reported"

  Write-Host "4/4 Running silent uninstall and checking data preservation..."
  $uninst = Start-Process -FilePath (Join-Path $testDir "unins000.exe") -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -Wait -PassThru
  if ($uninst.ExitCode -ne 0) {
    throw "Silent uninstall failed with exit code $($uninst.ExitCode)"
  }
  Start-Sleep -Seconds 2
  if (Test-Path (Join-Path $testDir "pos-desktop.exe")) {
    throw "pos-desktop.exe still exists after uninstall!"
  }
  if (-not (Test-Path $programDataRoot)) {
    throw "Persistent data directory $programDataRoot was unexpectedly removed on uninstall!"
  }

  Write-Host "Inno Setup silent install, layout, CLI, and uninstall verification PASSED!"
} finally {
  if (Test-Path $testDir) {
    Remove-Item -Path $testDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
