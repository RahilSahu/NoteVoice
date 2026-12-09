"""LLM providers for summaries, meeting chat, dictation polish, personas and translation.

Local first, always:

* ``local``      — deterministic extractive summariser + rule-based cleanup (no model)
* ``llamacpp``   — a GGUF model from the model hub on the managed llama.cpp runtime
* ``ollama``     — Ollama on loopback
* ``openai-compatible`` — any local OpenAI-style server (vLLM, LM Studio, llama.cpp)

Cloud providers (Meetily parity: ``anthropic``, ``openai``, ``groq``,
``openrouter``) are strictly opt-in: they need an API key the operator enters,
they only ever receive transcript *text* (never audio), and offline mode
refuses them outright. ``auto`` picks the best local option that is ready.
"""

from __future__ import annotations

import json
import re
import urllib.error
import urllib.request
from dataclasses import dataclass

from ..config import settings
from ..hub import policy, runtime
from ..refine import refine_text, remove_self_corrections
from ..summarize import (
    SummaryResult,
    merge_llm_summary,
    summarize_extractive,
    summary_prompt,
)

DEFAULT_PROVIDER_ORDER = ["llamacpp", "ollama", "openai-compatible", "local"]
SYSTEM_PROMPT = "You are a precise, private meeting assistant. Never invent facts that are not in the input."

CLOUD = {
    "anthropic": {"base": "https://api.anthropic.com/v1", "model": "claude-sonnet-4-5", "env": "NOTEVOICE_ANTHROPIC_API_KEY"},
    "openai": {"base": "https://api.openai.com/v1", "model": "gpt-4.1-mini", "env": "NOTEVOICE_OPENAI_CLOUD_API_KEY"},
    "groq": {"base": "https://api.groq.com/openai/v1", "model": "llama-3.3-70b-versatile", "env": "NOTEVOICE_GROQ_API_KEY"},
    "openrouter": {"base": "https://openrouter.ai/api/v1", "model": "meta-llama/llama-3.3-70b-instruct", "env": "NOTEVOICE_OPENROUTER_API_KEY"},
}
ALIASES = {"local-llm": "llamacpp", "llama.cpp": "llamacpp", "llama-cpp": "llamacpp", "claude": "anthropic"}


@dataclass
class Credentials:
    """Per-request secrets from the gateway; never logged, never stored here."""

    api_key: str = ""
    base_url: str = ""


def _normalize(provider: str) -> str:
    name = (provider or settings.summary_provider or "local").strip().lower()
    return ALIASES.get(name, name)


def _post_json(url: str, payload: dict, headers: dict | None = None, timeout: float = 180.0) -> dict:
    body = json.dumps(payload).encode("utf-8")
    request = urllib.request.Request(url, data=body, method="POST")
    request.add_header("Content-Type", "application/json")
    for key, value in (headers or {}).items():
        request.add_header(key, value)
    with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310 - fixed hosts
        return json.loads(response.read().decode("utf-8"))


def _get_json(url: str, timeout: float = 2.0) -> dict:
    request = urllib.request.Request(url, method="GET")
    with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310
        return json.loads(response.read().decode("utf-8"))


def ollama_available() -> bool:
    try:
        _get_json(f"{settings.ollama_url.rstrip('/')}/api/tags")
        return True
    except (urllib.error.URLError, OSError, ValueError, TimeoutError):
        return False


_REACH: dict[str, tuple[float, bool]] = {}


def openai_available() -> bool:
    """Configured *and* answering on /models (cached for 15 s)."""
    import time

    base = settings.openai_base_url.strip().rstrip("/")
    if not base:
        return False
    cached = _REACH.get(base)
    if cached and time.time() - cached[0] < 15:
        return cached[1]
    try:
        request = urllib.request.Request(f"{base}/models", headers={"Authorization": f"Bearer {settings.openai_api_key or 'local'}"})
        with urllib.request.urlopen(request, timeout=1.5):  # noqa: S310 - operator-configured local server
            ok = True
    except urllib.error.HTTPError as error:
        ok = error.code in {401, 403}  # it is there, it just wants a key
    except (urllib.error.URLError, OSError, ValueError, TimeoutError):
        ok = False
    _REACH[base] = (time.time(), ok)
    return ok


