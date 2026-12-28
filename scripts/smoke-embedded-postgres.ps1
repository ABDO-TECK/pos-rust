param(
  [string]$StagingDir = "installer-staging",
  [int]$TimeoutSeconds = 150,
  [int]$Cycles = 3
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$stagingFull = [System.IO.Path]::GetFullPath($StagingDir)
$pgBin = Join-Path $stagingFull "runtime\postgres\bin"
$posCli = Join-Path $stagingFull "bin\pos-cli.exe"

foreach ($p in @(
  (Join-Path $pgBin "initdb.exe"),
  (Join-Path $pgBin "pg_ctl.exe"),
  (Join-Path $pgBin "psql.exe"),
  $posCli
)) {
  if (-not (Test-Path $p)) {
    throw "Required smoke-test binary missing: $p"
  }
}

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("pos-pg-smoke-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $workDir | Out-Null

$prevDbUrl = $env:DATABASE_URL
$prevPgBin = $env:POS_PG_BIN_DIR

try {
  Write-Host "1/3 Checking pos-cli version and status..."
  & $posCli version
  if ($LASTEXITCODE -ne 0) { throw "pos-cli version failed" }
  & $posCli status
  if ($LASTEXITCODE -ne 0) { throw "pos-cli status failed" }

  Write-Host "2/3 Running Rust ManagedPostgres smoke-embedded (cold start, orphan recovery, stale PID, $Cycles cycles, watchdog=${TimeoutSeconds}s)..."
  $env:DATABASE_URL = ""
  $env:POS_PG_BIN_DIR = $pgBin

  $psi = [System.Diagnostics.ProcessStartInfo]::new()
  $psi.FileName = $posCli
  $psi.Arguments = "smoke-embedded --root=`"$workDir`" --cycles=$Cycles"
  $psi.UseShellExecute = $false
  $psi.CreateNoWindow = $true
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true

  $proc = [System.Diagnostics.Process]::Start($psi)
  $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
  $stderrTask = $proc.StandardError.ReadToEndAsync()

  if (-not $proc.WaitForExit($TimeoutSeconds * 1000)) {
    try { $proc.Kill($true) } catch { try { $proc.Kill() } catch {} }
    throw "WATCHDOG TIMEOUT: pos-cli smoke-embedded hung for over ${TimeoutSeconds}s!"
  }

  $stdout = $stdoutTask.GetAwaiter().GetResult()
  $stderr = $stderrTask.GetAwaiter().GetResult()
  if ($stdout) { Write-Host $stdout }
  if ($stderr) { Write-Host $stderr }

  if ($proc.ExitCode -ne 0) {
    $pgLog = Join-Path $workDir "data\logs\postgres.log"
    if (Test-Path $pgLog) {
      Write-Host "=== postgres.log ==="
      Get-Content $pgLog | Write-Host
    }
    throw "pos-cli smoke-embedded failed with exit code $($proc.ExitCode)"
  }

  Write-Host "3/3 Embedded PostgreSQL 16 ManagedPostgres smoke & stress test PASSED!"
} finally {
  $env:DATABASE_URL = $prevDbUrl
  $env:POS_PG_BIN_DIR = $prevPgBin
  # Safety cleanup in case a test left postgres running on failure
  $pgData = Join-Path $workDir "data\pgdata"
  if (Test-Path (Join-Path $pgData "postmaster.pid")) {
    try {
      & (Join-Path $pgBin "pg_ctl.exe") -D $pgData -m immediate stop | Out-Null
    } catch {}
  }
  if (Test-Path $workDir) {
    Remove-Item -Path $workDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
