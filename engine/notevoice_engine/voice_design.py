"""Voice design helpers: starting points and a readable "Details" summary.

``describe`` reads gender, age, pitch, pace, accent and tone from the exact
text the user will save as the voice description, so the summary shown in
the form and the description the engine receives can never disagree.
Deterministic, offline, no model.
"""

from __future__ import annotations

import re

STARTING_POINTS = [
    ("narrator", "Narrator", "A calm middle-aged man with a deep, warm voice and a measured, unhurried pace, neutral American accent."),
    ("newsreader", "Newsreader", "A confident woman in her forties with a clear, mid-pitched voice, crisp diction and a steady, brisk pace, neutral British accent."),
    ("bedtime", "Bedtime story", "A gentle young woman with a soft, slightly high voice and a slow, soothing pace, warm and tender."),
    ("whisper", "Whisper", "A young man whispering softly and intimately, low volume, slow pace, close to the microphone."),
    ("sage", "Old sage", "An elderly man with a low, gravelly voice and a slow, thoughtful pace, slight Scottish lilt, wise and kind."),
    ("hype", "Hype", "An energetic young man with a bright, high voice and a fast, punchy pace, excited and upbeat."),
    ("kid", "Kid", "A cheerful child with a high, bright voice and a quick, bouncy pace, playful and curious."),
    ("villain", "Villain", "A middle-aged man with a smooth, mid-pitched voice and a slow, deliberate pace, cold and menacing, refined British accent."),
    ("helpdesk", "Helpdesk", "A friendly young woman with a clear mid-pitched voice and a moderate pace, patient and reassuring, neutral Indian English accent."),
    ("meditation", "Meditation", "A serene woman with a low, airy voice and a very slow pace, calm and grounding."),
    ("radio", "Late-night radio", "A man in his late twenties with a smooth, mid-pitched voice and a relaxed, slow pace, warm and intimate, Australian accent."),
    ("professor", "Professor", "An older woman with a mid-pitched, articulate voice and a measured pace, precise and authoritative, slight German accent."),
    ("streamer", "Streamer", "A young woman with a bright, high voice and a fast, chatty pace, casual and enthusiastic, American accent."),
]

_PATTERNS = {
    "gender": [
        ("female", r"\b(woman|female|girl|lady|she|her|mother|grandmother)\b"),
        ("male", r"\b(man|male|boy|guy|gentleman|he|his|father|grandfather)\b"),
        ("child", r"\b(child|kid|toddler)\b"),
    ],
    "age": [
        ("child", r"\b(child|kid|toddler|little)\b"),
        ("young adult", r"\b(young|teen|twenties|20s)\b"),
        ("adult", r"\b(thirties|30s|forties|40s|middle-aged|adult)\b"),
        ("older", r"\b(old|older|elderly|senior|aged|fifties|sixties|50s|60s|grand(?:mother|father))\b"),
    ],
    "pitch": [
        ("low", r"\b(deep|low|bass|baritone|gravelly)\b"),
        ("high", r"\b(high|bright|squeaky|soprano|shrill)\b"),
        ("medium", r"\b(mid-pitched|medium|middle pitch)\b"),
    ],
    "pace": [
        ("slow", r"\b(slow|unhurried|measured|deliberate|leisurely)\b"),
        ("fast", r"\b(fast|quick|brisk|rapid|punchy|chatty)\b"),
        ("moderate", r"\b(moderate|steady|even)\b"),
    ],
    "tone": [
        ("warm", r"\b(warm|kind|gentle|tender|friendly)\b"),
        ("calm", r"\b(calm|serene|soothing|relaxed|grounding)\b"),
        ("energetic", r"\b(energetic|excited|upbeat|enthusiastic|hype)\b"),
        ("authoritative", r"\b(authoritative|confident|precise|commanding)\b"),
        ("menacing", r"\b(menacing|cold|sinister|dark)\b"),
        ("whispered", r"\b(whisper\w*)\b"),
    ],
}
_ACCENT = re.compile(
    r"\b(american|british|scottish|irish|australian|indian|canadian|southern|french|german|spanish|"
    r"italian|russian|japanese|chinese|korean|nigerian|kenyan|south african|neutral)\b(?:\s+english)?\s*(?:accent|lilt|twang)?",
    re.I,
)


def starting_points() -> list[dict]:
    return [{"id": key, "label": label, "description": text} for key, label, text in STARTING_POINTS]


def describe(text: str) -> dict:
    lowered = (text or "").lower()
    details: dict[str, str] = {}
    for field, options in _PATTERNS.items():
        for value, pattern in options:
            if re.search(pattern, lowered):
                details[field] = value
                break
    accents = [match.group(1).lower() for match in _ACCENT.finditer(text or "") if match.group(1).lower() != "neutral"]
    explicit = re.search(r"\b(\w+(?:\s\w+)?)\s+(?:english\s+)?(?:accent|lilt|twang)\b", lowered)
    if accents:
        details["accent"] = accents[0]
    elif explicit:
        details["accent"] = explicit.group(1)
    missing = [field for field in ("gender", "age", "pitch", "pace", "accent", "tone") if field not in details]
    return {"details": details, "missing": missing, "length": len(text or ""), "ok": len((text or "").strip()) >= 12}
