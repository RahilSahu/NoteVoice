"""Deterministic dictation clean-up.

Runs with zero models so the dictation path is useful before any weights are
downloaded: removes fillers, stutters and false starts, repairs spacing and
capitalisation, and protects technical terms (camelCase, snake_case, version
numbers, acronyms).
"""

from __future__ import annotations

import re

FILLERS = {
    "um", "umm", "uh", "uhh", "er", "erm", "ah", "ahh", "eh", "hmm", "hm",
    "mm", "mhm", "uh-huh", "yeah", "so", "like", "basically", "actually",
}

MULTIWORD_FILLERS = [
    r"\byou know\b",
    r"\bi mean\b",
    r"\bkind of\b",
    r"\bsort of\b",
    r"\bright\?",
]

TECH_TERM = re.compile(r"(\b[A-Za-z]*[A-Z][a-z]+[A-Z][A-Za-z]*\b|\b\w+_\w+\b|\bv?\d+\.\d+(?:\.\d+)?\b|\b[A-Z]{2,}\b)")


def _strip_fillers(text: str) -> str:
    # Protect technical terms from filler removal / re-casing.
    protected: list[str] = []

    def stash(match: re.Match[str]) -> str:
        protected.append(match.group(0))
        return f"\u0001{len(protected) - 1}\u0001"

    working = TECH_TERM.sub(stash, text)
    for pattern in MULTIWORD_FILLERS:
        working = re.sub(pattern, " ", working, flags=re.IGNORECASE)
    words = working.split()
    kept: list[str] = []
    for word in words:
        bare = re.sub(r"[^\w'\-]", "", word).lower()
        if bare in FILLERS and not re.match(r"^\u0001\d+\u0001$", word):
            # A filler usually drags its comma with it: "should, uh, ship"
            # must not leave a dangling comma behind.
            if kept and kept[-1].endswith(","):
                kept[-1] = kept[-1][:-1]
            continue
        kept.append(word)
    working = " ".join(kept)

    def unstash(match: re.Match[str]) -> str:
        index = int(match.group(1))
        return protected[index] if index < len(protected) else ""

    return re.sub(r"\u0001(\d+)\u0001", unstash, working)


def _collapse_stutters(text: str) -> str:
    # "the the" -> "the"
    text = re.sub(r"\b(\w+)(\s+\1\b)+", r"\1", text, flags=re.IGNORECASE)
    # "I— I think" / "we- we" false starts
    text = re.sub(r"\b(\w+)\s*[—\-]\s*\1\b", r"\1", text, flags=re.IGNORECASE)
    # "th- the project" (partial word restart)
    text = re.sub(r"\b([A-Za-z]{1,4})-\s+(\w+)", r"\2", text)
    return text


def _tidy(text: str) -> str:
    text = re.sub(r"\s+", " ", text)
    text = re.sub(r"\s+([,.;:!?])", r"\1", text)
    text = re.sub(r"([,;:])(?=\S)", r"\1 ", text)
    text = re.sub(r"\.{2,}", ".", text)
    text = re.sub(r",\s*,", ",", text)
    text = text.strip(" ,;:-")
    if text and text[0].islower():
        text = text[0].upper() + text[1:]
    if text and text[-1] not in ".!?":
        text += "."
    return text


def refine_text(text: str, level: str = "dictation", persona: str = "") -> str:
    """Cleans a transcript. ``level`` is light | dictation | verbatim | persona."""
    source = (text or "").strip()
    if not source or level == "verbatim":
        return source

    cleaned = _strip_fillers(source)
    if level in {"dictation", "standard", "full"}:
        cleaned = _collapse_stutters(cleaned)
    cleaned = _tidy(cleaned)
    if persona:
        # Persona rewriting needs an LLM; the deterministic layer only removes
        # fillers so the caller still gets usable text offline.
        cleaned = cleaned
    return cleaned


def remove_self_corrections(text: str) -> str:
    """Drops explicit corrections: "we ship Monday, no wait, Tuesday"."""
    pattern = re.compile(
        r"\b(?:no wait|sorry|i mean|rather|scratch that|make that)\b[^.?!]*[.?!]?",
        re.IGNORECASE,
    )
    return _tidy(pattern.sub("", text or ""))


def strip_tags(text: str) -> str:
    """Removes paralinguistic tags for engines that read them literally."""
    return re.sub(r"\[[a-z ]+\]", "", text or "", flags=re.IGNORECASE).strip()
