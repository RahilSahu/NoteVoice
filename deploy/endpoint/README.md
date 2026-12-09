# NoteVoice on endpoints (laptops and workstations)

There are three ways to put NoteVoice on an employee machine. Choose per machine.

| | Connected to the org server | Standalone desktop app | Docker endpoint |
| --- | --- | --- | --- |
| Runs models | on the server | on the laptop | in a local container |
| Works offline | no | yes | yes |
| Data lives | on the server (per-user isolated) | on the laptop | in a Docker volume |
| Best for | managed fleets, thin laptops | travelling staff, sensitive work | Linux workstations, VDI |

## 1. Windows app connected to the organisation server

Build or download `NoteVoice_0.3.0_x64-setup.exe`. Deploy it in the **user
context**, because it is a per-user install that needs no admin rights:

```powershell
.\windows\Install-NoteVoiceEndpoint.ps1 -Installer .\NoteVoice_0.3.0_x64-setup.exe `
    -ServerUrl https://notevoice.corp.example
```

Point the fleet at the server with a machine policy (admin or SYSTEM context).
Add the server's root CA if you used the internal CA:

```powershell
.\windows\Install-NoteVoiceEndpoint.ps1 -Installer .\NoteVoice_0.3.0_x64-setup.exe `
    -ServerUrl https://notevoice.corp.example -RootCaPath .\notevoice-root-ca.crt -Scope Machine
```

The app reads its server from, in order:

1. `NOTEVOICE_SERVER_URL` and `NOTEVOICE_SERVER_KEY` environment variables
2. `HKLM\SOFTWARE\Policies\NoteVoice\ServerUrl` (GPO/Intune), or
   `HKCU\SOFTWARE\Policies\NoteVoice\ServerUrl` and `ApiKey`
3. `%APPDATA%\ai.notevoice.desktop\server.json`:
   `{"url": "https://notevoice.corp.example", "api_key": "nv_…"}`
   (`~/.config/ai.notevoice.desktop/` on Linux,
   `~/Library/Application Support/ai.notevoice.desktop/` on macOS)

In this mode:

- The app starts no local engine. The window opens the server's console.
- `Ctrl+Shift+Space` dictation is transcribed by the server under the user's key.
- Meeting-app detection still runs locally.
- The server URL must be `https://`, so keys never travel in clear text.

Users sign in once with the key IT gave them, or IT pre-provisions it through
`ApiKey` or `server.json`.

## 2. Standalone desktop app (fully local)

Install the same `.exe`, `.dmg` or `.deb` with no server policy. The app runs
its own engine. Models download once from Models (or come from a model pack),
then everything works offline. See [docs/DESKTOP.md](../../docs/DESKTOP.md).

## 3. Docker endpoint

Linux workstation, using host networking on loopback only, with no key needed:

```bash
cd deploy/endpoint
docker compose up -d             # http://127.0.0.1:17493
```

Docker Desktop on Windows or macOS (a published loopback port and a local key):

```powershell
"NOTEVOICE_LOCAL_KEY=$(-join ((48..57)+(97..102) | Get-Random -Count 48 | % {[char]$_}))" | Out-File -Encoding ascii .env
docker compose -f docker-compose.desktop.yml up -d
```

Open http://127.0.0.1:17493 and sign in once with the key from `.env`.

For an air-gapped machine, bake models into the image with
`NOTEVOICE_PRELOAD=light docker compose build`, or import a model pack.
