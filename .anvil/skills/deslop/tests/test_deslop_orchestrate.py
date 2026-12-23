"""Tests for `anvil:deslop`'s orchestrate module (issue #898).

Covers scratchpad-thread management, the deterministic lint pass (default
+ consumer-declared rhetoric rules), voice-grounding resolution, the
typed-review round trip through `anvil.lib.critics`, the
convergence-driven iterate loop, and the cleaned-text/rationale/diff
emission (never touching the ingested source).
"""

from __future__ import annotations

import json
import shutil
import subprocess
import textwrap
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier

import pytest

from _deslop_fixtures import CLEAN_MARKDOWN, PASTED_SLOPPY_TEXT, SLOPPY_MARKDOWN
from _deslop_skill_lib import ingest, orchestrate

from anvil.lib.review_schema import CriticalFlag, Verdict


# ---------------------------------------------------------------------------
# Scratchpad thread management
# ---------------------------------------------------------------------------


def test_slugify_derives_filesystem_safe_slug() -> None:
    assert orchestrate.slugify("Our Landing Page Copy.md") == "our-landing-page-copy"
    assert orchestrate.slugify("") == "prose"
    assert orchestrate.slugify("pasted-text-1") == "pasted-text-1"


def test_init_thread_write_read_version_roundtrip(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    assert thread_dir == tmp_path / "landing-copy"
    assert thread_dir.is_dir()

    vdir = orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)
    assert vdir == thread_dir / "landing-copy.1"
    assert (vdir / "landing-copy.md").read_text(encoding="utf-8") == SLOPPY_MARKDOWN
    assert orchestrate.read_version(thread_dir, 1) == SLOPPY_MARKDOWN
    assert orchestrate.version_dir_name(thread_dir, 1) == "landing-copy.1"


_ABOUT_CLEAN = "# About\n\nOur team builds tools.\n"
_PRICING_CLEAN = "# Pricing\n\nPlans start at ten dollars.\n"


def _ingest_and_emit(
    scratch_root: Path, src: Path, cleaned: str
) -> orchestrate.EmitResult:
    item = ingest.ingest_path(src)
    thread_dir = orchestrate.init_thread(scratch_root, orchestrate.slugify(item.label))
    return orchestrate.emit(thread_dir, item, cleaned, [f"rewrote {src.parent.name}"])


def test_same_basename_inputs_get_separate_threads(tmp_path: Path) -> None:
    about_src = tmp_path / "about" / "index.md"
    pricing_src = tmp_path / "pricing" / "index.md"
    about_src.parent.mkdir()
    pricing_src.parent.mkdir()
    about_src.write_text("# About\n\nOur team unlocks value.\n", encoding="utf-8")
    pricing_src.write_text("# Pricing\n\nOur plans unlock value.\n", encoding="utf-8")
    scratch_root = tmp_path / "scratch"

    about = _ingest_and_emit(scratch_root, about_src, _ABOUT_CLEAN)
    pricing = _ingest_and_emit(scratch_root, pricing_src, _PRICING_CLEAN)

    assert about.thread_dir == scratch_root / "index"
    assert pricing.thread_dir == scratch_root / "index-2"
    assert sorted(p.name for p in scratch_root.iterdir()) == ["index", "index-2"]

    assert about.diff_path != pricing.diff_path
    about_diff = about.diff_path.read_text(encoding="utf-8")
    pricing_diff = pricing.diff_path.read_text(encoding="utf-8")
    assert "-Our team unlocks value." in about_diff
    assert "+Our team builds tools." in about_diff
    assert "unlocks value" not in pricing_diff
    assert "-Our plans unlock value." in pricing_diff
    assert "+Plans start at ten dollars." in pricing_diff

    assert about.cleaned_text_path.read_text(encoding="utf-8") == _ABOUT_CLEAN
    assert "about" in about.rationale_path.read_text(encoding="utf-8")
    assert "pricing" in pricing.rationale_path.read_text(encoding="utf-8")


