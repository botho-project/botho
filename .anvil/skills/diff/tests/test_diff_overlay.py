"""Tests for `anvil:diff`'s sidecar overlay assembly (issue #925).

Covers ``load_review_overlay`` (a real ``.review`` critic sibling with
scores + findings, evidence_span line-anchoring only when the span's path
names the displayed body -- issue #1651 -- a missing sibling, and a
malformed sidecar -- all graceful-degrade, never raise) and
``load_rhetoric_lint_overlay`` (findings translated with their line
anchors, and the zero-findings case).

Test filename is distinct per the #58 packaging convention.
"""

from __future__ import annotations

import json
from pathlib import Path

from _diff_skill_lib import overlay


def _write_review(critic_dir: Path, *, version_dir: str) -> None:
    critic_dir.mkdir(parents=True, exist_ok=True)
    payload = {
        "schema_version": "1",
        "kind": "judgment",
        "version_dir": version_dir,
        "critic_id": "diff-test-critic",
        "scores": [
            {
                "dimension": "9_rhetorical_economy",
                "score": 5,
                "max": 7,
                "critical": False,
                "evidence_span": "acme.md:L3-L4",
                "justification": "One hedge phrase in the opener.",
            },
            {
                "dimension": "1_evidence",
                "score": None,
                "max": 7,
            },
        ],
        "findings": [
            {
                "severity": "minor",
                "dimension": "9_rhetorical_economy",
                "evidence_span": "acme.md:L3",
                "rationale": "Opens with a hedge.",
                "suggested_fix": "Cut the hedge phrase.",
            },
            {
                "severity": "nit",
                "rationale": "Unanchored cross-cutting note.",
                "suggested_fix": "Consider a read-through.",
            },
        ],
    }
    (critic_dir / "_review.json").write_text(
        json.dumps(payload), encoding="utf-8"
    )


def _version_with_body(tmp_path: Path, name: str = "acme.3") -> "tuple[Path, Path]":
    version_dir = tmp_path / name
    version_dir.mkdir()
    body = version_dir / "acme.md"
    body.write_text("one\ntwo\nthree\nfour\n", encoding="utf-8")
    return version_dir, body


def test_load_review_overlay_scores_and_findings(tmp_path: Path) -> None:
    version_dir, body = _version_with_body(tmp_path)
    critic_dir = tmp_path / "acme.3.review"
    _write_review(critic_dir, version_dir="acme.3")

    notes = overlay.load_review_overlay(version_dir, body)

    sources = {n.source for n in notes}
    assert sources == {"review:review"}

    scored = [n for n in notes if "9_rhetorical_economy: 5/7" in n.message]
    assert len(scored) == 1
    assert scored[0].line == 3

    unowned = [n for n in notes if "1_evidence" in n.message]
    assert unowned == []  # score=None dims are skipped, not fabricated

    anchored_finding = [n for n in notes if "Cut the hedge phrase" in n.message]
    assert len(anchored_finding) == 1
    assert anchored_finding[0].line == 3
    assert anchored_finding[0].severity == "minor"

    unanchored_finding = [
        n for n in notes if "cross-cutting" in n.message
    ]
    assert len(unanchored_finding) == 1
    assert unanchored_finding[0].line is None


def test_load_review_overlay_missing_sibling_degrades_gracefully(
    tmp_path: Path,
) -> None:
    version_dir, body = _version_with_body(tmp_path, "acme.1")
    assert overlay.load_review_overlay(version_dir, body) == []


def test_load_review_overlay_malformed_json_degrades_gracefully(
    tmp_path: Path,
) -> None:
    version_dir, body = _version_with_body(tmp_path, "acme.1")
    critic_dir = tmp_path / "acme.1.review"
    critic_dir.mkdir()
    (critic_dir / "_review.json").write_text("{not valid json", encoding="utf-8")

    assert overlay.load_review_overlay(version_dir, body) == []


