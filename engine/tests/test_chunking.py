from notevoice_engine.chunking import chunk_count, split_sentences, split_text


def test_short_text_is_one_chunk():
    assert split_text("Hello there.", 100) == ["Hello there."]


def test_empty_text():
    assert split_text("", 100) == []
    assert split_text("   ", 100) == []


def test_long_text_respects_limit():
    text = " ".join(f"This is sentence number {i} in a long script." for i in range(60))
    chunks = split_text(text, 200)
    assert len(chunks) > 1
    assert all(len(chunk) <= 200 for chunk in chunks)
    assert " ".join(chunks) == " ".join(text.split())


def test_sentences_respect_abbreviations_and_decimals():
    text = "Dr. Smith met at 3.5 percent growth. Then we left."
    sentences = split_sentences(text)
    assert len(sentences) == 2
    assert sentences[0] == "Dr. Smith met at 3.5 percent growth."


def test_paralinguistic_tags_are_not_split():
    text = "I cannot believe it [laugh] that was wild [sigh] honestly."
    chunks = split_text(text, 40)
    joined = " ".join(chunks)
    assert "[laugh]" in joined and "[sigh]" in joined
    assert all(len(chunk) <= 40 for chunk in chunks)


def test_cjk_sentences_split():
    sentences = split_sentences("今天天气很好。我们去散步！好吗？")
    assert len(sentences) == 3
    assert sentences[0].endswith("。")


def test_hard_wrap_breaks_overlong_sentence():
    text = "word " * 200
    chunks = split_text(text.strip(), 50)
    assert all(len(chunk) <= 50 for chunk in chunks)
    assert chunk_count(text, 50) == len(chunks)


def test_quoted_endings_are_absorbed():
    assert split_sentences('"We ship today." Then we rest.') == ['"We ship today."', "Then we rest."]