def test_concurrent_inputs_keep_their_own_diffs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    scratch_root = tmp_path / "scratch"
    scratch_root.mkdir()
    sources = [tmp_path / section / "index.md" for section in ("about", "pricing")]
    for src in sources:
        src.parent.mkdir()
        src.write_text(f"{src.parent.name} draft\n", encoding="utf-8")

    # Hold both callers just before they try to create the same directory.
    barrier = Barrier(2, timeout=10)
    mkdir = Path.mkdir

    def synchronized_mkdir(path, *args, **kwargs):
        if path == scratch_root / "index":
            barrier.wait()
        return mkdir(path, *args, **kwargs)

    monkeypatch.setattr(Path, "mkdir", synchronized_mkdir)
    with ThreadPoolExecutor(max_workers=2) as pool:
        futures = [
            pool.submit(_ingest_and_emit, scratch_root, src, f"{src.parent.name} edited\n")
            for src in sources
        ]
        results = [future.result() for future in futures]

    assert {result.thread_dir.name for result in results} == {"index", "index-2"}
    for src, result in zip(sources, results):
        assert result.diff_path == result.thread_dir / "emit" / "changes.diff"
        diff = result.diff_path.read_text(encoding="utf-8")
        assert diff == result.diff
        assert f"-{src.parent.name} draft\n+{src.parent.name} edited\n" in diff


def test_long_same_basename_inputs_both_complete_the_loop(tmp_path: Path) -> None:
    # The longest stem whose bare thread still fits "<slug>.1.critic".
    stem = "a" * 246
    scratch_root = tmp_path / "scratch"
    results = []
    for section in ("about", "pricing"):
        src = tmp_path / section / f"{stem}.md"
        src.parent.mkdir()
        src.write_text(f"{section} draft\n", encoding="utf-8")
        item = ingest.ingest_path(src)
        thread_dir = orchestrate.init_thread(
            scratch_root, orchestrate.slugify(item.label)
        )
        orchestrate.write_version(thread_dir, 1, item.prose)
        review = orchestrate.new_review(
            version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
            rhetorical_economy=9,
            voice_adherence=None,
        )
        orchestrate.write_critic_review(thread_dir, 1, review)
        assert orchestrate.aggregate_reviews(thread_dir, 1).total == 9
        results.append(
            orchestrate.emit(thread_dir, item, f"{section} edited\n", [])
        )

    about, pricing = results
    assert about.thread_dir.name == stem
    assert pricing.thread_dir.name.endswith("-2")
    for section, result in zip(("about", "pricing"), results):
        diff = result.diff_path.read_text(encoding="utf-8")
        assert f"-{section} draft\n+{section} edited\n" in diff


def test_same_stem_different_suffix_inputs_get_separate_threads(tmp_path: Path) -> None:
    md_src = tmp_path / "about.md"
    html_src = tmp_path / "about.html"
    md_src.write_text("# About\n\nOur team unlocks value.\n", encoding="utf-8")
    html_src.write_text(
        "<html><body><p>Our team unlocks value.</p></body></html>\n", encoding="utf-8"
    )
    scratch_root = tmp_path / "scratch"

    md = _ingest_and_emit(scratch_root, md_src, _ABOUT_CLEAN)
    html = _ingest_and_emit(scratch_root, html_src, "Our team builds tools.\n")

    assert md.thread_dir == scratch_root / "about"
    assert html.thread_dir == scratch_root / "about-2"
    assert md.diff_path != html.diff_path
    assert "+Our team builds tools." in md.diff_path.read_text(encoding="utf-8")
    html_diff = html.diff_path.read_text(encoding="utf-8")
    assert "apply manually to the HTML source" in html_diff
    assert "+Our team builds tools." in html_diff


def test_init_thread_takes_next_free_suffix_and_versions_follow(tmp_path: Path) -> None:
    scratch_root = tmp_path / "scratch"
    first = orchestrate.init_thread(scratch_root, "index")
    second = orchestrate.init_thread(scratch_root, "index")
    third = orchestrate.init_thread(scratch_root, "index")
    assert [first, second, third] == [
        scratch_root / "index",
        scratch_root / "index-2",
        scratch_root / "index-3",
    ]

    orchestrate.write_version(second, 1, SLOPPY_MARKDOWN)
    assert orchestrate.read_version(second, 1) == SLOPPY_MARKDOWN
    assert (second / "index-2.1" / "index-2.md").is_file()
    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(second, 1),
        rhetorical_economy=6,
        voice_adherence=None,
    )
    critic_dir = orchestrate.write_critic_review(second, 1, review)
    assert critic_dir == second / "index-2.1.critic"
    assert orchestrate.aggregate_reviews(second, 1).total == 6

    # A different slug is unaffected by the suffix sequence.
    assert orchestrate.init_thread(scratch_root, "pricing") == scratch_root / "pricing"


