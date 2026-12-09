"""FastAPI inference service.

Endpoints are consumed by the Rust gateway only. Everything runs on-device:
`/tts`, `/stt`, `/llm/*`, `/diarize`, `/chunk`. The service refuses to start
without a token when it is bound to a non-loopback address, and it never
contacts the internet.
"""

from __future__ import annotations

import functools
import hmac
import json
import logging
import os
import tempfile
import threading

from fastapi import (
    APIRouter,
    Depends,
    FastAPI,
    File,
    Form,
    Header,
    HTTPException,
    Request,
    UploadFile,
    WebSocket,
    WebSocketDisconnect,
)
from fastapi.responses import JSONResponse, Response
from pydantic import BaseModel, Field

from . import chat as meeting_chat
from . import dub, hub, model_admin, native, readiness, streaming, voice_design
from .audio import Audio, concat_wav_files, crossfade_concat, normalize, read_wav, resample, wav_bytes
from .chunking import split_text
from .config import settings
from .diarize import diarize as run_diarization
from .effects import PRESETS, apply_effects, resolve_chain
from .providers import llm, stt, tts
from .summarize import TEMPLATES

VERSION = "0.3.0"
logger = logging.getLogger("notevoice.engine")

app = FastAPI(
    title="NoteVoice Engine",
    version=VERSION,
    docs_url=None,
    redoc_url=None,
    openapi_url=None,
)

# Offline mode must be in force before any third-party loader looks at the env.
hub.policy.apply_env()

_LOOPBACK_NAMES = {"localhost", "127.0.0.1", "::1"}


def _host_name(value: str) -> str | None:
    """`Host` header → bare lower-case name, or None when malformed."""
    value = value.strip().lower()
    if value.startswith("["):
        inner, sep, tail = value[1:].partition("]")
        if not sep or (tail and not (tail.startswith(":") and tail[1:].isdigit())):
            return None
        return inner
    name, sep, port = value.rpartition(":")
    if sep:
        return name if port.isdigit() else None
    return value


def host_allowed(value: str) -> bool:
    """Whether an engine request names this machine (or an allowed name).

    Without a token the engine trusts whoever can reach it, so a web page that
    rebinds its own DNS name to 127.0.0.1 must not be able to drive it.
    """
    name = _host_name(value)
    if not name:
        return False
    extra = {
        item.strip().lower()
        for item in os.environ.get("NOTEVOICE_ENGINE_ALLOWED_HOSTS", "").split(",")
        if item.strip()
    }
    if settings.host not in {"0.0.0.0", "::", ""}:
        extra.add(settings.host.lower())
    return name in _LOOPBACK_NAMES or name in extra or value.strip().lower() in extra


class LoopbackGuard:
    """ASGI guard for token-less engines (HTTP and WebSocket alike).

    With a token configured the token is the protection and this is a no-op.
    Without one, requests must name this machine in `Host` and must not come
    from a browser page on another origin.
    """

    def __init__(self, inner):
        self.inner = inner

    async def __call__(self, scope, receive, send):
        if scope["type"] not in {"http", "websocket"} or settings.token:
            return await self.inner(scope, receive, send)
        headers = {key.decode("latin-1"): val.decode("latin-1") for key, val in scope.get("headers", [])}
        reason = None
        host = headers.get("host")
        if host is not None and not host_allowed(host):
            reason = "host is not this machine"
        origin = headers.get("origin")
        if reason is None and origin:
            scheme, _, authority = origin.partition("://")
            if scheme not in {"http", "https"} or not host_allowed(authority):
                reason = "cross-site requests are refused"
        if reason is None:
            return await self.inner(scope, receive, send)
        logger.warning("refused engine request: %s", reason)
        if scope["type"] == "websocket":
            await send({"type": "websocket.close", "code": 1008})
            return
        body = json.dumps({"detail": reason}).encode()
        await send({
            "type": "http.response.start",
            "status": 403,
            "headers": [(b"content-type", b"application/json"), (b"content-length", str(len(body)).encode())],
        })
        await send({"type": "http.response.body", "body": body})


app.add_middleware(LoopbackGuard)


