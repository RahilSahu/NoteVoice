# Installing NoteVoice.ai

Choose the setup that matches you:

| # | Setup | Best for | Time |
| --- | --- | --- | --- |
| 1 | [Windows app](#1-windows-app) | one Windows PC | 5 min |
| 2 | [macOS / Linux app](#2-macos--linux-app) | one Mac or Linux PC | 5 min |
| 3 | [Docker, all-in-one](#3-docker-all-in-one) | one machine or a quick server | 15 min |
| 4 | [Organisation server](#4-organisation-server-docker) | a team or company | 30 min |
| 5 | [Employee laptops (endpoints)](#5-employee-laptops-endpoints) | connecting PCs to setup 4 | 5 min per PC |
| 6 | [From source](#6-from-source-developers) | developers | 20 min |

After installing, see **[INSTRUCTIONS.md](INSTRUCTIONS.md)** for how to use it.

**Hardware:** 8 GB RAM minimum (16 GB recommended) and 5 GB free disk for
models. A GPU is optional.

---

## 1. Windows app

**Needs:** Windows 10 or 11 (64-bit). No admin rights.

1. Get **`NoteVoice_0.3.0_x64-setup.exe`**. Optionally check its SHA-256
   against `SHA256SUMS.txt`:
   ```powershell
   Get-FileHash .\NoteVoice_0.3.0_x64-setup.exe -Algorithm SHA256
   ```
2. Double-click it. The installer isn't signed yet, so Windows SmartScreen
   may say *"Windows protected your PC"*. Click **More info → Run anyway**.
3. Click through the installer. It installs for your user only (about 480 MB).
4. Start **NoteVoice** from the Start menu. A tray icon appears near the
   clock.
5. The **setup screen** opens on first run:
   1. **Machine check:** it recommends a model tier for your PC.
   2. **Starter models:** click **Install**. This downloads about
      0.3–3 GB, once.
   3. **Privacy:** turn on **Offline mode** if nothing should ever leave
      the PC.
   4. **Test:** play a sample voice to confirm it works.
6. Done. Press **`Ctrl+Shift+Space`** in any app to dictate.

**Silent install** (for IT): `NoteVoice_0.3.0_x64-setup.exe /S`

**Uninstall:** Settings → Apps → NoteVoice → Uninstall. Your data stays in
`%LOCALAPPDATA%\ai.notevoice.desktop`; delete that folder to remove it.

> WebView2 is required and is already on Windows 10/11. If it is missing,
> the installer downloads it.

---

## 2. macOS / Linux app

Installers are built by the release workflow. Push a `v0.3.0` tag to GitHub,
or run `make desktop` on that OS.

**macOS:** open the `.dmg` and drag NoteVoice to Applications. Because the
app is unsigned, the first time you must right-click it and choose **Open**.
Allow microphone access when asked. For dictation paste, allow Accessibility
access: System Settings → Privacy & Security → Accessibility.

**Linux (Debian/Ubuntu):**
```bash
sudo apt install ./NoteVoice_0.3.0_amd64.deb     # pulls in ffmpeg and WebKitGTK
notevoice-desktop
```
Or use the AppImage: `chmod +x NoteVoice_*.AppImage && ./NoteVoice_*.AppImage`.

On first run, follow the same setup screen as on Windows.

---

## 3. Docker, all-in-one

Everything (engine, server, console) runs in one container.

**Needs:** Docker 24+.

```bash
unzip notevoice-ai-0.3.0.zip && cd notevoice
docker build -t notevoice:0.3.0 .                 # 10–20 min the first time

KEY=$(openssl rand -hex 24); echo "Your key: $KEY"
docker run -d --name notevoice --restart unless-stopped \
  -p 127.0.0.1:17493:17493 \
  -e NOTEVOICE_API_KEY="$KEY" \
  -v notevoice-data:/data \
  notevoice:0.3.0
```

1. Open **http://127.0.0.1:17493** and sign in with the key.
2. Go to **Models** and install a starter tier, or from the command line:
   `docker exec notevoice notevoice setup --tier light`

**Useful options:**

| Want | Add to `docker build` |
| --- | --- |
| Models inside the image (no internet later) | `--build-arg NOTEVOICE_PRELOAD=light` |
| NVIDIA GPU support | `--build-arg NOTEVOICE_ENGINE_EXTRAS=local,gpu` |
| Build behind a company proxy | `--build-arg HTTPS_PROXY=http://proxy:3128 --secret id=corp_ca,src=corp-root.pem` |

**Update:** rebuild the image, then
`docker rm -f notevoice && docker run …` again. Your data is kept in the
`notevoice-data` volume.

---

## 4. Organisation server (Docker)

One HTTPS server for everyone. Each employee gets their own key and sees
only their own data. Full guide: [deploy/org/README.md](deploy/org/README.md).

**Needs:**
- A Linux server: 4+ cores, 16 GB RAM, 50 GB disk.
- Docker 24+ with Compose v2.
- A DNS name pointing at the server, e.g. `notevoice.yourco.com`.

```bash
unzip notevoice-ai-0.3.0.zip && cd notevoice/deploy/org

# pick one HTTPS mode:
./install.sh --domain notevoice.yourco.com                                    # internal CA
./install.sh --domain notevoice.yourco.com --tls acme --email it@yourco.com   # public certificate
./install.sh --domain notevoice.yourco.com --tls files                        # your own cert in certs/
```

The installer:
1. Creates `.env` with random secrets (file mode 600).
2. Builds the image and starts Caddy (HTTPS), the gateway, the engine and
   nightly backups.
3. Installs the `light` starter models.
4. Prints the **admin key**. Save it in your password manager.

**Add users** (the name is their identity):
```bash
docker compose exec gateway notevoice keys create priya@yourco.com
docker compose exec gateway notevoice keys create ops@yourco.com --scope admin
```
Give each person their key. They open `https://notevoice.yourco.com` and paste
it when asked.

**Internal CA only:** deploy `notevoice-root-ca.crt` (created next to
`install.sh`) to employee PCs via GPO, Intune or MDM, so browsers trust the
site.

**Firewall:** open TCP 443 (and 80 for ACME). Nothing else is exposed.

---

## 5. Employee laptops (endpoints)

**Option A — Windows app connected to the org server** (recommended).
Run as admin, or through Intune/SCCM:
```powershell
.\deploy\endpoint\windows\Install-NoteVoiceEndpoint.ps1 `
    -Installer .\NoteVoice_0.3.0_x64-setup.exe `
    -ServerUrl https://notevoice.yourco.com `
    -RootCaPath .\notevoice-root-ca.crt -Scope Machine
```
The app then runs nothing locally and uses the company server. Users sign
in once with their key.

Without the script, set the registry value
`HKLM\SOFTWARE\Policies\NoteVoice\ServerUrl` (GPO), or create
`%APPDATA%\ai.notevoice.desktop\server.json`:
```json
{ "url": "https://notevoice.yourco.com" }
```

**Option B — just a browser.** Open `https://notevoice.yourco.com`. Nothing
to install.

**Option C — local Docker on a Linux workstation** (works offline):
```bash
cd deploy/endpoint && docker compose up -d          # http://127.0.0.1:17493, no key needed
```
On Docker Desktop (Windows/macOS), use `docker-compose.desktop.yml` with a
local key. See [deploy/endpoint/README.md](deploy/endpoint/README.md).

---

## 6. From source (developers)

**Needs:**
- Rust 1.88+
- Python 3.10+
- CMake and a C++17 compiler
- Node 18+ (UI checks only)
- ffmpeg

```bash
unzip notevoice-ai-0.3.0.zip && cd notevoice
make deps-local     # C++ core + Python engine with the offline runtimes
make local          # engine + gateway on http://127.0.0.1:17493
make test           # every test suite
```

| Build | Command |
| --- | --- |
| Desktop app, run from source | `make desktop-dev` |
| Desktop installers for this OS | `cargo install tauri-cli --version "^2" --locked && make desktop` |
| Windows installer from Linux | `sudo apt install nsis clang lld llvm && cargo install cargo-xwin tauri-cli --locked && make windows` |
| Docker image | `make docker` |

Windows from source: see [docs/WINDOWS.md](docs/WINDOWS.md).

---

## Check it works

```bash
curl http://127.0.0.1:17493/healthz          # {"status":"ok",...}
notevoice doctor                             # CLI health check
notevoice readiness                          # what can run, and what to install
```

In the console, the four cards on **Home** (Speech, Transcription, Dictation,
Writing help) should all say **Ready**. If one doesn't, click its button to
install the missing model.

## Common problems

| Problem | Fix |
| --- | --- |
| SmartScreen blocks the installer | **More info → Run anyway** (unsigned build) |
| Cards say "Demo engine only" | Install models: Models page or `notevoice setup` |
| Model download fails | Offline mode is on, the network blocks Hugging Face, or there's a proxy. Set `NOTEVOICE_HF_ENDPOINT` to a mirror, or import a model pack |
| Docker console says "missing API key" | Sign in with the key you set in `NOTEVOICE_API_KEY` |
| Org server: browser certificate warning | Deploy `notevoice-root-ca.crt` to the PC, or use `--tls acme` |
| `Ctrl+Shift+Space` does nothing | Another app owns the shortcut. Use **Dictate** from the tray menu |
| MP3/M4B export fails | ffmpeg is missing (Linux from source): `sudo apt install ffmpeg` |
