<#
.SYNOPSIS
  Builds NoteVoice.ai on Windows: C++ audio core, Python engine venv, Rust binaries.

.DESCRIPTION
  Run from the repository root (or pass -Root). Everything stays on this machine:
  the script only uses the toolchain you already have plus the Python package
  index you point it at (default: public PyPI, override with -PipIndexUrl for an
  internal mirror).

.PARAMETER SkipNative
  Skip the CMake build of the C++ audio core.
.PARAMETER Venv
  Python virtualenv path. Default: engine\.venv
#>
[CmdletBinding()]
param(
    [string]$Root = (Get-Location).Path,
    [switch]$SkipNative,
    [string]$PipIndexUrl = "",
    [string]$Venv = ""
)

$ErrorActionPreference = "Stop"
$Root = (Resolve-Path $Root).Path
if (-not $Venv) { $Venv = Join-Path $Root "engine\.venv" }
$VenvPython = Join-Path $Venv "Scripts\python.exe"

function Need([string]$Command, [string]$Hint) {
    if (-not (Get-Command $Command -ErrorAction SilentlyContinue)) {
        throw "$Command not found. $Hint"
    }
}

Need cargo "Install Rust: winget install Rustlang.Rustup (choose the MSVC toolchain)."
Need cmake "Install CMake: winget install Kitware.CMake"
Need python "Install Python 3.10+: winget install Python.Python.3.12"

Push-Location $Root
try {
    if (-not $SkipNative) {
        Write-Host "==> C++ audio core" -ForegroundColor Cyan
        cmake -S native -B native\build -DCMAKE_BUILD_TYPE=Release
        cmake --build native\build --config Release -j
        Write-Host "    native\build\Release\notevoice_audio.dll + notevoice-audio.exe"
    }

    Write-Host "==> Python engine virtualenv" -ForegroundColor Cyan
    if (-not (Test-Path $VenvPython)) {
        python -m venv $Venv
    }
    $pipArgs = @("install", "--quiet", "--upgrade", "pip")
    if ($PipIndexUrl) { $pipArgs += @("--index-url", $PipIndexUrl) }
    & $VenvPython @pipArgs
    $installArgs = @("install", "--quiet", "-e", "engine[dev]")
    if ($PipIndexUrl) { $installArgs += @("--index-url", $PipIndexUrl) }
    & $VenvPython @installArgs

    Write-Host "==> Rust gateway + CLI" -ForegroundColor Cyan
    cargo build --workspace --release

    Write-Host ""
    Write-Host "setup complete" -ForegroundColor Green
    Write-Host "  start:  .\scripts\windows\dev.ps1"
    Write-Host "  open:   http://127.0.0.1:17493"
    Write-Host "  data:   $env:LOCALAPPDATA\NoteVoice"
}
finally {
    Pop-Location
}