def require_token(x_notevoice_token: str | None = Header(default=None)) -> None:
    # compare_digest keeps the comparison independent of where a guess differs.
    if settings.token and not hmac.compare_digest(x_notevoice_token or "", settings.token):
        raise HTTPException(status_code=401, detail="invalid engine token")


@app.middleware("http")
async def enforce_upload_limit(request: Request, call_next):
    """Refuse oversized bodies before FastAPI buffers them in memory."""
    declared = request.headers.get("content-length", "")
    limit = max(1, settings.max_upload_mb) * 1024 * 1024
    if declared.isdigit() and int(declared) > limit:
        return JSONResponse(
            {"detail": f"upload exceeds the {settings.max_upload_mb} MB limit"},
            status_code=413,
        )
    return await call_next(request)


secure = APIRouter(dependencies=[Depends(require_token)])

# Backpressure: inference is CPU/GPU bound, so admit a bounded number of heavy
# jobs and fail fast (503 + Retry-After) instead of queueing threads until the
# host thrashes. Live caption chunks are not gated: they are tiny and must stay
# responsive while a synthesis job is running.
_slots = threading.BoundedSemaphore(max(1, settings.max_concurrency))


def _busy() -> HTTPException:
    return HTTPException(
        status_code=503,
        detail="engine is busy — retry shortly or raise NOTEVOICE_MAX_CONCURRENCY",
        headers={"Retry-After": "2"},
    )


def guarded(fn):
    """Runs a sync endpoint only while an inference slot is free."""

    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        if not _slots.acquire(blocking=False):
            raise _busy()
        try:
            return fn(*args, **kwargs)
        finally:
            _slots.release()

    return wrapper


def guarded_async(fn):
    """Same contract for async endpoints (the acquisition is non-blocking)."""

    @functools.wraps(fn)
    async def wrapper(*args, **kwargs):
        if not _slots.acquire(blocking=False):
            raise _busy()
        try:
            return await fn(*args, **kwargs)
        finally:
            _slots.release()

    return wrapper


def _header_safe(value: str) -> str:
    cleaned = value.encode("ascii", "ignore").decode("ascii").replace("\n", " ").strip()
    return (cleaned or "none")[:280]


class EffectIn(BaseModel):
    kind: str
    amount: float = 0.5


class TtsIn(BaseModel):
    text: str
    engine: str = ""
    voice: str | None = None
    sample_path: str | None = None
    language: str = "en"
    effects: list[EffectIn] = Field(default_factory=list)
    seed: int = 0
    persona: str = ""
    """Several reference clips (multi-sample cloning); merged before synthesis."""
    sample_paths: list[str] = Field(default_factory=list)
    chunk_chars: int = 800
    crossfade_ms: int = 45
    speed: float = 1.0


class ChunkIn(BaseModel):
    text: str
    max_chars: int = 800


class ProviderCreds(BaseModel):
    """Optional per-request secrets for opt-in cloud providers (never stored by the engine)."""

    api_key: str = ""
    base_url: str = ""

    def creds(self) -> llm.Credentials:
        return llm.Credentials(api_key=self.api_key, base_url=self.base_url)


class RefineIn(ProviderCreds):
    text: str
    level: str = "dictation"
    persona: str = ""
    provider: str = ""


class SummarizeIn(ProviderCreds):
    transcript: str
    template: str = "standard"
    provider: str = ""
    model: str = ""
    title: str = ""
    language: str = "en"
    custom_prompt: str = ""


class TranslateIn(ProviderCreds):
    lines: list[str]
    target: str
    provider: str = ""
    model: str = ""
    glossary: str = ""


@app.get("/health")
def health() -> dict:
    tts_catalog = tts.catalog()
    stt_catalog = stt.catalog()
    return {
        "status": "ok",
        "service": "notevoice-engine",
        "version": VERSION,
        "native": {
            "available": native.available(),
            "version": native.version(),
            "error": native.last_error(),
        },
        "allow_mock": settings.allow_mock,
        "output_sample_rate": settings.output_sample_rate,
        "streaming_sessions": streaming.active_sessions(),
        "max_concurrency": settings.max_concurrency,
        # Live view of the admission gate (BoundedSemaphore keeps the count).
        "available_slots": _slots._value,
        "engines": {
            "tts": tts_catalog,
            "stt": stt_catalog,
            "llm": llm.catalog(),
        },
        "providers": [entry["name"] for entry in llm.catalog() if entry["available"]],
        "offline": hub.policy.is_offline(),
    }


