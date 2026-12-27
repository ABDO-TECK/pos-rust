param(
  [string]$StagingDir = "installer-staging"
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
$pgData = Join-Path $workDir "pgdata"
$pgLog = Join-Path $workDir "postgres.log"
$pwFile = Join-Path $workDir "pg.pw"
$password = "SmokeTestPg!2026"
$user = "pos_app"
$dbName = "pos_db"

New-Item -ItemType Directory -Force -Path $workDir | Out-Null
[System.IO.File]::WriteAllText($pwFile, "$password`n", [System.Text.Encoding]::ASCII)

# Pick a free loopback port
$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
$listener.Stop()

$started = $false
$prevDbUrl = $env:DATABASE_URL
$prevPgPw = $env:PGPASSWORD
try {
  Write-Host "1/6 initdb (UTF8, --no-locale, scram-sha-256)..."
  & (Join-Path $pgBin "initdb.exe") -D $pgData -U $user --pwfile $pwFile --encoding=UTF8 --no-locale --auth=scram-sha-256
  if ($LASTEXITCODE -ne 0) { throw "initdb failed with exit code $LASTEXITCODE" }
  Remove-Item -Path $pwFile -Force -ErrorAction SilentlyContinue

  Write-Host "2/6 pg_ctl start on 127.0.0.1:$port..."
  $opts = "-h 127.0.0.1 -p $port -c listen_addresses=127.0.0.1"
  & (Join-Path $pgBin "pg_ctl.exe") -D $pgData -l $pgLog -o $opts -w start
  if ($LASTEXITCODE -ne 0) {
    if (Test-Path $pgLog) { Get-Content $pgLog | Write-Host }
    throw "pg_ctl start failed with exit code $LASTEXITCODE"
  }
  $started = $true

  Write-Host "3/6 Creating database '$dbName'..."
  $env:PGPASSWORD = $password
  & (Join-Path $pgBin "psql.exe") -h 127.0.0.1 -p $port -U $user -d postgres -v ON_ERROR_STOP=1 -c "CREATE DATABASE `"$dbName`";"
  if ($LASTEXITCODE -ne 0) { throw "CREATE DATABASE failed with exit code $LASTEXITCODE" }

  Write-Host "4/6 Running pos-cli migrate + seed + initialize-admin..."
  $env:DATABASE_URL = "postgres://${user}:${password}@127.0.0.1:${port}/${dbName}"
  & $posCli version
  if ($LASTEXITCODE -ne 0) { throw "pos-cli version failed" }
  & $posCli migrate
  if ($LASTEXITCODE -ne 0) { throw "pos-cli migrate failed (check pg_trgm.dll and migrations)" }
  & $posCli seed
  if ($LASTEXITCODE -ne 0) { throw "pos-cli seed failed" }
  & $posCli initialize-admin
  if ($LASTEXITCODE -ne 0) { throw "pos-cli initialize-admin failed" }

  Write-Host "5/6 Verifying schema and processing maintenance jobs..."
  & $posCli verify-db
  if ($LASTEXITCODE -ne 0) { throw "pos-cli verify-db failed" }
  & $posCli process-jobs
  if ($LASTEXITCODE -ne 0) { throw "pos-cli process-jobs failed" }

  Write-Host "6/6 Embedded trimmed PostgreSQL 16 smoke test PASSED!"
} finally {
  if ($started) {
    Write-Host "Stopping temporary embedded PostgreSQL..."
    & (Join-Path $pgBin "pg_ctl.exe") -D $pgData -m fast -w stop | Out-Null
  }
  $env:DATABASE_URL = $prevDbUrl
  $env:PGPASSWORD = $prevPgPw
  if (Test-Path $workDir) {
    Remove-Item -Path $workDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
