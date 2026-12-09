# Desktop app

NoteVoice ships as a native desktop app for Windows, macOS and Linux, built
with Tauri 2. It is the same product as the web console — same pages, same
database, same API — packaged so that nothing has to be installed or started
by hand.

| Platform | Installers | Notes |
| --- | --- | --- |
| Windows 10/11 (x64) | NSIS `NoteVoice_0.3.0_x64-setup.exe` (131 MB), `.msi` from CI | per-user install, no admin needed; silent with `/S` |
| macOS 13+ | `.dmg` (Apple Silicon and Intel) | asks for microphone access on first recording |
| Linux (x64) | `.deb`, `.AppImage` | the `.deb` pulls in `ffmpeg` |

## What the app does on start

If IT has pointed the app at an organisation server (see
[Organisation mode](#organisation-mode)), it opens that server and runs nothing
locally. Otherwise:

1. Starts the inference engine as a private child process on a random
   loopback port with a random per-launch token. On Windows the engine is the
   official embeddable CPython 3.12 bundled with the app, plus Windows wheels
   (`engine\python.exe`). There is no packed executable, so antivirus tools
   don't flag it. Linux and macOS use a PyInstaller-frozen engine. The engine exits when the
   app exits — including when the app crashes or is killed — because it
   watches the pipe the app holds open.
2. Runs the NoteVoice gateway **inside the app process** on
   `127.0.0.1:17493` (or the next free port), so the CLI, the MCP server,
   the OpenAI-compatible `/v1` API and browser access keep working while the
   app is open.
3. Opens the console window. On a fresh install the four-step setup runs:
   machine check → starter models sized for this machine → privacy (offline
   mode) → a test you can hear.

Data lives in the OS app-data folder (`%LOCALAPPDATA%\ai.notevoice.desktop`,
`~/Library/Application Support/ai.notevoice.desktop`,
`~/.local/share/ai.notevoice.desktop`). Set `NOTEVOICE_DATA_DIR` to use
another folder (an existing server data directory works too).

## Tray, shortcuts and notifications

- **Tray menu:** Open, Start recording, Dictate, Models, Offline mode
  (toggle), Start at login (toggle), Quit. Closing the window hides it to the
  tray; recording and downloads continue.
- **Global dictation — `Ctrl+Shift+Space`** (the same keys on macOS):
  press to start, press again to stop. The clip is transcribed locally,
  cleaned up (fillers, stutters, self-corrections) and pasted into the app
  that has focus; text you had copied before is put back on the clipboard
  afterwards. On macOS grant Accessibility permission to NoteVoice for the
  paste to work; if pasting is not possible the transcript is left on the
  clipboard.
- **Meeting detection:** when Zoom, Teams, Webex, Slack, Discord, GoTo,
  Chime, FaceTime or a similar app starts using the microphone, a notification offers to record.
  Detection reads process lists and OS microphone-usage state only
  (PulseAudio/PipeWire on Linux, the privacy consent store on Windows); it
  never joins or reads a meeting. macOS offers no microphone-usage query
  without extra permissions, so there the Home page lists running meeting
  apps but no automatic prompt appears.
- **Single instance:** launching the app again focuses the open window.

## Organisation mode

Point the app at a company NoteVoice server (see
[deploy/org](../deploy/org/README.md)). It then runs no local engine: the
window opens the server, and dictation is transcribed there under the user's
key. The app looks for the server in this order:

1. `NOTEVOICE_SERVER_URL` (+ optional `NOTEVOICE_SERVER_KEY`)
2. Windows policy `HKLM\SOFTWARE\Policies\NoteVoice\ServerUrl`, or
   `HKCU\…\ServerUrl` and `ApiKey` (GPO/Intune)
3. `server.json` in the app's config folder:
   `{"url": "https://notevoice.corp.example", "api_key": "nv_…"}`

Only `https://` URLs are accepted (plain `http://` only for localhost), so
keys never travel in clear text. The HTTP client trusts the OS certificate
store, where IT deploys an internal CA. The key reaches the console only on
the configured server's origin. For a silent fleet install, see
[deploy/endpoint](../deploy/endpoint/README.md).

## Offline use

Everything runs without internet once models are installed. Install models
from **Models** while online, or copy a model pack (`.nvpack`) from another
machine and import it — packs are verified against the pinned checksums in
the catalogue. Turn on **Offline mode** (tray or Models page) to guarantee
that nothing — not even a model download or a cloud LLM call — leaves the
machine.

## Building from source

```bash
# prerequisites: Rust ≥1.88, Python 3.10+, and on Linux:
#   libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libasound2-dev
make deps-local        # engine venv with the offline runtimes
make desktop-dev       # run the app from source (debug build uses engine/.venv)

cargo install tauri-cli --version "^2" --locked
make desktop           # freeze the engine (PyInstaller) and build installers for this OS
```

### Windows installer from Linux

The Windows installer cross-builds on Linux with no Windows machine:

```bash
sudo apt install nsis clang lld llvm      # NSIS + LLVM toolchain
cargo install cargo-xwin tauri-cli --locked
make windows    # embedded CPython + Windows wheels + ffmpeg, then the NSIS installer
```

`scripts/build-windows-engine.py` downloads the official CPython embeddable
zip. It checks the zip against python.org's published MD5 and a pinned
SHA-256, then resolves every dependency as an official `win_amd64` wheel.
Nothing is compiled. The pinned Gyan.dev ffmpeg 7.1 build is added as
`ffmpeg.exe` (GPLv3, run as a separate program; source pointer in
`ffmpeg\SOURCE.txt`).

Installers land in `desktop/src-tauri/target/release/bundle/`. Pushing a
`v*` tag runs `.github/workflows/desktop.yml`, which builds every platform
and attaches the installers plus `SHA256SUMS.txt` to a draft release.

### Signing

Unsigned builds install and run, but Windows SmartScreen and macOS
Gatekeeper warn about them. Set these repository secrets to sign in CI:

| Secret | Used for |
| --- | --- |
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | macOS code signing |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | macOS notarisation |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | update-bundle signatures |

Windows Authenticode signing is configured in `tauri.conf.json`
(`bundle.windows.certificateThumbprint` / `signCommand`) once you have a
certificate.

## Security posture

- The window loads only the bundled console from the local gateway; the
  Tauri IPC bridge exposes **no** commands to page scripts
  (`capabilities/main.json` grants nothing), so the console has exactly the
  power of a browser tab on the same origin.
- The engine token is random per launch and never written to disk.
- Keyless loopback trust is limited to requests that name this machine in
  `Host` and come from the console's own origin, so other web pages cannot
  reach the API through DNS rebinding or cross-site form posts.