@secure.get("/engines")
def engines() -> dict:
    return {"tts": tts.catalog(), "stt": stt.catalog(), "llm": llm.catalog()}


@secure.get("/voices/presets")
def voice_presets() -> dict:
    return {"presets": tts.presets()}


@secure.get("/effects/presets")
def effect_presets() -> dict:
    return {"presets": PRESETS}


@secure.get("/templates")
def templates() -> dict:
    return {"templates": TEMPLATES}


@secure.post("/tts")
@guarded
def synthesize(request: TtsIn) -> Response:
    text = (request.text or "").strip()
    if not text:
        raise HTTPException(status_code=400, detail="text is required")
    if len(text) > settings.max_chars:
        raise HTTPException(
            status_code=400,
            detail=f"text exceeds the {settings.max_chars} character limit (auto-chunking handles long scripts)",
        )

    engine, warning = tts.resolve(request.engine)
    if engine is None:
        raise HTTPException(status_code=503, detail=warning or "no TTS engine available")

    if request.persona.strip() and request.persona:
        text = llm.refine(text, "persona", request.persona)

    chunks = split_text(text, max(80, min(request.chunk_chars, 5000)))
    if not chunks:
        raise HTTPException(status_code=400, detail="nothing to synthesise")

    reference, temporary = _reference_path(request)
    try:
        pieces = []
        for chunk in chunks:
            samples, rate = engine.synthesize(
                chunk,
                voice=request.voice,
                language=request.language,
                sample_path=reference,
                seed=request.seed,
                speed=max(0.5, min(2.0, request.speed or 1.0)),
            )
            pieces.append(resample(samples, rate, settings.output_sample_rate))

        joined = crossfade_concat(
            pieces, settings.output_sample_rate, max(0, min(request.crossfade_ms, 200))
        )
        chain = resolve_chain([effect.model_dump() for effect in request.effects])
        processed = apply_effects(joined, settings.output_sample_rate, chain)
        final = normalize(processed)
        payload = wav_bytes(final, settings.output_sample_rate)
    finally:
        if temporary:
            try:
                os.unlink(temporary)
            except OSError:
                pass

    duration_ms = int(round(len(final) * 1000 / settings.output_sample_rate))
    headers = {
        "x-notevoice-engine": _header_safe(engine.name),
        "x-notevoice-chunks": str(len(chunks)),
        "x-notevoice-duration-ms": str(duration_ms),
        "x-notevoice-sample-rate": str(settings.output_sample_rate),
        "x-notevoice-mock": "true" if engine.name == "mock" else "false",
        "x-notevoice-samples": str(len(request.sample_paths) or (1 if reference else 0)),
        "x-notevoice-requested-engine": _header_safe(request.engine or settings.default_tts_engine),
    }
    if warning:
        headers["x-notevoice-warning"] = _header_safe(warning)
    return Response(content=payload, media_type="audio/wav", headers=headers)


def _reference_path(request: TtsIn) -> tuple[str | None, str | None]:
    """Returns the reference clip to condition on, plus a temp file to remove."""
    if not request.sample_paths:
        return request.sample_path, None
    merged = concat_wav_files(request.sample_paths)
    if merged is None:
        return request.sample_path, None
    handle = tempfile.NamedTemporaryFile(suffix=".wav", delete=False)
    try:
        handle.write(wav_bytes(merged.samples, merged.sample_rate))
    finally:
        handle.close()
    return handle.name, handle.name