# ---------------------------------------------------------------------------
# Deterministic lint pass
# ---------------------------------------------------------------------------


def test_lint_body_flags_default_ai_tells_with_no_project() -> None:
    result = orchestrate.lint_body(SLOPPY_MARKDOWN, project_dir=None)
    rule_ids = {f.rule_id for f in result.findings}
    assert "no-important-to-note" in rule_ids


def test_lint_body_clean_text_has_no_findings() -> None:
    result = orchestrate.lint_body(CLEAN_MARKDOWN, project_dir=None)
    assert result.findings == []


def _write_project_with_voice_and_rules(
    project_dir: Path,
    *,
    disable_important_to_note: bool,
) -> None:
    project_dir.mkdir(parents=True, exist_ok=True)
    (project_dir / "VALUES.md").write_text("# Values\n\nDirectness.\n", encoding="utf-8")
    (project_dir / "STYLE_GUIDE.md").write_text(
        "# Style\n\nShort sentences.\n", encoding="utf-8"
    )
    (project_dir / "VOCABULARY.md").write_text("# Vocabulary\n\nship, ship it\n", encoding="utf-8")

    rules_payload = {"name": "consumer-tune", "rules": [], "disable": []}
    if disable_important_to_note:
        rules_payload["disable"] = ["no-important-to-note"]
    (project_dir / "rhetoric-rules.json").write_text(
        json.dumps(rules_payload), encoding="utf-8"
    )

    (project_dir / "BRIEF.md").write_text(
        textwrap.dedent(
            """\
            ---
            project: landing-copy
            documents:
              - slug: landing-copy
                artifact_type: essay
            voice:
              values: VALUES.md
              style_guide: STYLE_GUIDE.md
              vocabulary: VOCABULARY.md
              rhetoric_rules: rhetoric-rules.json
            ---

            # Landing copy cleanup project
            """
        ),
        encoding="utf-8",
    )


def test_lint_body_honors_consumer_declared_rhetoric_rules(tmp_path: Path) -> None:
    project_dir = tmp_path / "project"
    _write_project_with_voice_and_rules(project_dir, disable_important_to_note=True)

    result = orchestrate.lint_body(SLOPPY_MARKDOWN, project_dir=project_dir)
    rule_ids = {f.rule_id for f in result.findings}
    # The consumer's rule file disabled this default rule.
    assert "no-important-to-note" not in rule_ids


def test_lint_body_default_rules_still_apply_without_disable(tmp_path: Path) -> None:
    project_dir = tmp_path / "project"
    _write_project_with_voice_and_rules(project_dir, disable_important_to_note=False)

    result = orchestrate.lint_body(SLOPPY_MARKDOWN, project_dir=project_dir)
    rule_ids = {f.rule_id for f in result.findings}
    assert "no-important-to-note" in rule_ids


def test_lint_body_missing_project_falls_back_to_defaults_no_crash(tmp_path: Path) -> None:
    # No BRIEF.md at all under this directory: resolve_rhetoric_rules
    # returns None, never raises.
    result = orchestrate.lint_body(SLOPPY_MARKDOWN, project_dir=tmp_path)
    rule_ids = {f.rule_id for f in result.findings}
    assert "no-important-to-note" in rule_ids


# ---------------------------------------------------------------------------
# Voice-grounding resolution
# ---------------------------------------------------------------------------


def test_voice_context_inactive_with_no_project() -> None:
    assert orchestrate.voice_context(None) == []


def test_voice_context_inactive_with_project_but_no_brief(tmp_path: Path) -> None:
    assert orchestrate.voice_context(tmp_path) == []


def test_voice_context_resolves_declared_docs(tmp_path: Path) -> None:
    project_dir = tmp_path / "project"
    _write_project_with_voice_and_rules(project_dir, disable_important_to_note=False)

    resolved = orchestrate.voice_context(project_dir)
    kinds = {entry.kind for entry in resolved}
    assert {"values", "style_guide", "vocabulary"} <= kinds
    for entry in resolved:
        assert entry.missing is False


