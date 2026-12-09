<#
.SYNOPSIS
  Starts the NoteVoice.ai engine and gateway on Windows and opens the console.

.DESCRIPTION
  The engine runs in a hidden child process and is stopped when the gateway
  exits (Ctrl-C). Data lives in %LOCALAPPDATA%\NoteVoice unless
  NOTEVOICE_DATA_DIR is set. Nothing leaves this machine.

.PARAMETER NoBrowser
  Do not open http://127.0.0.1:17493 automatically.
.PARAMETER Port
  Gateway port (default 17493).
#>
[CmdletBinding()]
param(
    [string]$Root = (Get-Location).Path,
    [int]$Port = 17493,
    [switch]$NoBrowser
)

$ErrorActionPreference = "Stop"
$Root = (Resolve-Path $Root).Path
$VenvPython = Join-Path $Root "engine\.venv\Scripts\python.exe"
$Gateway = Join-Path $Root "target\release\notevoice-server.exe"
if (-not (Test-Path $Gateway)) { $Gateway = Join-Path $Root "target\debug\notevoice-server.exe" }

if (-not (Test-Path $VenvPython)) {
    throw "engine virtualenv missing — run .\scripts\windows\setup.ps1 first"
}
if (-not (Test-Path $Gateway)) {
    throw "gateway binary missing — run .\scripts\windows\setup.ps1 (or cargo build --workspace)"
}

if (-not $env:NOTEVOICE_DATA_DIR) {
    $env:NOTEVOICE_DATA_DIR = Join-Path $env:LOCALAPPDATA "NoteVoice"
}
New-Item -ItemType Directory -Force -Path $env:NOTEVOICE_DATA_DIR | Out-Null

if (-not $env:NOTEVOICE_ENGINE_URL) { $env:NOTEVOICE_ENGINE_URL = "http://127.0.0.1:17494" }
if (-not $env:NOTEVOICE_BIND) { $env:NOTEVOICE_BIND = "127.0.0.1:$Port" }
# The Python engine reads the port separately; keep the two in sync.
if (-not $env:NOTEVOICE_ENGINE_PORT) { $env:NOTEVOICE_ENGINE_PORT = "17494" }

Push-Location $Root
$engine = Start-Process -FilePath $VenvPython `
    -ArgumentList "-m", "notevoice_engine" `
    -WorkingDirectory $Root -PassThru -WindowStyle Hidden
try {
    Write-Host "engine starting on $env:NOTEVOICE_ENGINE_URL ..." -ForegroundColor Cyan
    $ready = $false
    for ($i = 0; $i -lt 80; $i++) {
        try {
            Invoke-RestMethod -Uri "$($env:NOTEVOICE_ENGINE_URL)/health" -TimeoutSec 2 | Out-Null
            $ready = $true
            break
        }
        catch { Start-Sleep -Milliseconds 250 }
    }
    if (-not $ready) { throw "engine did not become ready on $($env:NOTEVOICE_ENGINE_URL)" }
    Write-Host "engine ready" -ForegroundColor Green

    $console = "http://127.0.0.1:$Port/"
    Write-Host "console: $console"
    if (-not $NoBrowser) { Start-Process $console }

    & $Gateway
}
finally {
    if ($engine -and -not $engine.HasExited) {
        Stop-Process -Id $engine.Id -Force -ErrorAction SilentlyContinue
    }
    Pop-Location
}