@secure.post("/stt")
@guarded_async
async def transcribe(
    audio: UploadFile = File(...),
    model: str = Form(""),
    language: str = Form("auto"),
    diarize: bool = Form(False),
    engine: str = Form(""),
    timestamps: str = Form("segments"),
    speakers: int = Form(0),
) -> dict:
    payload = await audio.read()
    if not payload:
        raise HTTPException(status_code=400, detail="empty audio upload")
    try:
        parsed = read_wav(payload)
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error

    try:
        result = stt.transcribe(
            parsed, model or settings.default_stt_model, language, prefer=engine, words=timestamps == "words"
        )
    except RuntimeError as error:
        raise HTTPException(status_code=503, detail=str(error)) from error
    data = result.as_dict()

    if diarize and result.segments:
        turns = run_diarization(parsed.samples, parsed.sample_rate, speakers=speakers or None)
        segments = data["segments"]
        for segment in segments:
            midpoint = (segment["start_ms"] + segment["end_ms"]) / 2
            match = next((turn for turn in turns if turn.start_ms <= midpoint <= turn.end_ms), None)
            if match is None and turns:
                match = min(turns, key=lambda turn: min(abs(midpoint - turn.start_ms), abs(midpoint - turn.end_ms)))
            segment["speaker"] = match.speaker if match else "Speaker 1"
        data["speakers"] = sorted({segment["speaker"] for segment in segments})
    return data


@secure.post("/diarize")
@guarded_async
async def diarize_endpoint(audio: UploadFile = File(...)) -> dict:
    payload = await audio.read()
    try:
        parsed: Audio = read_wav(payload)
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    turns = run_diarization(parsed.samples, parsed.sample_rate)
    return {
        "duration_ms": parsed.duration_ms,
        "turns": [
            {"start_ms": turn.start_ms, "end_ms": turn.end_ms, "speaker": turn.speaker}
            for turn in turns
        ],
        "speakers": sorted({turn.speaker for turn in turns}),
    }


@secure.post("/llm/summarize")
@guarded
def summarize(request: SummarizeIn) -> dict:
    if not (request.transcript or "").strip():
        raise HTTPException(status_code=400, detail="transcript is required")
    result = llm.summarize(
        request.transcript,
        template=request.template,
        provider=request.provider,
        model=request.model,
        title=request.title,
        language=request.language,
        creds=request.creds(),
        custom_prompt=request.custom_prompt,
    )
    return {
        "content_md": result.content_md,
        "actions": result.actions,
        "provider": result.provider,
        "model": result.model,
        "keywords": result.keywords,
        "warning": result.warning,
    }


@secure.post("/llm/refine")
@guarded
def refine(request: RefineIn) -> dict:
    return {
        "text": llm.refine(
            request.text, level=request.level, persona=request.persona,
            provider=request.provider, creds=request.creds(),
        ),
        "level": request.level,
    }


@secure.post("/llm/compose")
@guarded
def compose(payload: dict) -> dict:
    persona = str(payload.get("persona", ""))
    topic = str(payload.get("topic", ""))
    provider = str(payload.get("provider", ""))
    return {"text": llm.compose_line(persona, topic, provider=provider)}


@secure.post("/llm/translate")
@guarded
def translate(request: TranslateIn) -> dict:
    if len(request.lines) > 200:
        raise HTTPException(status_code=400, detail="translate at most 200 lines per call")
    if not request.target.strip():
        raise HTTPException(status_code=400, detail="target language is required")
    try:
        lines = llm.translate(
            request.lines, request.target, provider=request.provider, model=request.model,
            creds=request.creds(), glossary=request.glossary,
        )
    except (RuntimeError, ValueError) as error:
        raise HTTPException(status_code=503, detail=str(error)) from error
    except hub.policy.OfflineError as error:
        raise HTTPException(status_code=403, detail=str(error)) from error
    return {"lines": lines, "target": request.target}


@secure.post("/chunk")
def chunk(request: ChunkIn) -> dict:
    chunks = split_text(request.text, max(8, min(request.max_chars, 5000)))
    return {"chunks": chunks, "count": len(chunks)}


@secure.post("/stt/chunk")
async def transcribe_chunk(
    audio: UploadFile = File(...),
    session_id: str = Form("default"),
    model: str = Form(""),
    language: str = Form("auto"),
    final: bool = Form(False),
) -> dict:
    """Streaming ASR over plain HTTP: send 0.5-3 s WAV chunks, get partials.

    Browsers use this when a WebSocket is unavailable; the response carries the
    same shape as a WebSocket `partial`/`final` frame.
    """
    payload = await audio.read()
    if not payload:
        raise HTTPException(status_code=400, detail="empty audio chunk")
    try:
        parsed = read_wav(payload)
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error

    config = streaming.StreamingConfig(
        model=model or settings.default_stt_model,
        language=language,
    )
    session = streaming.get_session(session_id, config)
    result = session.push(parsed.samples, parsed.sample_rate)
    if final:
        result = session.finish()
        streaming.drop_session(session_id)
    return {"type": "final" if result.get("final") else "partial", **result}