def _cloud_key(provider: str, creds: Credentials | None) -> str:
    import os

    if creds and creds.api_key:
        return creds.api_key
    return os.environ.get(CLOUD[provider]["env"], "").strip()


def provider_ready(provider: str, creds: Credentials | None = None) -> tuple[bool, str]:
    provider = _normalize(provider)
    if provider == "local":
        return True, ""
    if provider == "llamacpp":
        return runtime.availability()
    if provider == "ollama":
        return (True, "") if ollama_available() else (False, "Ollama is not reachable on loopback")
    if provider in {"openai-compatible"}:
        if creds and creds.base_url:
            return True, ""
        return (True, "") if openai_available() else (False, f"no OpenAI-compatible server at {settings.openai_base_url}")
    if provider in CLOUD:
        if policy.is_offline():
            return False, "offline mode is on — cloud providers are disabled"
        if not _cloud_key(provider, creds):
            return False, f"no API key for {provider} (add one in Settings → AI providers)"
        return True, ""
    if provider == "auto":
        return True, ""
    return False, f"unknown provider: {provider}"


def best_local() -> str:
    for candidate in ("llamacpp", "ollama"):
        ok, _ = provider_ready(candidate)
        if ok:
            return candidate
    return "local"


def catalog() -> list[dict]:
    llama_ok, llama_reason = runtime.availability()
    chosen = runtime.resolve_model()
    entries = [
        {
            "name": "local",
            "kind": "llm",
            "description": "Deterministic extractive summariser + rule-based dictation cleanup (always offline)",
            "available": True,
            "reason": "",
            "model": "extractive-v1",
            "cloud": False,
        },
        {
            "name": "llamacpp",
            "kind": "llm",
            "description": "Local GGUF model from the model hub on the managed llama.cpp runtime",
            "available": llama_ok,
            "reason": llama_reason,
            "model": chosen["id"] if chosen else "",
            "models": [item["id"] for item in runtime.installed_models()],
            "cloud": False,
        },
        {
            "name": "ollama",
            "kind": "llm",
            "description": f"Ollama at {settings.ollama_url} (local models, e.g. qwen2.5, llama3.2)",
            "available": ollama_available(),
            "reason": "" if ollama_available() else "Ollama is not reachable on loopback",
            "model": settings.ollama_model,
            "cloud": False,
        },
        {
            "name": "openai-compatible",
            "kind": "llm",
            "description": f"Any local OpenAI-compatible server at {settings.openai_base_url} (vLLM, LM Studio, llama.cpp)",
            "available": openai_available(),
            "reason": "" if openai_available() else f"no OpenAI-compatible server answering at {settings.openai_base_url}",
            "model": settings.openai_model,
            "cloud": False,
        },
    ]
    for name, meta in CLOUD.items():
        ok, reason = provider_ready(name)
        entries.append(
            {
                "name": name,
                "kind": "llm",
                "description": f"Cloud ({meta['base'].split('/')[2]}): sends transcript text, never audio. Opt-in.",
                "available": ok,
                "reason": reason,
                "model": meta["model"],
                "cloud": True,
            }
        )
    return entries


