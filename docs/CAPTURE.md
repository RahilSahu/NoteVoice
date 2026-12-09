# System-audio capture

Meeting notes are only as good as the audio. Microphone capture happens in the
browser; **system audio** (the other participants) comes from the operating
system's loopback monitor. NoteVoice detects a recorder and does the resampling,
voice-activity detection and WAV writing itself — no cloud, no virtual cable
required on modern Linux.

## Check what your host supports

```bash
./native/build/notevoice-audio --help
# ask the library which backend it found
./native/build/notevoice-audio --source system --seconds 3 --wav system.wav --quiet
```

The backend is one of:

| Backend | Platform | Command used |
| --- | --- | --- |
| `pulse` | Linux (PulseAudio / PipeWire-pulse) | `parec --device=@DEFAULT_MONITOR@` |
| `pipewire` | Linux (native PipeWire) | `pw-record --target @DEFAULT_AUDIO_SINK@` |
| `alsa` | Linux without a sound server | `arecord -f S16_LE` (monitor must be configured) |
| `avfoundation` | macOS | `ffmpeg -f avfoundation -i ":0"` (system output) |
| `wasapi-helper` | Windows | `notevoice-wasapi` on `PATH`, or `NOTEVOICE_CAPTURE_CMD` |
| `custom` | any | `NOTEVOICE_CAPTURE_CMD` / `--capture-cmd` |
| `none` | anything else | pass `--capture-cmd` |

## Capture to a meeting

```bash
# 1. record both sides: mic + system, ducked so the speaker is never buried
parec --format=s16le --rate=48000 --channels=1 --device=@DEFAULT_MONITOR@ \
  | ./native/build/notevoice-audio --in-rate 48000 --wav system.wav

# 2. transcribe the result through your gateway
./target/debug/notevoice --server http://127.0.0.1:17493 transcribe system.wav --model whisper-base
```

For dual-stream capture, mix the two files with the C++ ducked mixer through the
Python bridge, or pipe both into your own recorder before transcription:

```python
from notevoice_engine.audio import duck_mix, read_wav_file, wav_bytes
mic = read_wav_file("mic.wav")
system = read_wav_file("system.wav")
open("mixed.wav", "wb").write(wav_bytes(duck_mix(mic.samples, system.samples), mic.sample_rate))
```

## Windows

Windows ships no command-line loopback recorder. Point NoteVoice at any
program that writes raw `s16le` PCM on stdout, either through the environment
or per invocation:

```powershell
$env:NOTEVOICE_CAPTURE_CMD = "C:\tools\loopback-recorder.exe --rate 48000 --channels 1"
.\native\build\Release\notevoice-audio.exe --source system --seconds 10 --wav system.wav --quiet
```

A WASAPI helper installed as `notevoice-wasapi` on `PATH` is detected
automatically with `--rate`, `--channels`, `--loopback` and `--microphone`.
A virtual audio cable works too — record the cable's input device with ffmpeg:

```powershell
ffmpeg -f dshow -i audio="CABLE Output (VB-Audio Virtual Cable)" -ac 1 -ar 48000 -f s16le -
```

The rest of the pipeline (resample, VAD, WAV) is identical on every platform.
See [WINDOWS.md](WINDOWS.md) for the full Windows setup.

## macOS permissions

`ffmpeg` needs **Screen Recording** permission for device `:0` (system audio)
and **Microphone** permission for `:1`. Grant them to the terminal or the app
that launches the recorder; otherwise the recorder starts and immediately ends
with no audio.

## Privacy

The recorder is a local process writing to a local file descriptor. No audio is
uploaded, and the capture helper refuses to start if it cannot find a recorder
instead of silently recording nothing.
