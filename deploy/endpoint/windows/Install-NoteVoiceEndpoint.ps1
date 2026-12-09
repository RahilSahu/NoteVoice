<#
.SYNOPSIS
  Installs NoteVoice on a Windows endpoint and (optionally) connects it to the
  organisation's NoteVoice server. For Intune / SCCM / GPO startup scripts.

.DESCRIPTION
  * Installs NoteVoice_<version>_x64-setup.exe silently (per-user by default).
  * -ServerUrl writes the policy HKLM\SOFTWARE\Policies\NoteVoice\ServerUrl
    (machine, needs admin) or HKCU\... (-Scope User). The app then runs no
    local engine and uses the company server.
  * -RootCaPath imports the server's TLS root (e.g. Caddy's internal CA,
    notevoice-root-ca.crt from deploy/org/install.sh) into LocalMachine\Root.
  * -ApiKey stores the user's key in HKCU\SOFTWARE\Policies\NoteVoice\ApiKey
    (readable by that user and administrators only). Prefer letting users
    sign in once in the app instead of distributing keys by script.

.EXAMPLE
  # Machine-wide, run as SYSTEM/admin:
  .\Install-NoteVoiceEndpoint.ps1 -Installer .\NoteVoice_0.3.0_x64-setup.exe `
      -ServerUrl https://notevoice.corp.example -RootCaPath .\notevoice-root-ca.crt -Scope Machine

.EXAMPLE
  # Standalone, fully local and offline (no server):
  .\Install-NoteVoiceEndpoint.ps1 -Installer .\NoteVoice_0.3.0_x64-setup.exe
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)] [string] $Installer,
  [string] $ServerUrl,
  [string] $ApiKey,
  [string] $RootCaPath,
  [ValidateSet('User', 'Machine')] [string] $Scope = 'User',
  [string] $ExpectedSha256
)
$ErrorActionPreference = 'Stop'

function Test-Admin {
  $id = [Security.Principal.WindowsIdentity]::GetCurrent()
  (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if ($Installer -match '^https://') {
  $local = Join-Path $env:TEMP (Split-Path $Installer -Leaf)
  Invoke-WebRequest -Uri $Installer -OutFile $local -UseBasicParsing
  $Installer = $local
}
if (-not (Test-Path $Installer)) { throw "installer not found: $Installer" }
if ($ExpectedSha256) {
  $actual = (Get-FileHash -Algorithm SHA256 $Installer).Hash
  if ($actual -ne $ExpectedSha256.ToUpperInvariant()) { throw "installer checksum mismatch ($actual)" }
}

if ($ServerUrl) {
  $uri = [Uri]$ServerUrl
  if ($uri.Scheme -ne 'https' -and $uri.Host -notin @('localhost', '127.0.0.1')) {
    throw 'ServerUrl must be https:// so API keys never travel in clear text'
  }
}

if ($RootCaPath) {
  if (-not (Test-Admin)) { throw '-RootCaPath needs an elevated (admin) session' }
  Import-Certificate -FilePath $RootCaPath -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
  Write-Host "Trusted root certificate imported from $RootCaPath"
}

Write-Host "Installing NoteVoice silently…"
$process = Start-Process -FilePath $Installer -ArgumentList '/S' -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "installer exited with code $($process.ExitCode)" }

if ($ServerUrl) {
  if ($Scope -eq 'Machine') {
    if (-not (Test-Admin)) { throw '-Scope Machine needs an elevated (admin) session' }
    $key = 'HKLM:\SOFTWARE\Policies\NoteVoice'
  } else {
    $key = 'HKCU:\SOFTWARE\Policies\NoteVoice'
  }
  New-Item -Path $key -Force | Out-Null
  Set-ItemProperty -Path $key -Name ServerUrl -Value $uri.GetLeftPart([UriPartial]::Authority)
  Write-Host "NoteVoice will use $($uri.GetLeftPart([UriPartial]::Authority)) ($Scope policy)"
}

if ($ApiKey) {
  $userKey = 'HKCU:\SOFTWARE\Policies\NoteVoice'
  New-Item -Path $userKey -Force | Out-Null
  Set-ItemProperty -Path $userKey -Name ApiKey -Value $ApiKey
  # Policies keys are not readable by other standard users by default.
  Write-Host 'API key stored for the current user'
}

Write-Host 'Done. NoteVoice starts from the Start menu; Ctrl+Shift+Space dictates into any app.'
