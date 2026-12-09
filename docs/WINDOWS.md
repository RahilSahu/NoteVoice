# Running NoteVoice.ai on Windows

**Most people should use the installer:** `NoteVoice_0.3.0_x64-setup.exe`
(per-user, no admin rights; silent with `/S`). It includes the engine
(embedded CPython 3.12 + runtimes) and ffmpeg. See
[DESKTOP.md](DESKTOP.md). To connect PCs to a company server, see
[deploy/endpoint](../deploy/endpoint/README.md). The rest of this page covers
running from source.

Everything in the stack is portable: the Rust gateway, the Python engine and the
C++ audio core all build on Windows, and nothing calls out to the network. Two
platform differences matter in practice — system-audio (loopback) capture needs
a WASAPI recorder, and the dictation hotkey is wired with AutoHotkey instead of
a FIFO — and both are covered below.

## 1. Install the toolchain

| Tool | Why | Install |
| --- | --- | --- |
| Rust (stable, MSVC toolchain) | gateway + CLI | `winget install Rustlang.Rustup` then `rustup default stable-msvc` |
| Visual Studio Build Tools | C++ compiler and linker that Rust/CMake use | `winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| CMake | builds the audio core | `winget install Kitware.CMake` |
| Python 3.10+ | inference engine | `winget install Python.Python.3.12` |
| ffmpeg (recommended) | microphone capture for dictation, audio import | `winget install Gyan.FFmpeg` |

Open a **new** PowerShell window after installing so `cargo`, `cmake` and
`python` are on `PATH`.

## 2. One-time setup

From the repository root:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass   # this window only
.\scripts\windows\setup.ps1
```

The script builds `native\build\Release\notevoice_audio.dll` and
`notevoice-audio.exe`, creates `engine\.venv`, installs the engine into it, and
runs `cargo build --workspace --release`.

For an air-gapped machine, point pip at an internal mirror (or pre-populate the
venv) and skip the network entirely:

```powershell
.\scripts\windows\setup.ps1 -PipIndexUrl https://pypi.internal.example/simple
```

## 3. Run it

```powershell
.\scripts\windows\dev.ps1
```

That starts the engine on `127.0.0.1:17494`, waits for `/health`, starts the
gateway on `127.0.0.1:17493` and opens the console. `Ctrl-C` stops both. Use
`-NoBrowser` to skip the browser and `-Port 18000` to move the gateway.

Your data (SQLite database, transcripts, voice samples, models) lives in:

```
%LOCALAPPDATA%\NoteVoice
```

Override it with `NOTEVOICE_DATA_DIR`. Nothing is written to `Program Files`,
and no request leaves the machine.

> The gateway binds loopback only. To reach it from another machine, set
> `NOTEVOICE_BIND=0.0.0.0:17493` **and** `NOTEVOICE_REQUIRE_AUTH=true` with an
> API key — see [SECURITY.md](SECURITY.md).

## 4. System audio (the other participants)

Windows has no built-in command-line loopback recorder, so NoteVoice accepts an
operator-supplied one. Any program that prints raw little-endian 16-bit PCM on
stdout works:

```powershell
$env:NOTEVOICE_CAPTURE_CMD = "C:\tools\loopback-recorder.exe --rate 48000 --channels 1"
.\native\build\Release\notevoice-audio.exe --source system --seconds 10 --wav system.wav --quiet
```

If you build a WASAPI helper under the name `notevoice-wasapi` and put it on
`PATH`, NoteVoice detects it automatically (`notevoice-wasapi --rate 48000
--channels 1 --loopback|--microphone`). Alternatively use a virtual cable
(VB-CABLE, VoiceMeeter) and record the cable's input device with ffmpeg:

```powershell
ffmpeg -f dshow -i audio="CABLE Output (VB-Audio Virtual Cable)" -ac 1 -ar 48000 -f s16le -
```

Details and the microphone equivalents: [CAPTURE.md](CAPTURE.md).

## 5. Dictation

`notevoice dictate` records with ffmpeg's DirectShow capture. It picks the first
audio device ffmpeg lists, so the default microphone needs no configuration:

```powershell
.\target\release\notevoice.exe dictate --seconds 8
```

Pass `--command` to use another recorder, and `--no-paste` to print instead of
typing. Paste uses the built-in `clip.exe` plus a PowerShell `SendKeys` call.

Wire a hotkey with AutoHotkey v2 (`hotkeys.ahk`):

```ahk
#Requires AutoHotkey v2.0
#SingleInstance Force
#F9::RunWait 'C:\notevoice\target\release\notevoice.exe dictate --seconds 10', 'C:\notevoice'
```

`--listen` modes that read `start`/`stop` from stdin rely on pipes, which are
awkward from a keyboard shortcut; running one-shot dictation per key press is
the supported Windows path. See [DICTATION.md](DICTATION.md).

## 6. Docker Desktop (alternative)

```powershell
copy .env.example .env
docker compose up -d --build
```

Same image as Linux, published on `127.0.0.1:17493`. System-audio capture from
inside a container needs the host's audio stack, which is why the native path
above is recommended on Windows desktops.

## Troubleshooting

- **`notevoice_audio.dll was not found`** — the engine found no DLL. Rebuild with
  `cmake --build native\build --config Release`, or set
  `NOTEVOICE_NATIVE_LIB=C:\path\to\notevoice_audio.dll`. `/health` reports
  `native: false` when the NumPy fallback is in use.
- **`execution of scripts is disabled`** — run PowerShell with
  `-ExecutionPolicy Bypass` for the session, as shown above.
- **Port already in use** — `netstat -ano | findstr :17493`, then pass
  `-Port` to `dev.ps1`.
- **No microphone in dictation** — list devices with
  `ffmpeg -list_devices true -f dshow -i dummy` and pass a specific one via
  `--command "ffmpeg -f dshow -i audio=\"Microphone (USB Audio)\" ..."`.
- **Windows Firewall prompt** — the gateway only listens on loopback, so no rule
  is needed unless you changed `NOTEVOICE_BIND`.

## What is verified, and what is not

Verified in this repository's build environment (Linux, with a Windows target
toolchain):

- every C++ source compiles for `x86_64-windows-gnu` and links into a PE32+
  `notevoice_audio.dll` and `notevoice-audio.exe`;
- the whole Rust workspace type-checks for `x86_64-pc-windows-gnu`, including
  the Windows-only branches (`cmd /C`, `where`, DirectShow device parsing,
  `clip.exe` + PowerShell paste);
- the Linux build keeps passing: C++ 43/43 checks, 32 Rust tests, 72 Python
  tests, 75/75 smoke checks.

Not verified: the PowerShell scripts and the resulting binaries have not been
executed on a Windows host, because no Windows machine was available here.
Expect to adjust paths in `setup.ps1`/`dev.ps1` if your toolchain is not on
`PATH`, and please report anything that fails so it can be fixed.