# ---------------------------------------------------------------------------
# Critic-review IO + aggregation (canonical _review.json)
# ---------------------------------------------------------------------------


def test_new_review_write_and_aggregate_roundtrip(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)

    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        rhetorical_economy=6,
        rhetorical_economy_justification="Opens with filler and a trope.",
        rhetorical_economy_fix="Cut 'it's important to note' and the movement trope.",
        voice_adherence=None,
        voice_adherence_justification="n/a — no voice docs declared.",
    )
    critic_dir = orchestrate.write_critic_review(thread_dir, 1, review)

    assert critic_dir == thread_dir / "landing-copy.1.critic"
    payload = json.loads((critic_dir / "_review.json").read_text(encoding="utf-8"))
    assert payload["critic_id"] == orchestrate.DEFAULT_CRITIC_TAG
    dims = {s["dimension"] for s in payload["scores"]}
    assert dims == {orchestrate.RHETORICAL_ECONOMY_DIM, orchestrate.VOICE_ADHERENCE_DIM}

    agg = orchestrate.aggregate_reviews(thread_dir, 1)
    assert agg.total == 6  # only rhetorical_economy is scored; voice_adherence is None
    # voice_adherence is unowned, so the default threshold scales down to
    # the rhetorical_economy-only bar rather than an unreachable 16/10.
    assert agg.threshold == orchestrate.RHETORICAL_ECONOMY_ONLY_THRESHOLD


def test_aggregate_with_two_critic_siblings_means_scores(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)

    review_a = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        critic_id="rhetoric",
        rhetorical_economy=6,
        voice_adherence=None,
    )
    review_b = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        critic_id="voice",
        rhetorical_economy=8,
        voice_adherence=7,
    )
    orchestrate.write_critic_review(thread_dir, 1, review_a, tag="rhetoric")
    orchestrate.write_critic_review(thread_dir, 1, review_b, tag="voice")

    agg = orchestrate.aggregate_reviews(thread_dir, 1)
    # rhetorical_economy: mean(6, 8) = 7; voice_adherence: mean of non-null = 7.
    dims = {s.dimension: s.score for s in agg.scores}
    assert dims[orchestrate.RHETORICAL_ECONOMY_DIM] == 7
    assert dims[orchestrate.VOICE_ADHERENCE_DIM] == 7
    assert agg.total == 14


# ---------------------------------------------------------------------------
# Convergence-driven iterate loop
# ---------------------------------------------------------------------------


def test_decide_next_advances_when_threshold_met(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, CLEAN_MARKDOWN)
    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        rhetorical_economy=9,
        voice_adherence=None,
    )
    orchestrate.write_critic_review(thread_dir, 1, review)
    agg = orchestrate.aggregate_reviews(thread_dir, 1)

    history = [agg.total]
    verdict, reason = orchestrate.decide_next(agg, history, iteration=1)
    assert verdict == Verdict.ADVANCE
    assert reason == "THRESHOLD_MET"


def test_decide_next_revises_below_threshold_under_cap(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)
    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        rhetorical_economy=4,
        voice_adherence=None,
    )
    orchestrate.write_critic_review(thread_dir, 1, review)
    agg = orchestrate.aggregate_reviews(thread_dir, 1)

    history = [agg.total]
    verdict, reason = orchestrate.decide_next(
        agg, history, iteration=1, max_iterations=4
    )
    assert verdict == Verdict.REVISE
    assert reason == ""


def test_decide_next_hits_max_iterations(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)
    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        rhetorical_economy=4,
        voice_adherence=None,
    )
    orchestrate.write_critic_review(thread_dir, 1, review)
    agg = orchestrate.aggregate_reviews(thread_dir, 1)

    history = [4, 5, 4, agg.total]
    verdict, reason = orchestrate.decide_next(
        agg, history, iteration=4, max_iterations=4
    )
    assert verdict == Verdict.REVISE
    assert reason == "MAX_ITERATIONS"