def _write_spans_review(critic_dir: Path, spans: "dict[str, str]") -> None:
    """One scored dimension and one finding per ``{marker: evidence_span}``."""

    critic_dir.mkdir(parents=True, exist_ok=True)
    payload = {
        "schema_version": "1",
        "kind": "judgment",
        "version_dir": critic_dir.name.rsplit(".", 1)[0],
        "critic_id": "diff-test-critic",
        "scores": [
            {
                "dimension": f"dim_{marker}",
                "score": 4,
                "max": 7,
                "evidence_span": span,
                "justification": f"score {marker}",
            }
            for marker, span in spans.items()
        ],
        "findings": [
            {
                "severity": "minor",
                "evidence_span": span,
                "rationale": f"finding {marker}",
                "suggested_fix": "Fix it.",
            }
            for marker, span in spans.items()
        ],
    }
    (critic_dir / "_review.json").write_text(
        json.dumps(payload), encoding="utf-8"
    )


def _by_marker(notes: list, marker: str) -> list:
    """The score note and the finding note written for ``marker``."""

    prefixes = (f"dim_{marker}:", f"finding {marker} ")
    return [n for n in notes if n.message.startswith(prefixes)]


def test_span_naming_another_file_is_not_anchored_to_the_body(
    tmp_path: Path,
) -> None:
    # Issue #1651: the trailing ``:L<n>`` used to be kept and the path
    # dropped, so a span in an included file anchored to the same line
    # number of the displayed body.
    version_dir, body = _version_with_body(tmp_path)
    (version_dir / "sections").mkdir()
    (version_dir / "sections" / "intro.md").write_text(
        "a\nb\nc\n", encoding="utf-8"
    )
    _write_spans_review(
        tmp_path / "acme.3.review",
        {"body": "acme.md:L2", "included": "sections/intro.md:L2"},
    )

    notes = overlay.load_review_overlay(version_dir, body)

    on_body = _by_marker(notes, "body")
    assert [n.line for n in on_body] == [2, 2]  # the score and the finding

    elsewhere = _by_marker(notes, "included")
    assert len(elsewhere) == 2  # the score and the finding
    assert [n.line for n in elsewhere] == [None, None]
    # The span survives so the author can still find the passage.
    assert [n.location for n in elsewhere] == ["sections/intro.md:L2"] * 2


def test_span_naming_the_body_through_its_version_dir_is_anchored(
    tmp_path: Path,
) -> None:
    # ``anvil/lib/examples/review-example.json`` writes spans from the
    # thread dir (``acme-seed.3/memo.md:L8-L14``); a sibling version's
    # body with the same filename is still a different file.
    version_dir, body = _version_with_body(tmp_path)
    _version_with_body(tmp_path, "acme.2")
    _write_spans_review(
        tmp_path / "acme.3.review",
        {"own": "acme.3/acme.md:L4", "sibling": "acme.2/acme.md:L4"},
    )

    notes = overlay.load_review_overlay(version_dir, body)

    assert [n.line for n in _by_marker(notes, "own")] == [4, 4]
    sibling = _by_marker(notes, "sibling")
    assert [n.line for n in sibling] == [None, None]
    assert [n.location for n in sibling] == ["acme.2/acme.md:L4"] * 2


def test_version_relative_file_wins_even_with_own_version_prefix(tmp_path: Path) -> None:
    version_dir, body = _version_with_body(tmp_path)
    nested = version_dir / version_dir.name
    nested.mkdir()
    (nested / body.name).write_text("A different file.\n", encoding="utf-8")
    span = "acme.3/acme.md:L2"
    _write_spans_review(tmp_path / "acme.3.review", {"nested": span})

    notes = overlay.load_review_overlay(version_dir, body)

    assert [(n.line, n.location) for n in notes] == [(None, span)] * 2


def test_load_rhetoric_lint_overlay_translates_findings() -> None:
    text = "This will delve into the topic.\n" * 3
    notes = overlay.load_rhetoric_lint_overlay(text)

    assert notes  # the default rule set flags "delve"
    assert all(n.source == "rhetoric_lint" for n in notes)
    assert any(n.line is not None for n in notes)


def test_load_rhetoric_lint_overlay_clean_text_is_empty() -> None:
    text = "Revenue grew twelve percent in the third quarter.\n"
    notes = overlay.load_rhetoric_lint_overlay(text)
    assert notes == []
