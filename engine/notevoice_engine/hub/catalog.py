"""Curated catalogue of open-source models NoteVoice can install and run offline.

Every entry pins an exact source: single files carry their size and SHA-256,
and Hugging Face snapshots carry a commit revision so a download is always the
same bytes (the per-file hashes come from the Hub's tree listing at that
revision and are verified after download). Nothing here is fetched until an
operator asks for it, and offline mode blocks every fetch.

Licences are recorded per model and surfaced in the console; entries whose
weights forbid commercial use set ``commercial=False`` and are never defaults.
"""

from __future__ import annotations

import json
import platform as _platform
from dataclasses import asdict, dataclass, field
from functools import lru_cache
from pathlib import Path

HF = "{hf}"  # replaced with the configured Hugging Face endpoint at download time
GH = "https://github.com"

LLAMA_CPP_TAG = "b13077"
WHISPER_CPP_REV = "5359861c739e955e79d9a303bcbc70fb988958b1"
PIPER_REV = "7e394cbe8861b97c4b4bccbae60f2ce57dcd916f"


@dataclass(frozen=True)
class FileSpec:
    """One file to fetch. ``path`` is relative to the models directory."""

    url: str
    path: str
    size: int = 0
    sha256: str = ""
    md5: str = ""
    # "tar.gz" or "zip": unpack into the folder of ``path`` and drop the archive.
    extract: str = ""


@dataclass(frozen=True)
class HfSnapshot:
    """A pinned Hugging Face repository snapshot (filtered by glob patterns)."""

    repo: str
    revision: str
    dest: str
    include: tuple[str, ...] = ("*",)
    exclude: tuple[str, ...] = (".gitattributes", "*.md", "MODEL_CARD")


@dataclass(frozen=True)
class ModelEntry:
    id: str
    name: str
    kind: str  # stt | tts | llm | runtime
    family: str
    engine: str  # provider that runs it
    description: str
    license: str
    commercial: bool | None
    size_bytes: int
    languages: tuple[str, ...] = ("en",)
    tier: str = ""  # light | balanced | best
    ram_mb: int = 0
    recommended: bool = False
    # Python modules (any one is enough) the provider needs at run time, and
    # the matching pip extra; surfaced as an exact fix when missing.
    requires: tuple[str, ...] = ()
    extra: str = ""
    files: tuple[FileSpec, ...] = ()
    hf: HfSnapshot | None = None
    platform: str = ""  # runtime binaries: linux-x86_64, macos-arm64, windows-x86_64, ...
    alias: str = ""  # STT model name / TTS voice / LLM name used by providers
    # Globs (relative to the models dir) that mean "already installed by hand".
    detect: tuple[str, ...] = ()
    tags: tuple[str, ...] = ()
    homepage: str = ""
    sources: tuple[str, ...] = field(default=(), compare=False)

    @property
    def dest(self) -> str:
        if self.hf is not None:
            return self.hf.dest
        if self.files:
            return str(Path(self.files[0].path).parent)
        return ""

    def public(self) -> dict:
        data = asdict(self)
        data["dest"] = self.dest
        data["size_bytes"] = exact_size(self)
        data["pinned"] = bool(self.files) or bool(locked_files(self))
        data["source"] = (
            f"hf:{self.hf.repo}@{self.hf.revision[:12]}"
            if self.hf
            else (self.files[0].url.replace(HF, "https://huggingface.co") if self.files else "")
        )
        data.pop("files", None)
        data.pop("hf", None)
        data.pop("sources", None)
        return data


# --------------------------------------------------------------------------- #
# Speech to text
# --------------------------------------------------------------------------- #

