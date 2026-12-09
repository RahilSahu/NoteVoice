"""Chat with a meeting.

Answers questions about one transcript, on-device. The default path is a
deterministic extractive reader: it ranks transcript lines against the
question and answers with the best evidence plus citations. When a local LLM
provider is configured (Ollama or an OpenAI-compatible server) the retrieved
evidence is passed to it for a synthesised answer — still on local hardware.
"""

from __future__ import annotations

import math
import re
from dataclasses import dataclass

from .providers import llm

STOPWORDS = {
    "the", "a", "an", "and", "or", "but", "of", "to", "in", "on", "for", "with",
    "is", "are", "was", "were", "be", "been", "do", "does", "did", "what", "who",
    "when", "where", "why", "how", "which", "that", "this", "it", "we", "i",
    "you", "they", "he", "she", "about", "any", "did", "say", "said", "tell",
    "me", "our", "us", "there", "their", "from", "at", "as", "by",
}


@dataclass
class Citation:
    index: int
    start_ms: int
    text: str

    def as_dict(self) -> dict:
        return {"index": self.index, "start_ms": self.start_ms, "text": self.text}


def tokens(text: str) -> list[str]:
    return [
        word
        for word in re.findall(r"[a-z0-9']+", (text or "").lower())
        if word not in STOPWORDS and len(word) > 2
    ]


def split_transcript(transcript: str) -> list[tuple[int, str]]:
    """Splits a transcript into (index, line) pairs, preserving line order."""
    lines = [line.strip() for line in (transcript or "").splitlines() if line.strip()]
    return list(enumerate(lines))


def rank(question: str, transcript: str, top_k: int = 4) -> list[Citation]:
    query = tokens(question)
    lines = split_transcript(transcript)
    if not lines:
        return []
    if not query:
        return [Citation(index, 0, text) for index, text in lines[:top_k]]

    query_set = set(query)
    hits: list[tuple[float, Citation]] = []
    for index, text in lines:
        line_tokens = tokens(text)
        if not line_tokens:
            continue
        overlap = len(query_set.intersection(line_tokens))
        if not overlap:
            continue
        # Normalise by line length so a short, precise line beats a long one.
        score = overlap / math.sqrt(len(line_tokens)) + 0.1 * overlap
        if any(word in text.lower() for word in query if len(word) > 4):
            score += 0.4
        hits.append((score, Citation(index, 0, text)))

    hits.sort(key=lambda item: (-item[0], item[1].index))
    return [hit[1] for hit in hits[: max(1, min(top_k, 8))]]


def answer(question: str, transcript: str, *, provider: str = "", model: str = "", creds=None) -> dict:
    question = (question or "").strip()
    if not question:
        raise ValueError("question is required")
    if not (transcript or "").strip():
        raise ValueError("transcript is empty")

    citations = rank(question, transcript)
    if not citations:
        return {
            "answer": "That is not covered in this transcript.",
            "citations": [],
            "provider": "local-extractive",
            "model": "none",
            "grounded": False,
        }

    evidence = "\n".join(f"[{cite.index}] {cite.text}" for cite in citations)
    composed = None
    used_provider = "local-extractive"
    used_model = "extractive"

    if (provider or model) and provider != "local":
        prompt = (
            "Answer the question using only the meeting transcript lines below. "
            "Quote line numbers in square brackets. If the lines do not answer it, say so.\n\n"
            f"Question: {question}\n\nTranscript lines:\n{evidence}\n"
        )
        try:
            composed = llm.answer(prompt, provider=provider, model=model, creds=creds)
            used_provider = llm.best_local() if provider in {"", "auto"} else provider
            used_model = model or used_provider
        except Exception:
            composed = None

    text = composed or " ".join(cite.text for cite in citations[:2])
    return {
        "answer": text.strip(),
        "citations": [cite.as_dict() for cite in citations],
        "provider": used_provider,
        "model": used_model,
        "grounded": True,
    }