@app.websocket("/stt/stream")
async def stt_stream(websocket: WebSocket) -> None:
    """Live partial transcripts over a WebSocket.

    Protocol: server sends `{"type":"ready"}`; client sends binary PCM16 mono
    frames (16 kHz) or `{"type":"stop"}`; server replies with `partial` and
    `final` frames. Audio never leaves the host.
    """
    if settings.token and not hmac.compare_digest(
        websocket.query_params.get("token", ""), settings.token
    ):
        await websocket.close(code=1008)
        return
    await websocket.accept()

    config = streaming.StreamingConfig(
        model=websocket.query_params.get("model", "") or settings.default_stt_model,
        language=websocket.query_params.get("language", "auto"),
    )
    session = streaming.StreamingSession(config=config)
    await websocket.send_json({"type": "ready", "sample_rate": config.sample_rate})
    try:
        while True:
            message = await websocket.receive()
            if message.get("type") == "websocket.disconnect":
                break
            if message.get("bytes"):
                samples = streaming.pcm16_to_float(message["bytes"])
                await websocket.send_json({"type": "partial", **session.push(samples, config.sample_rate)})
                continue
            text = message.get("text")
            if text:
                try:
                    payload = json.loads(text)
                except json.JSONDecodeError:
                    continue
                if payload.get("type") in {"stop", "finish"}:
                    await websocket.send_json({"type": "final", **session.finish()})
                    break
    except WebSocketDisconnect:
        pass
    finally:
        try:
            await websocket.close()
        except RuntimeError:
            pass


class ChatIn(ProviderCreds):
    question: str
    transcript: str
    provider: str = ""
    model: str = ""


@secure.post("/chat")
@guarded
def chat(request: ChatIn) -> dict:
    """Grounded question answering over a single meeting transcript."""
    try:
        return meeting_chat.answer(
            request.question,
            request.transcript,
            provider=request.provider,
            model=request.model,
            creds=request.creds(),
        )
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


@secure.get("/models")
def list_models() -> dict:
    return model_admin.inventory()


class ModelDownloadIn(BaseModel):
    url: str = ""


@secure.post("/models/{name}/download")
def download_model(name: str, request: ModelDownloadIn | None = None) -> dict:
    """Legacy alias of ``POST /hub/install``: queues a verified download."""
    if request and request.url:
        raise HTTPException(
            status_code=400,
            detail="custom download URLs are not accepted; install a pinned catalogue model instead",
        )
    return _install(name)


@secure.post("/models/{name}/unload")
def unload_model(name: str) -> dict:
    return model_admin.unload(name)


# ---------------------------------------------------------------- model hub --

class InstallIn(BaseModel):
    id: str


class PolicyIn(BaseModel):
    offline: bool


class PackExportIn(BaseModel):
    ids: list[str]


class PathIn(BaseModel):
    path: str
    apply: bool = False


def _install(model_id: str) -> dict:
    try:
        job = hub.downloader.manager.submit(model_id)
    except KeyError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except hub.policy.OfflineError as error:
        raise HTTPException(status_code=403, detail=str(error)) from error
    return {"job": job.public()}


@secure.get("/hub/catalog")
def hub_catalog(kind: str = "", q: str = "", installed: bool = False) -> dict:
    return hub.listing(kind=kind, query=q, installed_only=installed)


@secure.get("/hub/status")
def hub_status() -> dict:
    return hub.summary()


@secure.get("/hub/system")
def hub_system(probe: bool = False) -> dict:
    return hub.system.check(probe_network=probe)


@secure.post("/hub/install")
def hub_install(request: InstallIn) -> dict:
    return _install(request.id)


@secure.get("/hub/jobs")
def hub_jobs() -> dict:
    return {"jobs": hub.downloader.manager.jobs()}


