"""Meeting summarisation.

Two paths:
  * `summarize_extractive` — deterministic, offline, zero models. Always
    available, which means a fresh air-gapped install can summarise on day one.
  * an LLM provider (Ollama / any OpenAI-compatible endpoint, both local) for
    richer prose. Actions are still extracted deterministically so they stay
    grounded in the transcript.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field

from .chunking import split_sentences

STOPWORDS = {
    "the", "a", "an", "and", "or", "but", "if", "then", "than", "so", "to", "of",
    "in", "on", "at", "for", "with", "from", "by", "as", "is", "are", "was",
    "were", "be", "been", "being", "it", "its", "this", "that", "these", "those",
    "we", "i", "you", "he", "she", "they", "them", "us", "our", "your", "my",
    "me", "his", "her", "their", "there", "here", "what", "which", "who",
    "when", "where", "why", "how", "not", "no", "yes", "do", "does", "did",
    "have", "has", "had", "can", "could", "should", "would", "will", "just",
    "about", "like", "really", "very", "also", "into", "over", "after",
    "before", "more", "most", "some", "any", "all", "one", "two", "get",
    "got", "go", "going", "make", "made", "think", "know", "want", "need",
}

ACTION_CUES = re.compile(
    r"\b(?:i'?ll|i will|we'?ll|we will|let'?s|need to|needs to|has to|have to|"
    r"action item|action:|todo|to-?do|follow[- ]up|can you|could you|would you|"
    r"please|will send|will prepare|will follow|will share|will check|"
    r"will draft|will schedule|will review|assign|assigned|deadline|next step)\b",
    re.IGNORECASE,
)

DUE_PATTERN = re.compile(
    r"\b(by\s+(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday|"
    r"end\s+of\s+(?:day|week|month)|eod|tomorrow|next\s+week)|"
    r"next\s+(?:monday|tuesday|wednesday|thursday|friday|week|month)|"
    r"tomorrow|today|this\s+(?:afternoon|evening|week|friday))\b",
    re.IGNORECASE,
)

DECISION_CUES = re.compile(
    r"\b(?:decided|decision|agreed|approved|sign(?:ed)? off|signed|final|"
    r"conclusion|we'?re going with|we will go with|locked in)\b",
    re.IGNORECASE,
)

RISK_CUES = re.compile(
    r"\b(?:risk|concern|worried|blocker|blocked|issue|problem|depend(?:s|ency)?|"
    r"unclear|unknown|question|not sure)\b",
    re.IGNORECASE,
)

POSITIVE_CUES = re.compile(
    r"\b(?:went well|great|worked|success|shipped|happy|improved|win|proud|"
    r"thanks|thank you|smooth)\b",
    re.IGNORECASE,
)

NEGATIVE_CUES = re.compile(
    r"\b(?:didn'?t work|failed|slow|painful|messy|regress(?:ed|ion)?|"
    r"confus(?:ing|ed)|hard|difficult|annoying|broke)\b",
    re.IGNORECASE,
)

SPEAKER_LINE = re.compile(r"^\[(?P<ts>[0-9:]+)\]\s*(?P<speaker>[^:]{1,60}):\s*(?P<text>.*)$")

TEMPLATES = ["standard", "standup", "client-call", "interview", "retro", "one-on-one"]


@dataclass
class SummaryResult:
    content_md: str
    actions: list[dict] = field(default_factory=list)
    provider: str = "local"
    model: str = "extractive-v1"
    keywords: list[str] = field(default_factory=list)
    warning: str = ""


@dataclass
class Utterance:
    speaker: str
    text: str
    index: int


def parse_transcript(transcript: str) -> list[Utterance]:
    utterances: list[Utterance] = []
    for index, raw in enumerate((transcript or "").splitlines()):
        line = raw.strip()
        if not line:
            continue
        match = SPEAKER_LINE.match(line)
        if match:
            utterances.append(
                Utterance(speaker=match.group("speaker").strip(), text=match.group("text").strip(), index=index)
            )
        else:
            utterances.append(Utterance(speaker="Speaker", text=line, index=index))
    return utterances


def _sentences(utterances: list[Utterance]) -> list[tuple[str, str]]:
    rows: list[tuple[str, str]] = []
    for utterance in utterances:
        for sentence in split_sentences(utterance.text):
            rows.append((utterance.speaker, sentence))
    return rows


def _words(text: str) -> list[str]:
    return [w.lower() for w in re.findall(r"[A-Za-z][A-Za-z'\-]+", text)]


def keywords(sentences: list[tuple[str, str]], limit: int = 10) -> list[str]:
    counts: dict[str, int] = {}
    for _, sentence in sentences:
        for word in _words(sentence):
            if word in STOPWORDS or len(word) < 4:
                continue
            counts[word] = counts.get(word, 0) + 1
    ranked = sorted(counts.items(), key=lambda item: (-item[1], item[0]))
    return [word for word, _count in ranked[:limit] if len(word) >= 4]


def score_sentences(sentences: list[tuple[str, str]]) -> list[tuple[float, str, str]]:
    counts: dict[str, int] = {}
    for _, sentence in sentences:
        for word in _words(sentence):
            if word in STOPWORDS:
                continue
            counts[word] = counts.get(word, 0) + 1
    if not counts:
        return [(0.0, speaker, sentence) for speaker, sentence in sentences]
    top = max(counts.values())
    scored: list[tuple[float, str, str]] = []
    total = len(sentences)
    for position, (speaker, sentence) in enumerate(sentences):
        words = [w for w in _words(sentence) if w not in STOPWORDS]
        if not words:
            continue
        density = sum(counts.get(w, 0) for w in words) / (len(words) * top)
        length_penalty = 0.55 + 0.45 * min(1.0, len(words) / 12.0)
        position_boost = 1.12 if position < max(1, total // 6) else 1.0
        scored.append((density * length_penalty * position_boost, speaker, sentence))
    scored.sort(key=lambda item: item[0], reverse=True)
    return scored


def extract_actions(sentences: list[tuple[str, str]]) -> list[dict]:
    actions: list[dict] = []
    seen: set[str] = set()
    for speaker, sentence in sentences:
        if not ACTION_CUES.search(sentence):
            continue
        task = sentence.strip()
        if not task or task.lower() in seen:
            continue
        seen.add(task.lower())
        due_match = DUE_PATTERN.search(sentence)
        actions.append(
            {
                "owner": speaker if speaker and speaker.lower() not in {"speaker", "unknown"} else "Unassigned",
                "task": task,
                "due": due_match.group(0) if due_match else "",
            }
        )
    return actions[:12]


def _filter(sentences: list[tuple[str, str]], pattern: re.Pattern[str]) -> list[str]:
    return [sentence for _, sentence in sentences if pattern.search(sentence)]


def _bullets(items: list[str], empty: str = "No explicit items were detected.") -> str:
    if not items:
        return f"_{empty}_\n"
    return "\n".join(f"- {item}" for item in items) + "\n"


def _top_sentences(scored: list[tuple[float, str, str]], limit: int) -> list[str]:
    return [sentence for _, _, sentence in scored[:limit]]


def summarize_extractive(
    transcript: str,
    template: str = "standard",
    title: str = "",
    language: str = "en",
    max_points: int = 8,
) -> SummaryResult:
    del language  # extractive scoring is language-agnostic; kept for API parity
    utterances = parse_transcript(transcript)
    sentences = _sentences(utterances)
    scored = score_sentences(sentences)
    actions = extract_actions(sentences)
    words = keywords(sentences)

    points = _top_sentences(scored, max_points)
    decisions = _filter(sentences, DECISION_CUES)[:5]
    risks = _filter(sentences, RISK_CUES)[:5]
    positives = _filter(sentences, POSITIVE_CUES)[:4]
    negatives = _filter(sentences, NEGATIVE_CUES)[:4]

    heading = title.strip() or "Meeting"
    lines: list[str] = [f"# {heading}", ""]
    template = (template or "standard").lower()

    if template == "standup":
        yesterday = [s for s in _top_sentences(scored, max_points) if re.search(r"yesterday|since last", s, re.I)]
        today = [s for s in _top_sentences(scored, max_points) if re.search(r"today|next|will|plan", s, re.I)]
        lines += [
            "## Yesterday",
            _bullets(yesterday or points[:3]),
            "## Today",
            _bullets(today or points[3:6]),
            "## Blockers",
            _bullets(risks),
        ]
    elif template == "client-call":
        needs = [s for s in _top_sentences(scored, max_points) if re.search(r"need|want|require|ask", s, re.I)]
        lines += [
            "## Client needs",
            _bullets(needs or points[:4]),
            "## Commitments",
            _bullets([f"{a['owner']}: {a['task']}" for a in actions[:6]]),
            "## Next steps",
            _bullets(points[4:8]),
        ]
    elif template == "interview":
        strengths = positives or _top_sentences(scored, 3)
        lines += [
            "## Candidate signals",
            _bullets(points[:4]),
            "## Strengths",
            _bullets(strengths, "No strengths were called out explicitly."),
            "## Concerns",
            _bullets(risks or negatives, "No concerns were raised."),
            "## Next steps",
            _bullets([f"{a['owner']}: {a['task']}" for a in actions[:5]]),
        ]
    elif template == "retro":
        lines += [
            "## What went well",
            _bullets(positives, "No positive call-outs were detected."),
            "## What to improve",
            _bullets(negatives or risks, "No improvement areas were detected."),
            "## Actions",
            _bullets([f"{a['owner']}: {a['task']}" for a in actions[:8]]),
        ]
    elif template == "one-on-one":
        lines += [
            "## Highlights",
            _bullets(points[:4]),
            "## Growth",
            _bullets(_filter(sentences, re.compile(r"grow|learn|next role|mentor|skill", re.I)) or risks),
            "## Support needed",
            _bullets(_filter(sentences, re.compile(r"help|support|blocked|need", re.I))),
            "## Follow-ups",
            _bullets([f"{a['owner']}: {a['task']}" for a in actions[:6]]),
        ]
    else:
        lines += [
            "## Overview",
            _bullets(points[:3]),
            "## Key discussion points",
            _bullets(points[3:max_points]),
            "## Decisions",
            _bullets(decisions, "No explicit decisions were recorded."),
            "## Open questions / risks",
            _bullets(risks, "No open questions were raised."),
        ]

    lines += [
        "## Action items",
        _bullets([f"**{a['owner']}** — {a['task']}" + (f" _(due {a['due']})_" if a["due"] else "") for a in actions],
                 "No action items were detected."),
    ]
    if words:
        lines += ["## Keywords", ", ".join(f"`{word}`" for word in words)]
    lines += [
        "",
        "_Generated locally by NoteVoice.ai (deterministic extractive engine, no data left the host)._",
    ]

    return SummaryResult(
        content_md="\n".join(lines),
        actions=actions,
        provider="local",
        model="extractive-v1",
        keywords=words,
    )


_LANGUAGE_NAMES = {
    "en": "English", "hi": "Hindi", "es": "Spanish", "fr": "French", "de": "German", "it": "Italian",
    "pt": "Portuguese", "ja": "Japanese", "zh": "Chinese", "ko": "Korean", "ar": "Arabic", "ru": "Russian",
    "nl": "Dutch", "ta": "Tamil", "te": "Telugu", "bn": "Bengali", "mr": "Marathi", "gu": "Gujarati",
}


def summary_prompt(transcript: str, template: str, title: str, custom: str = "", language: str = "en") -> str:
    """Prompt for an LLM summary. ``custom`` is a user template that replaces the section instructions."""
    if len(transcript) > 60000:
        # Keep the start and the end, where decisions and actions cluster.
        transcript = transcript[:36000] + "\n[…]\n" + transcript[-24000:]
    if custom.strip():
        language_line = ""
        if language and language not in {"en", "auto"}:
            language_line = f" Write the summary in {_LANGUAGE_NAMES.get(language, language)}."
        return (
            "You are a local meeting-notes assistant. Use only the transcript below. "
            f"Follow this template exactly, filling each section from the transcript:\n{custom.strip()}\n"
            f"Use Markdown. Do not invent facts, names, numbers or deadlines.{language_line}\n\n"
            f"Meeting title: {title or 'Meeting'}\n\nTranscript:\n{transcript}\n\nSummary:"
        )
    instruction = {
        "standup": "Write a daily standup summary with Yesterday, Today and Blockers sections.",
        "client-call": "Write a client call summary with Client needs, Commitments and Next steps.",
        "interview": "Write an interview debrief with Candidate signals, Strengths, Concerns and Next steps.",
        "retro": "Write a retrospective with What went well, What to improve and Actions.",
        "one-on-one": "Write a one-on-one summary with Highlights, Growth, Support needed and Follow-ups.",
    }.get(template, "Write an executive meeting summary with Overview, Key points, Decisions and Risks.")

    return (
        "You are a local meeting-notes assistant. Use only the transcript below. "
        f"{instruction} Keep it under 350 words, use Markdown headings and bullet points. "
        "Do not invent facts, names, numbers or deadlines."
        + (f" Write the summary in {_LANGUAGE_NAMES.get(language, language)}." if language and language not in {"en", "auto"} else "")
        + f"\n\nMeeting title: {title or 'Meeting'}\n\nTranscript:\n{transcript}\n\nSummary:"
    )


def merge_llm_summary(
    llm_markdown: str,
    extractive: SummaryResult,
    provider: str,
    model: str,
) -> SummaryResult:
    """Keeps grounded action items, replaces prose with the model's version."""
    markdown = llm_markdown.strip()
    if extractive.actions:
        action_lines = "\n".join(
            f"- **{a['owner']}** — {a['task']}" + (f" _(due {a['due']})_" if a["due"] else "")
            for a in extractive.actions
        )
        markdown += f"\n\n## Action items\n{action_lines}\n"
    return SummaryResult(
        content_md=markdown,
        actions=extractive.actions,
        provider=provider,
        model=model,
        keywords=extractive.keywords,
    )
