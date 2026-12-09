from notevoice_engine.summarize import (
    TEMPLATES,
    extract_actions,
    parse_transcript,
    summarize_extractive,
)

TRANSCRIPT = """[00:00] Ada: Welcome everyone, thanks for joining the privacy review.
[00:12] Grace: The local transcription pipeline is running on this machine.
[00:30] Ada: We decided to keep all recordings on-premises for the pilot.
[00:48] Grace: I'll prepare the audit summary by Friday.
[01:10] Ada: Can you confirm the retention policy before shipping?
[01:25] Grace: The main risk is the GPU capacity in the Berlin office.
[01:40] Ada: Great, that worked well last quarter."""


def test_parse_transcript_uses_speakers():
    utterances = parse_transcript(TRANSCRIPT)
    assert len(utterances) == 7
    assert utterances[0].speaker == "Ada"
    assert "privacy review" in utterances[0].text


def test_actions_are_extracted_with_owner_and_due():
    sentences = [(u.speaker, u.text) for u in parse_transcript(TRANSCRIPT)]
    actions = extract_actions(sentences)
    assert actions, "expected at least one action item"
    combined = " ".join(action["task"] for action in actions)
    assert "audit summary" in combined
    due = [action for action in actions if action["due"]]
    assert due and "friday" in due[0]["due"].lower()


def test_standard_summary_structure():
    result = summarize_extractive(TRANSCRIPT, template="standard", title="Privacy review")
    assert result.content_md.startswith("# Privacy review")
    for heading in ["## Overview", "## Key discussion points", "## Decisions", "## Action items"]:
        assert heading in result.content_md
    assert result.actions
    assert result.provider == "local"
    assert result.model == "extractive-v1"
    assert result.keywords


def test_every_template_renders_its_own_headings():
    expectations = {
        "standup": "## Blockers",
        "client-call": "## Client needs",
        "interview": "## Strengths",
        "retro": "## What went well",
        "one-on-one": "## Follow-ups",
    }
    for template in TEMPLATES:
        result = summarize_extractive(TRANSCRIPT, template=template, title="Sync")
        assert result.content_md.strip()
        assert "## Action items" in result.content_md
        if template in expectations:
            assert expectations[template] in result.content_md, template


def test_empty_transcript_does_not_crash():
    result = summarize_extractive("", template="standard")
    assert result.content_md
    assert result.actions == []


def test_decisions_and_risks_are_surfaced():
    result = summarize_extractive(TRANSCRIPT, template="standard")
    assert "on-premises" in result.content_md
    assert any("risk" in line.lower() for line in result.content_md.splitlines())