@secure.get("/hub/jobs/{job_id}")
def hub_job(job_id: str) -> dict:
    job = hub.downloader.manager.get(job_id)
    if job is None:
        raise HTTPException(status_code=404, detail="unknown job")
    return {"job": job.public()}


@secure.delete("/hub/jobs/{job_id}")
def hub_cancel(job_id: str) -> dict:
    try:
        return {"job": hub.downloader.manager.cancel(job_id).public()}
    except KeyError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error


@secure.delete("/hub/models/{model_id}")
def hub_delete(model_id: str) -> dict:
    entry = hub.catalog.find(model_id)
    if entry is None:
        raise HTTPException(status_code=404, detail=f"unknown model: {model_id}")
    if hub.downloader.manager.active_for(model_id):
        raise HTTPException(status_code=409, detail="cancel the running download first")
    model_admin.unload(entry.engine)
    result = hub.store.delete(entry)
    result["disk"] = hub.store.disk()
    return result


@secure.post("/hub/policy")
def hub_policy(request: PolicyIn) -> dict:
    try:
        return hub.policy.set_offline(request.offline)
    except hub.policy.OfflineError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error


@secure.post("/hub/packs/export")
@guarded
def hub_export(request: PackExportIn) -> dict:
    try:
        return hub.packs.export_pack(request.ids)
    except hub.packs.PackError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


@secure.get("/hub/packs")
def hub_packs() -> dict:
    folder = hub.packs.packs_dir()
    items = []
    if folder.exists():
        for path in sorted(folder.glob("*.nvpack"), key=lambda p: p.stat().st_mtime, reverse=True):
            items.append({"name": path.name, "path": str(path), "bytes": path.stat().st_size,
                          "modified": int(path.stat().st_mtime)})
    return {"folder": str(folder), "packs": items}


@secure.post("/hub/packs/import")
@guarded
def hub_import(request: PathIn) -> dict:
    try:
        return hub.packs.import_pack(request.path)
    except hub.packs.PackError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except (OSError, ValueError) as error:
        raise HTTPException(status_code=400, detail=f"could not read the pack: {type(error).__name__}") from error


@secure.post("/hub/scan")
@guarded
def hub_scan(request: PathIn) -> dict:
    try:
        return hub.packs.scan_folder(request.path, apply=request.apply)
    except hub.packs.PackError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


@secure.get("/hub/llm")
def hub_llm() -> dict:
    return hub.runtime.status()


@secure.post("/hub/llm/stop")
def hub_llm_stop() -> dict:
    return {"stopped": hub.runtime.unload()}


# ------------------------------------------------------------------ dubbing --

class DubCreateIn(BaseModel):
    source_path: str
    title: str = ""
    target_language: str
    source_language: str = "auto"
    voice_mode: str = "clone"
    engine: str = ""
    voice: str = ""
    mix: str = "voiceover"
    consent: bool = False
    glossary: str = ""
    copy_source: bool = False


class DubPatchIn(BaseModel):
    title: str | None = None
    target_language: str | None = None
    engine: str | None = None
    voice: str | None = None
    voice_mode: str | None = None
    mix: str | None = None
    glossary: str | None = None


class DubLineIn(BaseModel):
    text: str | None = None
    locked: bool | None = None


class DubGenerateIn(BaseModel):
    line_ids: list[str] = Field(default_factory=list)
    force: bool = False


class DubTranslateIn(ProviderCreds):
    provider: str = ""


class DubPasteIn(BaseModel):
    text: str
    apply: bool = False


class DubExportIn(BaseModel):
    format: str
    keep_original_track: bool = False
    skip_stale: bool = False


def _dub_call(fn, *args, **kwargs):
    try:
        return fn(*args, **kwargs)
    except KeyError as error:
        raise HTTPException(status_code=404, detail=f"not found: {error}") from error
    except dub.DubError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except hub.policy.OfflineError as error:
        raise HTTPException(status_code=403, detail=str(error)) from error


@secure.get("/dub/languages")
def dub_languages() -> dict:
    return {"languages": dub.LANGUAGES, "ffmpeg": bool(dub.ffmpeg())}


@secure.get("/dub/projects")
def dub_list() -> dict:
    return {"projects": dub.list_projects(), "jobs": dub.jobs()}


