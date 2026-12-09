from notevoice_engine.refine import refine_text, remove_self_corrections, strip_tags


def test_removes_fillers_and_tidies():
    assert refine_text("um so we should, uh, ship it") == "We should ship it."


def test_collapses_repeated_words():
    assert refine_text("the the project is is ready") == "The project is ready."


def test_collapses_false_starts():
    assert refine_text("I— I think we are good") == "I think we are good."


def test_preserves_technical_terms():
    text = "deploy client_side to v2.1 using the HTTP API"
    cleaned = refine_text(text)
    assert "client_side" in cleaned
    assert "v2.1" in cleaned
    assert "HTTP API" in cleaned


def test_verbatim_level_is_untouched():
    source = "um, this is, uh, raw"
    assert refine_text(source, level="verbatim") == source


def test_empty_input():
    assert refine_text("") == ""
    assert refine_text("   ") == ""


def test_capitalises_and_terminates():
    assert refine_text("hello there") == "Hello there."


def test_remove_self_corrections():
    assert remove_self_corrections("We ship Monday, no wait, Tuesday.") == "We ship Monday."


def test_strip_tags():
    assert strip_tags("That is great [laugh] really [sigh]") == "That is great  really"
