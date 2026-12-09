# Global dictation

`notevoice dictate` is the push-to-talk loop from Voicebox, implemented as a
small Rust daemon: record → transcribe on your engine → strip fillers → paste
into the focused application.

```bash
./target/debug/notevoice dictate --seconds 8            # one-shot
./target/debug/notevoice dictate --seconds 8 --no-paste # print instead of typing
./target/debug/notevoice dictate --listen               # daemon: start/stop lines
```

## Hotkey wiring

The daemon reads one action per line, which makes any launcher or keybinding
system usable without extra software:

```bash
mkfifo /tmp/notevoice-dictate
./target/debug/notevoice dictate --listen < /tmp/notevoice-dictate &

# press:   echo start > /tmp/notevoice-dictate
# release: echo stop  > /tmp/notevoice-dictate
```

Bind those two commands to a key down/up event in your desktop environment
(GNOME custom shortcut, KDE custom shortcut, skhd, Hammerspoon).
`start` begins recording, `stop` transcribes and pastes, `cancel` discards,
`quit` exits. On Windows see the AutoHotkey recipe below.

## Paste backends

| Platform | Backend | Requirement |
| --- | --- | --- |
| Linux/Wayland | `wtype` | `apt install wtype` |
| Linux/X11 | `xdotool` | `apt install xdotool` |
| macOS | `pbcopy` + `osascript` | grant Accessibility to the terminal |
| Windows | `clip` + PowerShell `SendKeys` | built in |
| Windows (recording) | `ffmpeg -f dshow` | `winget install Gyan.FFmpeg`; the first DirectShow audio device is used unless you pass `--command` |

Text is passed as an argument, never through a shell, so dictated quotes and
`$(...)` are typed literally. If no backend exists the text is printed and the
reason is written to stderr — dictation never silently drops your words.

## Windows

The recorder is `ffmpeg -f dshow -i audio="<first audio device>"`, so dictation
works with no extra configuration once ffmpeg is installed; pass `--command` to
pick a different device. Named pipes are awkward to drive from a keyboard
shortcut, so run one-shot dictation per key press with AutoHotkey v2
(`hotkeys.ahk`):

```ahk
#Requires AutoHotkey v2.0
#SingleInstance Force
#F9::RunWait 'C:\notevoice\target\release\notevoice.exe dictate --seconds 10', 'C:\notevoice'
```

## Modes and limits

- **Push-to-talk** (`start`/`stop`) is the recommended mode: nothing records
  while the key is up.
- **One-shot** (`--seconds`) records a fixed window; the transcript is printed
  or pasted when it ends. Useful for scripts and CI.
- The recorder defaults to `parec` (16 kHz mono WAV) on Linux, `ffmpeg`
  avfoundation on macOS and `ffmpeg -f dshow` on Windows. Override with
  `--command "your-recorder > output.wav"` when your audio stack differs; the
  command must write a WAV or raw PCM.
- Dictation is single-user by design: it is a local process talking to your own
  gateway. There is no cloud path and no telemetry.

## Voicebox parity notes

Voicebox's shim also owns the on-screen pill and per-client voice bindings. Here
the console shows recording/transcribing state while the mic is open, and agent
speech is surfaced by the MCP `notevoice_speak` call. The hotkey and paste path
is this daemon; the UI pill is the browser console.