def _ggml(name: str, alias: str, size: int, sha: str, tier: str, note: str, *, en_only=False, rec=False, ram=0):
    return ModelEntry(
        id=f"whisper-cpp-{name.replace('.', '-')}",
        name=f"Whisper {name} (whisper.cpp GGML)",
        kind="stt",
        family="whisper.cpp",
        engine="whisper-cpp",
        description=note,
        license="MIT",
        commercial=True,
        size_bytes=size,
        languages=("en",) if en_only else ("multilingual",),
        tier=tier,
        ram_mb=ram or max(400, size // (1024 * 1024) * 2),
        recommended=rec,
        requires=("pywhispercpp",),
        extra="local",
        alias=alias,
        files=(
            FileSpec(
                url=f"{HF}/ggerganov/whisper.cpp/resolve/{WHISPER_CPP_REV}/ggml-{name}.bin",
                path=f"whisper.cpp/ggml-{name}.bin",
                size=size,
                sha256=sha,
            ),
        ),
        detect=(f"ggml-{name}.bin", f"whisper.cpp/ggml-{name}.bin"),
        tags=("meetings", "dictation"),
        homepage="https://github.com/ggml-org/whisper.cpp",
    )


WHISPER_CPP = [
    _ggml("tiny-q5_1", "whisper-tiny", 32152673,
          "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7", "light",
          "Smallest multilingual Whisper; instant on any CPU, rough accuracy"),
    _ggml("base.en", "whisper-base", 147964211,
          "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002", "light",
          "English-only base model; good live captions on laptops", en_only=True, rec=True),
    _ggml("base", "whisper-base", 147951465,
          "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe", "light",
          "Multilingual base model (99 languages)"),
    _ggml("small-q5_1", "whisper-small", 190085487,
          "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb", "balanced",
          "Multilingual small, 5-bit quantised; strong accuracy for its size"),
    _ggml("medium-q5_0", "whisper-medium", 539212467,
          "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f", "balanced",
          "Multilingual medium, 5-bit quantised"),
    _ggml("large-v3-turbo-q5_0", "whisper-turbo", 574041195,
          "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2", "best",
          "Large-v3 Turbo, 5-bit: near large-v3 accuracy at ~6x the speed (Meetily's default)",
          rec=True, ram=1600),
    _ggml("large-v3-turbo", "whisper-turbo", 1624555275,
          "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69", "best",
          "Large-v3 Turbo, full precision", ram=2600),
    _ggml("large-v3-q5_0", "whisper-large", 1081140203,
          "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1", "best",
          "Large-v3, 5-bit: the most accurate Whisper for hard audio and accents", ram=2200),
]


def _ct2(size: str, repo: str, rev: str, total: int, alias: str, tier: str, note: str, *, rec=False):
    return ModelEntry(
        id=f"faster-whisper-{size}",
        name=f"Whisper {size} (faster-whisper / CTranslate2)",
        kind="stt",
        family="faster-whisper",
        engine="faster-whisper",
        description=note,
        license="MIT",
        commercial=True,
        size_bytes=total,
        languages=("multilingual",),
        tier=tier,
        ram_mb=max(500, total // (1024 * 1024) * 2),
        recommended=rec,
        requires=("faster_whisper",),
        extra="local",
        alias=alias,
        hf=HfSnapshot(repo=repo, revision=rev, dest=f"faster-whisper/{size}"),
        detect=(f"faster-whisper/{size}/model.bin",),
        tags=("meetings", "dictation", "gpu"),
        homepage="https://github.com/SYSTRAN/faster-whisper",
    )


FASTER_WHISPER = [
    _ct2("tiny", "Systran/faster-whisper-tiny", "d90ca5fe260221311c53c58e660288d3deb8d356", 78_000_000,
         "whisper-tiny", "light", "int8 CTranslate2 tiny; CPU or CUDA"),
    _ct2("base", "Systran/faster-whisper-base", "ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66", 148_000_000,
         "whisper-base", "light", "int8 CTranslate2 base with built-in VAD filtering"),
    _ct2("small", "Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120", 486_000_000,
         "whisper-small", "balanced", "Balanced accuracy; good default with a CUDA GPU"),
    _ct2("medium", "Systran/faster-whisper-medium", "08e178d48790749d25932bbc082711ddcfdfbc4f", 1_531_000_000,
         "whisper-medium", "balanced", "Medium multilingual"),
    _ct2("large-v3-turbo", "mobiuslabsgmbh/faster-whisper-large-v3-turbo",
         "0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf", 1_622_000_000,
         "whisper-turbo", "best", "Large-v3 Turbo for CUDA GPUs", rec=True),
    _ct2("large-v3", "Systran/faster-whisper-large-v3", "edaa852ec7e145841d8ffdb056a99866b5f0a478", 3_091_000_000,
         "whisper-large", "best", "Large-v3, best accuracy"),
    _ct2("distil-large-v3", "Systran/faster-distil-whisper-large-v3",
         "c3058b475261292e64a0412df1d2681c06260fab", 1_516_000_000,
         "whisper-distil", "best", "Distilled large-v3: English, 6x faster than large-v3"),
]

PARAKEET = [
    ModelEntry(
        id="parakeet-tdt-0.6b-v3",
        name="NVIDIA Parakeet TDT 0.6B v3 (ONNX int8)",
        kind="stt",
        family="parakeet",
        engine="parakeet",
        description="Fast CPU transcription for 25 European languages with punctuation; "
        "faster than Whisper on CPU (Meetily's second engine)",
        license="CC-BY-4.0",
        commercial=True,
        size_bytes=670_600_000,
        languages=("en", "de", "fr", "es", "it", "pt", "nl", "pl", "ru", "uk", "cs", "sk",
                   "sl", "hr", "bg", "ro", "hu", "el", "da", "sv", "fi", "et", "lv", "lt", "mt"),
        tier="balanced",
        ram_mb=1500,
        recommended=True,
        requires=("onnx_asr",),
        extra="local",
        alias="parakeet-tdt-0.6b-v3",
        hf=HfSnapshot(
            repo="istupakov/parakeet-tdt-0.6b-v3-onnx",
            revision="8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce",
            dest="parakeet-tdt-0.6b-v3",
            include=("encoder-model.int8.onnx", "decoder_joint-model.int8.onnx",
                     "nemo128.onnx", "vocab.txt", "config.json"),
        ),
        detect=("parakeet-tdt-0.6b-v3/encoder-model*.onnx",),
        tags=("meetings",),
        homepage="https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3",
    )
]

# --------------------------------------------------------------------------- #
# Text to speech
# --------------------------------------------------------------------------- #

KOKORO_RELEASE = f"{GH}/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0"
KOKORO_VOICES = FileSpec(
    url=f"{KOKORO_RELEASE}/voices-v1.0.bin",
    path="kokoro/voices-v1.0.bin",
    size=28214398,
    sha256="bca610b8308e8d99f32e6fe4197e7ec01679264efed0cac9140fe9c29f1fbf7d",
)

KOKORO = [
    ModelEntry(
        id="kokoro-82m-int8",
        name="Kokoro 82M (ONNX int8, 54 voices)",
        kind="tts",
        family="kokoro",
        engine="kokoro",
        description="Natural English/Spanish/French/Hindi/Italian/Portuguese/Japanese/Chinese "
        "speech on any CPU; the recommended starter voice",
        license="Apache-2.0",
        commercial=True,
        size_bytes=92361271 + KOKORO_VOICES.size,
        languages=("en", "es", "fr", "hi", "it", "pt", "ja", "zh"),
        tier="light",
        ram_mb=600,
        recommended=True,
        requires=("kokoro_onnx",),
        extra="local",
        alias="kokoro",
        files=(
            FileSpec(
                url=f"{KOKORO_RELEASE}/kokoro-v1.0.int8.onnx",
                path="kokoro/kokoro-v1.0.int8.onnx",
                size=92361271,
                sha256="6e742170d309016e5891a994e1ce1559c702a2ccd0075e67ef7157974f6406cb",
            ),
            KOKORO_VOICES,
        ),
        detect=("kokoro/kokoro-v1.0.int8.onnx", "kokoro-v1.0.int8.onnx"),
        tags=("voice-studio", "presets"),
        homepage="https://huggingface.co/hexgrad/Kokoro-82M",
    ),
    ModelEntry(
        id="kokoro-82m",
        name="Kokoro 82M (ONNX full precision, 54 voices)",
        kind="tts",
        family="kokoro",
        engine="kokoro",
        description="Same voices as the int8 build with slightly cleaner audio",
        license="Apache-2.0",
        commercial=True,
        size_bytes=325532387 + KOKORO_VOICES.size,
        languages=("en", "es", "fr", "hi", "it", "pt", "ja", "zh"),
        tier="balanced",
        ram_mb=900,
        requires=("kokoro_onnx",),
        extra="local",
        alias="kokoro",
        files=(
            FileSpec(
                url=f"{KOKORO_RELEASE}/kokoro-v1.0.onnx",
                path="kokoro/kokoro-v1.0.onnx",
                size=325532387,
                sha256="7d5df8ecf7d4b1878015a32686053fd0eebe2bc377234608764cc0ef3636a6c5",
            ),
            KOKORO_VOICES,
        ),
        detect=("kokoro/kokoro-v1.0.onnx", "kokoro-v1.0.onnx"),
        tags=("voice-studio", "presets"),
        homepage="https://huggingface.co/hexgrad/Kokoro-82M",
    ),
]


def _snapshot_tts(id_, name, family, engine, repo, rev, size, langs, desc, *, licence="Apache-2.0",
                  commercial=True, tier="best", ram=6000, requires=(), dest="", include=("*",),
                  alias="", rec=False, tags=("voice-studio", "cloning")):
    return ModelEntry(
        id=id_, name=name, kind="tts", family=family, engine=engine, description=desc,
        license=licence, commercial=commercial, size_bytes=size, languages=tuple(langs), tier=tier,
        ram_mb=ram, recommended=rec, requires=requires, extra="gpu", alias=alias or engine,
        hf=HfSnapshot(repo=repo, revision=rev, dest=dest or id_, include=include),
        detect=(f"{dest or id_}/config.json", f"{dest or id_}/*.safetensors"),
        tags=tags, homepage=f"https://huggingface.co/{repo}",
    )


QWEN_LANGS = ("zh", "en", "ja", "ko", "de", "fr", "ru", "pt", "es", "it")
LARGE_TTS = [
    _snapshot_tts("qwen3-tts-0.6b", "Qwen3-TTS 0.6B Base (voice cloning)", "qwen-tts", "qwen3-tts",
                  "Qwen/Qwen3-TTS-12Hz-0.6B-Base", "5d83992436eae1d760afd27aff78a71d676296fc", 2_516_000_000,
                  QWEN_LANGS, "Zero-shot voice cloning from a few seconds of audio, 10 languages",
                  tier="balanced", ram=3500, requires=("qwen_tts",), dest="qwen3-tts"),
    _snapshot_tts("qwen3-tts-1.7b", "Qwen3-TTS 1.7B Base (voice cloning)", "qwen-tts", "qwen3-tts",
                  "Qwen/Qwen3-TTS-12Hz-1.7B-Base", "fd4b254389122332181a7c3db7f27e918eec64e3", 4_544_000_000,
                  QWEN_LANGS, "Highest-quality Qwen cloning; best with a GPU",
                  requires=("qwen_tts",), dest="qwen3-tts-1.7b"),
    _snapshot_tts("qwen-customvoice-0.6b", "Qwen CustomVoice 0.6B (9 preset voices)", "qwen-tts",
                  "qwen-customvoice", "Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice",
                  "85e237c12c027371202489a0ec509ded67b5e4b5", 2_498_000_000, QWEN_LANGS,
                  "Preset voices that follow delivery instructions (\"speak slowly, warmly\")",
                  tier="balanced", ram=3500, requires=("qwen_tts",), dest="qwen-customvoice-0.6b",
                  tags=("voice-studio", "presets")),
    _snapshot_tts("qwen-customvoice-1.7b", "Qwen CustomVoice 1.7B (9 preset voices)", "qwen-tts",
                  "qwen-customvoice", "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
                  "0c0e3051f131929182e2c023b9537f8b1c68adfe", 4_520_000_000, QWEN_LANGS,
                  "Best preset-voice quality with delivery control", requires=("qwen_tts",),
                  dest="qwen-customvoice", tags=("voice-studio", "presets")),
    _snapshot_tts("qwen-voicedesign-1.7b", "Qwen VoiceDesign 1.7B (describe a voice)", "qwen-tts",
                  "qwen-voicedesign", "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign",
                  "5ecdb67327fd37bb2e042aab12ff7391903235d3", 4_520_000_000, QWEN_LANGS,
                  "Create a voice from a written description", requires=("qwen_tts",),
                  dest="qwen-voicedesign", tags=("voice-studio", "design")),
    _snapshot_tts("chatterbox-multilingual", "Chatterbox Multilingual (23 languages)", "chatterbox",
                  "chatterbox", "ResembleAI/chatterbox", "5bb1f6ee58e50c3b8d408bc82a6d3740c2db6e18",
                  3_340_000_000,
                  ("en", "ar", "da", "de", "el", "es", "fi", "fr", "he", "hi", "it", "ja", "ko", "ms",
                   "nl", "no", "pl", "pt", "ru", "sv", "sw", "tr", "zh"),
                  "Expressive zero-shot cloning across 23 languages", licence="MIT",
                  requires=("chatterbox",), dest="chatterbox",
                  include=("t3_mtl23ls_v2.safetensors", "s3gen.pt", "ve.pt", "conds.pt",
                           "grapheme_mtl_merged_expanded_v1.json", "Cangjie5_TC.json",
                           "mtl_tokenizer.json", "tokenizer.json")),
    _snapshot_tts("chatterbox-turbo", "Chatterbox Turbo (English, [laugh]/[sigh] tags)", "chatterbox",
                  "chatterbox-turbo", "ResembleAI/chatterbox-turbo",
                  "749d1c1a46eb10492095d68fbcf55691ccf137cd", 4_044_000_000, ("en",),
                  "Fast English cloning with paralinguistic tags", licence="MIT",
                  requires=("chatterbox",), dest="chatterbox-turbo",
                  include=("*.safetensors", "*.json", "*.txt", "*.pt", "*.yaml")),
    _snapshot_tts("omnivoice", "OmniVoice (23 languages, non-commercial)", "omnivoice", "omnivoice",
                  "k2-fsa/OmniVoice", "3fc979d1cd72492cd679c5ac2611e0d7ac047ba1", 3_267_000_000,
                  ("zh", "en", "ja", "ko", "de", "fr", "ru", "pt", "es", "it", "he", "ar", "da", "el",
                   "fi", "hi", "ms", "nl", "no", "pl", "sv", "sw", "tr"),
                  "Zero-shot cloning and attribute-based voice design. Weights are CC-BY-NC: "
                  "non-commercial use only", licence="CC-BY-NC-4.0", commercial=False,
                  requires=("omnivoice",), dest="omnivoice"),
    _snapshot_tts("luxtts", "LuxTTS (48 kHz, CPU friendly)", "luxtts", "luxtts", "YatharthS/LuxTTS",
                  "527f245a276a0eb42ea103a7a512bcfd771eb9b6", 1_181_000_000, ("en",),
                  "Lightweight English cloning at 48 kHz", tier="balanced", ram=1500,
                  requires=("zipvoice", "luxtts"), dest="luxtts"),
    _snapshot_tts("tada-1b", "HumeAI TADA 1B (long-form)", "tada", "tada", "HumeAI/tada-1b",
                  "39a987c813d70bc70587757c3ed82c6e9853077d", 3_923_000_000, ("en",),
                  "Speech-language model for long, coherent narration", licence="Llama-3.2",
                  requires=("tada",), dest="tada"),
]


@lru_cache(maxsize=1)
def piper_voices() -> dict:
    return json.loads((Path(__file__).with_name("piper_voices.json")).read_text(encoding="utf-8"))


PIPER_RECOMMENDED = {
    "en_US-lessac-medium",
    "en_GB-alan-medium",
    "hi_IN-pratham-medium",
    "es_ES-davefx-medium",
    "fr_FR-siwis-medium",
    "de_DE-thorsten-medium",
}


def _piper_entries() -> list[ModelEntry]:
    data = piper_voices()
    entries = []
    for voice in data["voices"]:
        onnx_path, onnx_size, onnx_md5 = voice["onnx"]
        cfg_path, cfg_size, cfg_md5 = voice["config"]
        key = voice["key"]
        entries.append(
            ModelEntry(
                id=f"piper-{key}",
                name=f"Piper {voice['language']} — {key.split('-')[1]} ({voice['quality']})",
                kind="tts",
                family="piper",
                engine="piper",
                description=f"{voice['language']} ({voice['country']}) neural voice, "
                f"{voice['speakers']} speaker(s); fast on any CPU",
                license="MIT",
                commercial=True,
                size_bytes=onnx_size + cfg_size,
                languages=(voice["family"],),
                tier="light",
                ram_mb=300,
                recommended=key in PIPER_RECOMMENDED,
                requires=("piper_tts", "piper"),
                extra="local",
                alias=key,
                files=(
                    FileSpec(
                        url=f"{HF}/rhasspy/piper-voices/resolve/{PIPER_REV}/{onnx_path}",
                        path=f"piper/{key}.onnx",
                        size=onnx_size,
                        md5=onnx_md5,
                    ),
                    FileSpec(
                        url=f"{HF}/rhasspy/piper-voices/resolve/{PIPER_REV}/{cfg_path}",
                        path=f"piper/{key}.onnx.json",
                        size=cfg_size,
                        md5=cfg_md5,
                    ),
                ),
                detect=(f"piper/{key}.onnx",),
                tags=("voice-studio", "presets", voice["lang"]),
                homepage="https://github.com/OHF-Voice/piper1-gpl",
            )
        )
    return entries


# --------------------------------------------------------------------------- #
# Local LLMs (summaries, meeting chat, dictation polish, personas, translation)
# --------------------------------------------------------------------------- #

def _gguf(id_, name, repo, rev, filename, size, sha, licence, commercial, tier, desc, *, rec=False, ctx="32k"):
    return ModelEntry(
        id=id_,
        name=name,
        kind="llm",
        family="gguf",
        engine="llamacpp",
        description=f"{desc} ({ctx} context)",
        license=licence,
        commercial=commercial,
        size_bytes=size,
        languages=("multilingual",),
        tier=tier,
        ram_mb=int(size / (1024 * 1024) * 1.35) + 512,
        recommended=rec,
        requires=(),
        extra="",
        alias=id_,
        files=(
            FileSpec(
                url=f"{HF}/{repo}/resolve/{rev}/{filename}",
                path=f"llm/{filename}",
                size=size,
                sha256=sha,
            ),
        ),
        detect=(f"llm/{filename}", filename),
        tags=("summaries", "chat", "dictation"),
        homepage=f"https://huggingface.co/{repo}",
    )


LLMS = [
    _gguf("qwen3-0.6b", "Qwen3 0.6B (Q8_0)", "Qwen/Qwen3-0.6B-GGUF",
          "23749fefcc72300e3a2ad315e1317431b06b590a", "Qwen3-0.6B-Q8_0.gguf", 639446688,
          "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031", "Apache-2.0", True,
          "light", "Tiny model for dictation cleanup on low-RAM machines"),
    _gguf("qwen2.5-1.5b-instruct", "Qwen2.5 1.5B Instruct (Q4_K_M)", "Qwen/Qwen2.5-1.5B-Instruct-GGUF",
          "91cad51170dc346986eccefdc2dd33a9da36ead9", "qwen2.5-1.5b-instruct-q4_k_m.gguf", 1117320736,
          "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e", "Apache-2.0", True,
          "light", "Fast summaries and chat on any laptop", rec=True),
    _gguf("qwen3-1.7b", "Qwen3 1.7B (Q8_0)", "Qwen/Qwen3-1.7B-GGUF",
          "90862c4b9d2787eaed51d12237eafdfe7c5f6077", "Qwen3-1.7B-Q8_0.gguf", 1834426016,
          "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a", "Apache-2.0", True,
          "balanced", "Better structure and action items, 100+ languages"),
    _gguf("llama-3.2-3b-instruct", "Llama 3.2 3B Instruct (Q4_K_M)", "bartowski/Llama-3.2-3B-Instruct-GGUF",
          "5ab33fa94d1d04e903623ae72c95d1696f09f9e8", "Llama-3.2-3B-Instruct-Q4_K_M.gguf", 2019377696,
          "6c1a2b41161032677be168d354123594c0e6e67d2b9227c84f296ad037c728ff", "Llama-3.2", True,
          "balanced", "Meta's 3B instruct model, strong English summaries", ctx="128k"),
    _gguf("qwen3-4b", "Qwen3 4B (Q4_K_M)", "Qwen/Qwen3-4B-GGUF",
          "bc640142c66e1fdd12af0bd68f40445458f3869b", "Qwen3-4B-Q4_K_M.gguf", 2497280256,
          "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5", "Apache-2.0", True,
          "best", "Best local meeting minutes and Q&A under 3 GB", rec=True),
    _gguf("phi-4-mini-instruct", "Phi-4 mini Instruct 3.8B (Q4_K_M)",
          "bartowski/microsoft_Phi-4-mini-instruct-GGUF", "7ff82c2aaa4dde30121698a973765f39be5288c0",
          "microsoft_Phi-4-mini-instruct-Q4_K_M.gguf", 2491874688,
          "01999f17c39cc3074afae5e9c539bc82d45f2dd7faa3917c66cbef76fce8c0c2", "MIT", True, "best",
          "Microsoft's reasoning-strong small model", ctx="128k"),
]

# --------------------------------------------------------------------------- #
# Runtimes (prebuilt llama.cpp server, pinned release)
# --------------------------------------------------------------------------- #

_LLAMA_ASSETS = [
    ("linux-x86_64", "bin-ubuntu-x64.tar.gz", 23833919,
     "51ed6dd1371e96aaa678a8ed68cb182c30ff3ad26484110b75b21b1defe40033", "CPU"),
    ("linux-x86_64-vulkan", "bin-ubuntu-vulkan-x64.tar.gz", 36643404,
     "d497baad093ff1ecffb89d0c31f4ac9d3620f8789fa3e7f9c9f8b7d7528e2f83", "Vulkan GPU"),
    ("macos-arm64", "bin-macos-arm64.tar.gz", 17200162,
     "c482ded2152632a99384d3e54e59fd961e4c70230b10ecad4bb4b2a5dc65d8a9", "Metal GPU"),
    ("macos-x86_64", "bin-macos-x64.tar.gz", 12816151,
     "b60145a22a11ddccf49cf2e1cfb3ad434ff45a66e3ee6395def0a2e66f3a08c5", "CPU"),
    ("windows-x86_64", "bin-win-cpu-x64.zip", 25640500,
     "19dacdc381efc6791e5100e12ffa7708591a4c2ef22fac3149d135e0e036df26", "CPU"),
    ("windows-x86_64-vulkan", "bin-win-vulkan-x64.zip", 38722530,
     "fa068c7ffe6c52a3f4b1ecc91e169078f4790a0b171666e8f9990bd6078386ee", "Vulkan GPU"),
    ("windows-arm64", "bin-win-cpu-arm64.zip", 13569054,
     "41a817b75842d7a1cec716d29c2ffa558194d1520246ce1c2586bcbfb2b9ad9f", "CPU"),
]

RUNTIMES = [
    ModelEntry(
        id=f"llama-cpp-{plat}",
        name=f"llama.cpp server {LLAMA_CPP_TAG} ({plat}, {accel})",
        kind="runtime",
        family="llama.cpp",
        engine="llamacpp",
        description="Prebuilt llama.cpp server that runs the local LLMs above; started on "
        "loopback on demand and stopped when idle",
        license="MIT",
        commercial=True,
        size_bytes=size,
        languages=(),
        tier="light",
        ram_mb=0,
        recommended=not plat.endswith("vulkan"),
        platform=plat.replace("-vulkan", ""),
        alias="llama-server",
        files=(
            FileSpec(
                url=f"{GH}/ggml-org/llama.cpp/releases/download/{LLAMA_CPP_TAG}/llama-{LLAMA_CPP_TAG}-{asset}",
                path=f"runtime/llama.cpp/{plat}/{asset}",
                size=size,
                sha256=sha,
                extract="zip" if asset.endswith(".zip") else "tar.gz",
            ),
        ),
        detect=(f"runtime/llama.cpp/{plat}/**/llama-server*",),
        tags=("runtime", accel.lower().split()[0]),
        homepage="https://github.com/ggml-org/llama.cpp",
    )
    for plat, asset, size, sha, accel in _LLAMA_ASSETS
]


def host_platform() -> str:
    system = _platform.system().lower()
    machine = _platform.machine().lower()
    arch = "arm64" if machine in {"arm64", "aarch64"} else "x86_64"
    if system == "darwin":
        return f"macos-{arch}"
    if system == "windows":
        return f"windows-{arch}"
    return f"linux-{arch}"


@lru_cache(maxsize=1)
def entries() -> tuple[ModelEntry, ...]:
    return tuple(
        WHISPER_CPP + FASTER_WHISPER + PARAKEET + KOKORO + _piper_entries() + LARGE_TTS + LLMS + RUNTIMES
    )


@lru_cache(maxsize=1)
def snapshot_lock() -> dict:
    """Per-file pins for every Hugging Face snapshot (see scripts/hub-lock.py)."""
    try:
        return json.loads(Path(__file__).with_name("snapshots.lock.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def locked_files(entry: ModelEntry) -> list[dict]:
    if entry.hf is None:
        return []
    record = snapshot_lock().get(entry.id)
    if not record or record.get("revision") != entry.hf.revision:
        return []
    return list(record.get("files", []))


def pinned_hashes(entry: ModelEntry) -> dict[str, dict]:
    """Relative destination path -> {size, sha256, git_sha1, md5} for every pinned file."""
    pins: dict[str, dict] = {}
    for spec in entry.files:
        pins[spec.path] = {"size": spec.size, "sha256": spec.sha256, "md5": spec.md5, "git_sha1": ""}
    for item in locked_files(entry):
        pins[f"{entry.hf.dest}/{item['path']}"] = {
            "size": item["size"], "sha256": item["sha256"], "md5": "", "git_sha1": item["git_sha1"],
        }
    return pins


def exact_size(entry: ModelEntry) -> int:
    locked = locked_files(entry)
    if locked:
        return sum(int(item["size"]) for item in locked)
    if entry.files:
        return sum(spec.size for spec in entry.files)
    return entry.size_bytes


def find(model_id: str) -> ModelEntry | None:
    return next((entry for entry in entries() if entry.id == model_id), None)


def by_alias(kind: str, alias: str) -> list[ModelEntry]:
    return [entry for entry in entries() if entry.kind == kind and entry.alias == alias]


def for_platform(entry: ModelEntry, plat: str | None = None) -> bool:
    if not entry.platform:
        return True
    return entry.platform == (plat or host_platform())