def chat_messages(messages: list[dict], provider: str, model: str = "", creds: Credentials | None = None,
                  temperature: float = 0.2, max_tokens: int = 1536) -> tuple[str, str]:
    """Runs one chat completion; returns (text, model)."""
    provider = _normalize(provider)
    if provider == "auto":
        provider = best_local()
    if provider == "local":
        raise ValueError("the local extractive engine does not chat")

    if provider == "llamacpp":
        return runtime.chat(messages, model=model, temperature=temperature, max_tokens=max_tokens)

    if provider == "ollama":
        payload = {
            "model": model or settings.ollama_model,
            "messages": messages,
            "stream": False,
            "options": {"temperature": temperature},
        }
        data = _post_json(f"{settings.ollama_url.rstrip('/')}/api/chat", payload)
        text = (data.get("message") or {}).get("content") or data.get("response", "")
        return runtime.strip_reasoning(str(text)), model or settings.ollama_model

    if provider == "openai-compatible":
        base = (creds.base_url if creds and creds.base_url else settings.openai_base_url).rstrip("/")
        key = (creds.api_key if creds and creds.api_key else settings.openai_api_key) or "local"
        payload = {"model": model or settings.openai_model, "messages": messages, "temperature": temperature,
                   "max_tokens": max_tokens}
        data = _post_json(f"{base}/chat/completions", payload, headers={"Authorization": f"Bearer {key}"})
        choices = data.get("choices") or []
        return runtime.strip_reasoning(str(choices[0]["message"]["content"] if choices else "")), payload["model"]

    if provider in CLOUD:
        policy.require_network(f"the {provider} cloud provider")
        key = _cloud_key(provider, creds)
        if not key:
            raise RuntimeError(f"no API key configured for {provider}")
        meta = CLOUD[provider]
        used = model or meta["model"]
        if provider == "anthropic":
            system = "\n".join(m["content"] for m in messages if m["role"] == "system")
            turns = [m for m in messages if m["role"] != "system"]
            payload = {"model": used, "max_tokens": max_tokens, "temperature": temperature, "messages": turns}
            if system:
                payload["system"] = system
            data = _post_json(
                f"{meta['base']}/messages",
                payload,
                headers={"x-api-key": key, "anthropic-version": "2023-06-01"},
                timeout=300,
            )
            text = "".join(block.get("text", "") for block in data.get("content", []) if block.get("type") == "text")
            return text.strip(), used
        headers = {"Authorization": f"Bearer {key}"}
        if provider == "openrouter":
            headers.update({"HTTP-Referer": "https://notevoice.local", "X-Title": "NoteVoice"})
        payload = {"model": used, "messages": messages, "temperature": temperature, "max_tokens": max_tokens}
        data = _post_json(f"{meta['base']}/chat/completions", payload, headers=headers, timeout=300)
        choices = data.get("choices") or []
        return str(choices[0]["message"]["content"] if choices else "").strip(), used

    raise ValueError(f"unknown provider: {provider}")


def _chat(prompt: str, provider: str, model: str, creds: Credentials | None = None) -> tuple[str, str]:
    return chat_messages(
        [{"role": "system", "content": SYSTEM_PROMPT}, {"role": "user", "content": prompt}],
        provider, model, creds,
    )


_ERRORS = (urllib.error.URLError, OSError, ValueError, KeyError, TimeoutError, RuntimeError)


def summarize(
    transcript: str,
    template: str = "standard",
    provider: str = "",
    model: str = "",
    title: str = "",
    language: str = "en",
    creds: Credentials | None = None,
    custom_prompt: str = "",
) -> SummaryResult:
    extractive = summarize_extractive(transcript, template=template, title=title, language=language)
    provider = _normalize(provider)
    if provider == "auto":
        provider = best_local()
    if provider == "local":
        return extractive
    ok, reason = provider_ready(provider, creds)
    if not ok:
        extractive.warning = reason  # type: ignore[attr-defined]
        return extractive
    try:
        prompt = summary_prompt(transcript, template, title, custom=custom_prompt, language=language)
        markdown, used_model = _chat(prompt, provider, model, creds)
        if len(markdown) < 40:
            return extractive
        markdown = re.sub(r"^```(?:markdown)?|```$", "", markdown, flags=re.MULTILINE).strip()
        return merge_llm_summary(markdown, extractive, provider, used_model)
    except _ERRORS as error:
        extractive.warning = f"{provider} failed ({error}); used the offline summary"  # type: ignore[attr-defined]
        return extractive


