# Models

NoteVoice runs open-source models on your hardware. The **model hub** is a
curated catalogue of 231 entries: speech-to-text, text-to-speech, local LLMs
and the llama.cpp runtime. Each entry is pinned to an exact upstream revision
and checksum, so what you install is byte-for-byte what was reviewed.

## Install

| Where | How |
| --- | --- |
| Console | **Models**: search, filter by kind or language, Install, watch progress, Delete |
| First run | the setup wizard checks the machine and offers a starter tier |
| CLI | `notevoice setup [--tier light\|balanced\|best]` · `notevoice models pull <id>` |
| Docker build | `--build-arg NOTEVOICE_PRELOAD=light` (or model ids) bakes models into the image |
| Any machine | `python -m notevoice_engine.hub.preload --dest <dir> balanced` |

Starter tiers (all commercially licensed, all run on CPU):

| Tier | Transcription | Speech | Summaries | Suits |
| --- | --- | --- | --- | --- |
| `light` | whisper.cpp base.en | Kokoro 82M int8 | Qwen2.5 1.5B Instruct | any laptop, 8 GB RAM |
| `balanced` | whisper.cpp small (q5_1) | Kokoro 82M | Qwen3 1.7B | 12 GB+ RAM, multilingual |
| `best` | whisper.cpp large-v3-turbo (q5_0) | Kokoro 82M | Qwen3 4B | 16 GB+ RAM or a GPU |

Tiers with an LLM also install the llama.cpp server runtime for your platform.

## What is in the catalogue

- **Speech-to-text:** whisper.cpp ggml models (tiny → large-v3-turbo,
  quantised), faster-whisper (CTranslate2, with word timestamps), and NVIDIA
  Parakeet TDT 0.6B v3 (ONNX int8, 25 European languages).
- **Text-to-speech:** Kokoro 82M (54 voices), 190 Piper voices in 58
  languages (including Hindi), Qwen3-TTS 0.6B/1.7B (cloning, CustomVoice,
  VoiceDesign), Chatterbox multilingual and Turbo, OmniVoice (CC-BY-NC:
  flagged not for commercial use), LuxTTS, TADA 1B.
- **LLMs (GGUF):** Qwen3 0.6B / 1.7B / 4B, Qwen2.5 1.5B Instruct,
  Llama 3.2 3B, Phi-4 mini.
- **Runtime:** the llama.cpp server for Linux, Windows and macOS (CPU and
  Vulkan builds where available), started on demand and stopped when idle.

Every card shows the licence and whether commercial use is allowed. The hub
refuses to report a model as installed unless every file matches its pinned
hash.

## Offline, mirrors and air gaps

| Need | Setting |
| --- | --- |
| Nothing may leave the machine | Offline mode: Models page switch, tray, `notevoice offline on`, or `NOTEVOICE_OFFLINE=true`. Blocks downloads and cloud LLM providers. |
| No downloads ever on this host | `NOTEVOICE_ALLOW_MODEL_DOWNLOAD=0` (packs and preloaded models still work) |
| Internal mirror (Artifactory, Nexus, hf-mirror) | `NOTEVOICE_HF_ENDPOINT=https://hf-mirror.corp.example` |
| Corporate TLS inspection | `NOTEVOICE_EXTRA_CA_FILE=/path/root.pem` (Docker), or the OS trust store |
| Move models by USB | `notevoice models export <ids…>` → `.nvpack` → **Models → Packs → Import** (verified on import), or `notevoice models scan /media/usb --apply` |

A Hugging Face token (`NOTEVOICE_HF_TOKEN` or `HF_TOKEN`) is only needed for gated repositories. It is
sent only to the configured hub host and is dropped on cross-host redirects.

## GPU

- **NVIDIA (Linux/Docker):** build with `NOTEVOICE_ENGINE_EXTRAS=local,gpu`.
  faster-whisper models then run on CUDA automatically (see
  `deploy/org/docker-compose.gpu.yml`).
- **Vulkan:** pick the `llama-cpp-*-vulkan` runtime for GPU-accelerated
  summaries on AMD or Intel GPUs.
- **PyTorch engines** (Qwen3-TTS, Chatterbox, OmniVoice, TADA) need PyTorch
  plus the engine's own package in the engine's environment, for example:

  ```bash
  engine/.venv/bin/pip install torch --index-url https://download.pytorch.org/whl/cu124
  engine/.venv/bin/pip install chatterbox-tts        # or qwen-tts, omnivoice, …
  ```

  Then install the weights from Models. **Settings → Local engines** shows
  what each engine still needs.

## Where models live

`NOTEVOICE_MODELS_DIR`, which defaults to `<data dir>/models`. The `.hub/`
folder inside it records what is installed. Deleting a model keeps any file
another installed model still uses.
