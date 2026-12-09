"""Sentence-aware chunking for unlimited-length synthesis.

Splits on sentence boundaries while respecting abbreviations, decimals,
paralinguistic tags such as ``[laugh]`` and CJK punctuation, then hard-wraps
anything still longer than the limit on word boundaries.
"""

from __future__ import annotations

import re

ABBREVIATIONS = {
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e",
    "inc", "ltd", "co", "fig", "approx", "dept", "est", "no", "vol", "al", "ave",
    "blvd", "rd", "mt", "ft", "u.s", "u.k", "a.m", "p.m",
}

_CJK_END = "。！？；…"
_CLOSERS = "\"'”’)]}»"


def split_sentences(text: str) -> list[str]:
    """Splits text into sentences without breaking abbreviations or tags."""
    text = (text or "").strip()
    if not text:
        return []

    sentences: list[str] = []
    buffer: list[str] = []
    index = 0
    length = len(text)
    inside_tag = False

    while index < length:
        char = text[index]
        buffer.append(char)
        if char == "[":
            inside_tag = True
        elif char == "]":
            inside_tag = False

        if not inside_tag and (char in ".!?…" or char in _CJK_END):
            current = "".join(buffer)
            token = current.split()[-1] if current.split() else ""
            is_abbreviation = char == "." and token.lower().rstrip(".") in ABBREVIATIONS
            is_decimal = (
                char == "."
                and index > 0
                and index + 1 < length
                and text[index - 1].isdigit()
                and text[index + 1].isdigit()
            )
            if is_abbreviation or is_decimal:
                index += 1
                continue

            cursor = index + 1
            while cursor < length and text[cursor] in _CLOSERS:
                buffer.append(text[cursor])
                cursor += 1
            # CJK punctuation terminates a sentence without a following space.
            boundary = (
                cursor >= length
                or text[cursor].isspace()
                or char in _CJK_END
                or text[cursor] in _CJK_END
            )
            if boundary:
                sentence = "".join(buffer).strip()
                if sentence:
                    sentences.append(sentence)
                buffer = []
                index = cursor
                continue
            index = cursor
            continue

        index += 1

    remainder = "".join(buffer).strip()
    if remainder:
        sentences.append(remainder)
    return sentences


def _hard_wrap(text: str, limit: int) -> list[str]:
    words = text.split()
    if not words:
        return []
    pieces: list[str] = []
    current = ""
    for word in words:
        while len(word) > limit:
            if current:
                pieces.append(current)
                current = ""
            pieces.append(word[:limit])
            word = word[limit:]
        candidate = f"{current} {word}".strip()
        if len(candidate) <= limit:
            current = candidate
        else:
            if current:
                pieces.append(current)
            current = word
    if current:
        pieces.append(current)
    return pieces


def split_text(text: str, max_chars: int = 800) -> list[str]:
    """Splits text into synthesis chunks no longer than ``max_chars``."""
    if max_chars < 1:
        raise ValueError("max_chars must be positive")
    cleaned = re.sub(r"[ \t]+", " ", (text or "").strip())
    if not cleaned:
        return []
    if len(cleaned) <= max_chars:
        return [cleaned]

    chunks: list[str] = []
    current = ""
    for sentence in split_sentences(cleaned):
        if len(sentence) <= max_chars:
            candidate = f"{current} {sentence}".strip()
            if len(candidate) <= max_chars:
                current = candidate
            else:
                if current:
                    chunks.append(current)
                current = sentence
        else:
            if current:
                chunks.append(current)
                current = ""
            chunks.extend(_hard_wrap(sentence, max_chars))
    if current:
        chunks.append(current)
    return chunks


def chunk_count(text: str, max_chars: int = 800) -> int:
    return len(split_text(text, max_chars))