def refine(text: str, level: str = "dictation", persona: str = "", provider: str = "", creds: Credentials | None = None) -> str:
    """Cleans dictation, optionally polishing or rewriting in a persona via an LLM."""
    cleaned = refine_text(text, level=level, persona=persona)
    if level in {"self-corrections", "corrected"}:
        cleaned = remove_self_corrections(cleaned)

    provider = _normalize(provider)
    if provider == "auto":
        provider = best_local()
    wants_llm = bool(persona.strip()) or level in {"polish", "formal", "email", "bullets"}
    if not wants_llm or provider == "local":
        return cleaned
    ok, _ = provider_ready(provider, creds)
    if not ok:
        return cleaned

    instructions = {
        "polish": "Fix grammar and punctuation, remove filler, keep the speaker's wording.",
        "formal": "Rewrite in a clear, professional register.",
        "email": "Turn this dictation into a short, well-structured email body.",
        "bullets": "Turn this dictation into concise bullet points.",
    }.get(level, "")
    if persona.strip():
        instructions = f"Rewrite so it sounds like this persona: {persona.strip()}. {instructions}"
    prompt = (
        f"{instructions}\nKeep every fact, number, name and commitment exactly as stated. "
        "Reply with the rewritten text only.\n\n"
        f"Text:\n{cleaned}"
    )
    try:
        rewritten, _ = _chat(prompt, provider, "", creds)
        return rewritten.strip() or cleaned
    except _ERRORS:
        return cleaned


def answer(prompt: str, provider: str = "", model: str = "", creds: Credentials | None = None) -> str:
    """Single grounded answer from an LLM provider (meeting chat)."""
    provider = _normalize(provider)
    if provider == "auto":
        provider = best_local()
    if provider == "local":
        raise ValueError("the local extractive reader handles this without an LLM")
    ok, reason = provider_ready(provider, creds)
    if not ok:
        raise RuntimeError(reason)
    text, _ = _chat(prompt, provider, model, creds)
    return text.strip()


def translate(lines: list[str], target: str, provider: str = "", model: str = "",
              creds: Credentials | None = None, glossary: str = "") -> list[str]:
    """Translates a batch of lines, keeping one output line per input line."""
    if not lines:
        return []
    provider = _normalize(provider)
    if provider in {"auto", "local"}:
        provider = best_local()
    if provider == "local":
        raise RuntimeError("translation needs a local LLM — install one in Settings → Models")
    numbered = "\n".join(f"{index + 1}. {line}" for index, line in enumerate(lines))
    prompt = (
        f"Translate each numbered line into {target}. Keep the numbering, one line per number, "
        "no commentary. Keep names, numbers and technical terms."
        + (f"\nGlossary (keep these exactly): {glossary}" if glossary.strip() else "")
        + f"\n\n{numbered}"
    )
    text, _ = _chat(prompt, provider, model, creds)
    result = [""] * len(lines)
    for raw in text.splitlines():
        match = re.match(r"\s*(\d+)[.)]\s*(.*)", raw)
        if match:
            index = int(match.group(1)) - 1
            if 0 <= index < len(lines):
                result[index] = match.group(2).strip()
    # Lines the model skipped are retried one by one so nothing shifts.
    for index, value in enumerate(result):
        if not value:
            single, _ = _chat(
                f"Translate into {target}. Reply with the translation only.\n\n{lines[index]}", provider, model, creds
            )
            result[index] = single.strip().splitlines()[0] if single.strip() else lines[index]
    return result


def compose_line(persona: str, topic: str = "", provider: str = "", creds: Credentials | None = None) -> str:
    """Generates an in-character line (the 'Compose' action on a voice profile)."""
    if not persona.strip():
        return ""
    prompt = (
        f"You are this persona: {persona.strip()}\n"
        f"Write one short, natural spoken line{' about ' + topic if topic else ''} in character. "
        "Reply with the line only."
    )
    provider = _normalize(provider)
    if provider == "auto":
        provider = best_local()
    if provider == "local":
        return ""
    try:
        line, _ = _chat(prompt, provider, "", creds)
        return line.strip()
    except _ERRORS:
        return ""