def test_decide_next_blocks_on_critical_flag(tmp_path: Path) -> None:
    thread_dir = orchestrate.init_thread(tmp_path, "landing-copy")
    orchestrate.write_version(thread_dir, 1, SLOPPY_MARKDOWN)
    review = orchestrate.new_review(
        version_dir_name=orchestrate.version_dir_name(thread_dir, 1),
        rhetorical_economy=9,
        voice_adherence=None,
        critical_flags=[
            CriticalFlag(type="fabricated_claim", justification="Invented a stat.")
        ],
    )
    orchestrate.write_critic_review(thread_dir, 1, review)
    agg = orchestrate.aggregate_reviews(thread_dir, 1)

    verdict, reason = orchestrate.decide_next(agg, [agg.total], iteration=1)
    assert verdict == Verdict.BLOCK
    assert reason == "CRITICAL_FLAG"


def test_decide_next_stalls_on_plateau() -> None:
    # STALLED doesn't need a real thread — it's a pure history check, but
    # exercised through decide_next's AggregatedReview-shaped call surface
    # via a minimal stand-in review/aggregate roundtrip.
    from anvil.lib.review_schema import AggregatedReview

    agg = AggregatedReview(
        version_dir="landing-copy.3",
        critic_ids=["critic"],
        scores=[],
        total=10,
        threshold=orchestrate.DEFAULT_THRESHOLD,
        verdict=Verdict.REVISE,
    )
    history = [9, 10, 10]
    verdict, reason = orchestrate.decide_next(
        agg, history, iteration=3, max_iterations=8
    )
    assert verdict == Verdict.STALLED
    assert reason == "STALLED"


# ---------------------------------------------------------------------------
# Emission: cleaned text + rationale + diff, never touching the source
# ---------------------------------------------------------------------------


def test_emit_writes_diff_for_markdown_file_input(tmp_path: Path) -> None:
    src = tmp_path / "copy.md"
    src.write_text(SLOPPY_MARKDOWN, encoding="utf-8")
    item = ingest.ingest_path(src)

    thread_dir = orchestrate.init_thread(tmp_path / "scratch", "copy")
    result = orchestrate.emit(
        thread_dir,
        item,
        CLEAN_MARKDOWN,
        ["Removed 'it's important to note' filler.", "Cut the movement trope."],
    )

    assert result.cleaned_text_path.read_text(encoding="utf-8") == CLEAN_MARKDOWN
    assert "Removed 'it's important to note'" in result.rationale_path.read_text(
        encoding="utf-8"
    )
    assert result.diff_path is not None
    diff_text = result.diff_path.read_text(encoding="utf-8")
    assert "-It's important to note" in diff_text or "-It's important" in diff_text
    assert "+Our product helps teams ship faster." in diff_text

    # The source file itself is untouched.
    assert src.read_text(encoding="utf-8") == SLOPPY_MARKDOWN


def test_emit_unedited_mixed_endings_has_empty_diff(tmp_path: Path) -> None:
    src = tmp_path / "copy.md"
    src.write_bytes(b"a\nb\r\n")
    item = ingest.ingest_path(src)

    result = orchestrate.emit(tmp_path / "scratch", item, item.prose, [])

    assert result.diff_path is not None
    assert result.diff_path.read_bytes() == b""


def test_unified_diff_text_marks_missing_final_newline(tmp_path: Path) -> None:
    src = tmp_path / "copy.md"
    src.write_text("a\nb", encoding="utf-8")
    item = ingest.ingest_path(src)

    diff = orchestrate.unified_diff_text("a\nb", "a\nc", item=item)

    assert diff == (
        "--- a/copy.md\n"
        "+++ b/copy.md\n"
        "@@ -1,2 +1,2 @@\n"
        " a\n"
        "-b\n"
        "\\ No newline at end of file\n"
        "+c\n"
        "\\ No newline at end of file\n"
    )


_ORIGINAL_THREE_LINES = "First line stays.\nWe leverage synergy.\nSecond line stays.\n"
_CLEANED_THREE_LINES = "First line stays.\nWe sell widgets.\nSecond line stays.\n"