@secure.post("/dub/projects")
def dub_create(request: DubCreateIn) -> dict:
    return _dub_call(dub.create, request.source_path, request.title, request.target_language,
                     source_language=request.source_language, voice_mode=request.voice_mode,
                     engine=request.engine, voice=request.voice, mix=request.mix,
                     consent=request.consent, glossary=request.glossary, copy_source=request.copy_source)


@secure.get("/dub/projects/{project_id}")
def dub_get(project_id: str) -> dict:
    project = _dub_call(dub.load, project_id)
    for line in project["lines"]:
        line["stale"] = bool(line.get("take")) and dub._stale(project, line)
    return {"project": project, "summary": dub.summary(project), "jobs": dub.jobs(project_id)}


@secure.patch("/dub/projects/{project_id}")
def dub_patch(project_id: str, request: DubPatchIn) -> dict:
    def apply():
        with dub._lock:
            project = dub.load(project_id)
            if request.title is not None:
                project["title"] = request.title[:200]
            if request.target_language is not None:
                if request.target_language not in dub.LANGUAGES:
                    raise dub.DubError("unsupported target language")
                project["target_language"] = request.target_language
            for key in ("engine", "voice"):
                value = getattr(request, key)
                if value is not None:
                    project["voice"][key] = value
            if request.voice_mode is not None:
                if request.voice_mode == "clone" and not project["voice"].get("consent"):
                    raise dub.DubError("cloning needs the speaker's consent (set when the project was created)")
                project["voice"]["mode"] = request.voice_mode
            if request.mix is not None:
                project["mix"] = request.mix if request.mix in {"voiceover", "replace"} else project["mix"]
            if request.glossary is not None:
                project["glossary"] = request.glossary[:2000]
            return dub.save(project)
    return {"project": _dub_call(apply)}


@secure.delete("/dub/projects/{project_id}")
def dub_delete(project_id: str) -> dict:
    return {"deleted": _dub_call(dub.delete, project_id)}


@secure.patch("/dub/projects/{project_id}/lines/{line_id}")
def dub_line(project_id: str, line_id: str, request: DubLineIn) -> dict:
    return {"line": _dub_call(dub.update_line, project_id, line_id, request.text, request.locked)}


@secure.post("/dub/projects/{project_id}/translate")
def dub_translate(project_id: str, request: DubTranslateIn) -> dict:
    return {"job": _dub_call(dub.translate, project_id, request.provider, request.creds())}


@secure.post("/dub/projects/{project_id}/lines/{line_id}/shorten")
@guarded
def dub_shorten(project_id: str, line_id: str, request: DubTranslateIn) -> dict:
    try:
        return _dub_call(dub.shorten, project_id, line_id, request.provider, request.creds())
    except (RuntimeError, ValueError) as error:
        raise HTTPException(status_code=503, detail=str(error)) from error


@secure.post("/dub/projects/{project_id}/paste")
def dub_paste(project_id: str, request: DubPasteIn) -> dict:
    return _dub_call(dub.paste, project_id, request.text, request.apply)


@secure.post("/dub/projects/{project_id}/generate")
def dub_generate(project_id: str, request: DubGenerateIn) -> dict:
    return {"job": _dub_call(dub.generate, project_id, request.line_ids or None, request.force)}


@secure.post("/dub/projects/{project_id}/export")
def dub_export(project_id: str, request: DubExportIn) -> dict:
    return {"job": _dub_call(dub.export, project_id, request.format, request.keep_original_track, request.skip_stale)}


@secure.get("/dub/jobs/{job_id}")
def dub_job(job_id: str) -> dict:
    job = dub.get_job(job_id)
    if job is None:
        raise HTTPException(status_code=404, detail="unknown job")
    return {"job": job}


@secure.get("/voices/design/starting-points")
def design_starting_points() -> dict:
    return {"starting_points": voice_design.starting_points()}


class DescribeIn(BaseModel):
    description: str


@secure.post("/voices/design/describe")
def design_describe(request: DescribeIn) -> dict:
    return voice_design.describe(request.description[:2000])


@secure.get("/readiness")
def readiness_report(engine: str = "") -> dict:
    return readiness.report(engine)


app.include_router(secure)