_PATCH_APPLY_CASES = [
    pytest.param(
        _ORIGINAL_THREE_LINES, _CLEANED_THREE_LINES, _CLEANED_THREE_LINES, id="control"
    ),
    pytest.param(
        _ORIGINAL_THREE_LINES.rstrip("\n"),
        _CLEANED_THREE_LINES,
        _CLEANED_THREE_LINES,
        id="source-without-final-newline",
    ),
    pytest.param(
        _ORIGINAL_THREE_LINES,
        _CLEANED_THREE_LINES.rstrip("\n"),
        _CLEANED_THREE_LINES.rstrip("\n"),
        id="revised-without-final-newline",
    ),
    pytest.param(
        _ORIGINAL_THREE_LINES.replace("\n", "\r\n"),
        _CLEANED_THREE_LINES,
        _CLEANED_THREE_LINES.replace("\n", "\r\n"),
        id="crlf-source",
    ),
    pytest.param(
        "First\nOld\r\nLast\n",
        "First\nNew\nLast\n",
        "First\nNew\r\nLast\n",
        id="mixed-endings-replace",
    ),
    pytest.param(
        "- A.\n- A!\r\n- A!\n",
        "- A!\n- A!\n- A!\n",
        "- A!\n- A!\r\n- A!\n",
        id="mixed-endings-repeated-suffix",
    ),
    pytest.param(
        "First\r\nRemoved\nKeep\nLast\r\n",
        "First\nKeep\nInserted\nLast\n",
        "First\r\nKeep\nInserted\r\nLast\r\n",
        id="mixed-endings-delete-and-insert",
    ),
    pytest.param(
        "Title\u2028Body\r\nold\r\n",
        "Title\u2028Body\nnew\n",
        "Title\u2028Body\r\nnew\r\n",
        id="unicode-separator-in-context",
    ),
    pytest.param(
        "Old\ftext\n", "New\ftext\n", "New\ftext\n", id="form-feed-in-changed-line"
    ),
    pytest.param(
        _ORIGINAL_THREE_LINES.rstrip("\n"),
        "Revised first line.\nWe leverage synergy.\nSecond line stays.",
        "Revised first line.\nWe leverage synergy.\nSecond line stays.",
        id="unchanged-last-line-without-final-newline",
    ),
]


@pytest.mark.skipif(
    shutil.which("patch") is None, reason="patch not on PATH; skipping apply-the-diff test"
)
@pytest.mark.parametrize("source,cleaned,expected", _PATCH_APPLY_CASES)
def test_emit_diff_applies_with_patch(
    tmp_path: Path, source: str, cleaned: str, expected: str
) -> None:
    src = tmp_path / "copy.md"
    src.write_bytes(source.encode("utf-8"))
    item = ingest.ingest_path(src)

    thread_dir = orchestrate.init_thread(tmp_path / "scratch", "copy")
    result = orchestrate.emit(thread_dir, item, cleaned, ["Replaced the buzzword sentence."])
    assert result.diff_path is not None

    work = tmp_path / "work"
    work.mkdir()
    target = work / "copy.md"
    target.write_bytes(source.encode("utf-8"))
    proc = subprocess.run(
        ["patch", "-p1", "-d", str(work), "-i", str(result.diff_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stdout + proc.stderr
    assert target.read_bytes() == expected.encode("utf-8")
    assert result.cleaned_text_path.read_bytes() == cleaned.encode("utf-8")


def test_emit_pasted_text_has_no_diff_path(tmp_path: Path) -> None:
    item = ingest.ingest_pasted(PASTED_SLOPPY_TEXT)
    thread_dir = orchestrate.init_thread(tmp_path / "scratch", "pasted-text-1")

    result = orchestrate.emit(thread_dir, item, "This paragraph is a demonstration.", [])

    assert result.diff_path is None
    assert result.diff == ""
    assert result.cleaned_text_path.exists()


def test_emit_html_diff_is_labeled_as_extracted_text(tmp_path: Path) -> None:
    from _deslop_fixtures import SLOPPY_HTML

    src = tmp_path / "index.html"
    src.write_text(SLOPPY_HTML, encoding="utf-8")
    item = ingest.ingest_path(src)

    thread_dir = orchestrate.init_thread(tmp_path / "scratch", "index")
    result = orchestrate.emit(thread_dir, item, "Our Product\n\nShips faster.\n", [])

    assert result.diff_path is not None
    assert "apply manually to the HTML source" in result.diff_path.read_text(
        encoding="utf-8"
    )
    # The HTML source itself is untouched.
    assert src.read_text(encoding="utf-8") == SLOPPY_HTML
