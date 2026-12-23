"""Tests for `anvil:diff`'s input-mode resolution (issue #925).

Covers ``resolve_body_file``, ``enumerate_versions``,
``resolve_version_pair`` (including the pinned-``.latest``-symlink case
via ``anvil.lib.latest_resolution``), ``resolve_deslop_pair``, and the
issue #1628 output guard (``version_dir_inputs``, ``thread_version_inputs``,
``deslop_inputs``, ``check_output_path``).

Test filename is distinct per the #58 packaging convention.
"""

from __future__ import annotations

import os
from pathlib import Path
from typing import List, Tuple

import pytest
from _diff_skill_lib import sources

from anvil.lib.body_resolution import FIXED_BODY_NAMES

_UNRELATED_SIBLINGS = 100


def _make_version(thread_dir: Path, slug: str, n: int, body: str) -> Path:
    version_dir = thread_dir / f"{slug}.{n}"
    version_dir.mkdir(parents=True, exist_ok=True)
    (version_dir / f"{slug}.md").write_text(body, encoding="utf-8")
    return version_dir


def _make_portfolio(thread_dir: Path, slug: str = "acme") -> None:
    for n in (1, 2, 3):
        _make_version(thread_dir, slug, n, f"{slug} v{n}\n")
    for i in range(_UNRELATED_SIBLINGS):
        (thread_dir / f"other-{i}.1.review").mkdir()


def _record_predecessor_enumeration(monkeypatch: pytest.MonkeyPatch) -> List[Path]:
    calls: List[Path] = []
    real_enumerate = sources.enumerate_versions

    def recording_enumerate(thread_dir: Path, slug: str) -> List[int]:
        calls.append(Path(thread_dir))
        return real_enumerate(thread_dir, slug)

    monkeypatch.setattr(sources, "enumerate_versions", recording_enumerate)
    return calls


def _record_thread_dir_probes(
    monkeypatch: pytest.MonkeyPatch, thread_dir: Path
) -> Tuple[List[Path], List[Path]]:
    listings: List[Path] = []
    child_checks: List[Path] = []
    real_iterdir = Path.iterdir
    real_is_dir = Path.is_dir

    def recording_iterdir(self: Path):
        if self == thread_dir:
            listings.append(self)
        return real_iterdir(self)

    def recording_is_dir(self: Path) -> bool:
        if self.parent == thread_dir:
            child_checks.append(self)
        return real_is_dir(self)

    monkeypatch.setattr(Path, "iterdir", recording_iterdir)
    monkeypatch.setattr(Path, "is_dir", recording_is_dir)
    return listings, child_checks


# ---------------------------------------------------------------------------
# TeX include trees (issue #1663)
# ---------------------------------------------------------------------------


def _write_tex(path: Path, text: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def test_resolve_tex_tree_lists_entry_then_sections_by_version_relative_path(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "\\input{sections/experiments}\n")
    _write_tex(
        version_dir / "sections" / "experiments.tex", "\\input{sections/results}\n"
    )
    _write_tex(version_dir / "sections" / "results.tex", "The result is provisional.\n")
    _write_tex(version_dir / "sections" / "unused.tex", "Never included.\n")

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == [
        "main.tex",
        "sections/experiments.tex",
        "sections/results.tex",
    ]
    assert tree.entry.path == "main.tex"
    assert [s.file for s in tree.sources] == [
        (version_dir / p).resolve()
        for p in (
            "main.tex",
            "sections/experiments.tex",
            "sections/results.tex",
        )
    ]
    assert tree.unresolved == ()


def test_resolve_tex_tree_stays_version_relative_through_a_latest_symlink(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "acme.2"
    _write_tex(version_dir / "main.tex", "\\input{sections/results}\n")
    _write_tex(version_dir / "sections" / "results.tex", "Confirmed.\n")
    os.symlink("acme.2", tmp_path / "acme.latest")
    pinned = tmp_path / "acme.latest"

    tree = sources.resolve_tex_tree(pinned, pinned / "main.tex")

    assert [s.path for s in tree.sources] == ["main.tex", "sections/results.tex"]


def test_resolve_tex_tree_names_symlinked_sections_by_include_path(
    tmp_path: Path,
) -> None:
    """Two include names are two sources, even on one backing file."""

    version_dir = tmp_path / "acme.1"
    entry = _write_tex(
        version_dir / "main.tex",
        "\\input{sections/primary}\n\\input{sections/secondary}\n",
    )
    target = _write_tex(version_dir / "variants" / "control.tex", "No response.\n")
    (version_dir / "sections").mkdir()
    for name in ("primary.tex", "secondary.tex"):
        os.symlink("../variants/control.tex", version_dir / "sections" / name)

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == [
        "main.tex",
        "sections/primary.tex",
        "sections/secondary.tex",
    ]
    assert [s.file for s in tree.sections] == [target.resolve()] * 2


def test_resolve_tex_tree_reports_a_symlinked_includer_by_its_include_path(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "\\input{sections/primary}\n")
    _write_tex(version_dir / "variants" / "control.tex", "\\input{sections/gone}\n")
    (version_dir / "sections").mkdir()
    os.symlink("../variants/control.tex", version_dir / "sections" / "primary.tex")

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert len(tree.unresolved) == 1
    assert "included from sections/primary.tex" in tree.unresolved[0]


def test_resolve_tex_tree_reports_an_unresolved_include_with_its_including_file(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "\\input{sections/results}\n")

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == ["main.tex"]
    assert len(tree.unresolved) == 1
    assert "sections/results" in tree.unresolved[0]
    assert "main.tex" in tree.unresolved[0]
    assert [(s.path, s.include_key) for s in tree.unreached] == [
        ("sections/results.tex", ("sections/results.tex",))
    ]


def test_resolve_tex_tree_ignores_a_commented_out_include(tmp_path: Path) -> None:
    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "% \\input{sections/old}\n")

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == ["main.tex"]
    assert tree.unresolved == ()


def test_resolve_tex_tree_missing_entry_is_a_clean_error(tmp_path: Path) -> None:
    with pytest.raises(sources.VersionPairError):
        sources.resolve_tex_tree(tmp_path / "acme.1", tmp_path / "acme.1" / "main.tex")


def test_resolve_tex_tree_reaches_children_through_undecodable_source(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "\\input{sections/latin1}\n")
    section = version_dir / "sections" / "latin1.tex"
    section.parent.mkdir(parents=True)
    section.write_bytes(b"caf\xe9 in latin-1\n\\input{sections/results}\n")
    _write_tex(version_dir / "sections" / "results.tex", "Results.\n")

    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == [
        "main.tex",
        "sections/latin1.tex",
        "sections/results.tex",
    ]
    assert tree.unresolved == ()


def test_resolve_tex_tree_unreadable_entry_is_a_clean_error(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    entry = _write_tex(tmp_path / "main.tex", "Paper.\n")

    def unreadable(*args, **kwargs):
        raise PermissionError("master unreadable")

    monkeypatch.setattr(Path, "read_text", unreadable)
    with pytest.raises(sources.VersionPairError, match="master"):
        sources.resolve_tex_tree(tmp_path, entry)


def test_resolve_tex_tree_keeps_the_identity_of_an_unreadable_section(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A section the master includes but the walk could not read is listed
    under the path and include key the other version pairs it by."""

    version_dir = tmp_path / "acme.1"
    entry = _write_tex(version_dir / "main.tex", "\\input{sections/locked}\n")
    locked = _write_tex(version_dir / "sections" / "locked.tex", "Locked.\n")
    read_text = Path.read_text

    def refuse(path, *args, **kwargs):
        if path == locked.resolve():
            raise PermissionError(str(path))
        return read_text(path, *args, **kwargs)

    monkeypatch.setattr(Path, "read_text", refuse)
    tree = sources.resolve_tex_tree(version_dir, entry)

    assert [s.path for s in tree.sources] == ["main.tex"]
    assert len(tree.unresolved) == 1
    assert [(s.path, s.include_key, s.file) for s in tree.unreached] == [
        ("sections/locked.tex", ("sections/locked.tex",), locked.resolve())
    ]


def _tree(tmp_path: Path, name: str, entry: str, sections: list) -> sources.TexTree:
    version_dir = tmp_path / name
    _write_tex(version_dir / entry, "".join(f"\\input{{{s}}}\n" for s in sections))
    for section in sections:
        _write_tex(version_dir / f"{section}.tex", f"{section}\n")
    return sources.resolve_tex_tree(version_dir, version_dir / entry)


def test_pair_tex_trees_pairs_sections_by_path_and_keeps_the_entry_first(
    tmp_path: Path,
) -> None:
    left = _tree(
        tmp_path / "l", "acme.1", "main.tex", ["sections/intro", "sections/results"]
    )
    right = _tree(
        tmp_path / "r",
        "acme.2",
        "main.tex",
        ["sections/results", "sections/discussion"],
    )

    pairs = sources.pair_tex_trees(left, right)

    assert [(p.path, p.left is not None, p.right is not None) for p in pairs] == [
        ("main.tex", True, True),
        ("sections/intro.tex", True, False),
        ("sections/results.tex", True, True),
        ("sections/discussion.tex", False, True),
    ]
    assert pairs[0].left == left.entry.file
    assert pairs[0].right == right.entry.file
    assert pairs[2].left == left.sections[1].file
    assert pairs[2].right == right.sections[0].file
    assert pairs[1].right is None
    assert pairs[3].left is None


def test_pair_tex_trees_names_differently_named_entries_with_both_names(
    tmp_path: Path,
) -> None:
    left = _tree(tmp_path / "l", "acme.1", "paper.tex", [])
    right = _tree(tmp_path / "r", "acme.2", "main.tex", [])

    (pair,) = sources.pair_tex_trees(left, right)

    assert pair.path == "paper.tex → main.tex"


def test_pair_tex_trees_marks_an_unreadable_section_on_its_side(tmp_path: Path) -> None:
    """A section the newer version includes but could not read is paired
    with the older version's copy, against nothing, and said to be
    unavailable there -- not added, not removed."""

    left = _tree(tmp_path / "l", "acme.1", "main.tex", ["sections/results"])
    right = _tree(tmp_path / "r", "acme.2", "main.tex", ["sections/results"])
    right = sources.TexTree(
        sources=(right.entry,),
        unresolved=("sections/results — included from main.tex",),
        unreached=(
            sources.TexSource(
                "sections/results.tex",
                tmp_path / "r" / "acme.2" / "sections" / "results.tex",
                ("sections/results.tex",),
            ),
        ),
    )

    pairs = sources.pair_tex_trees(left, right)

    assert [
        (
            p.path,
            p.left is not None,
            p.right is not None,
            p.left_unavailable,
            p.right_unavailable,
        )
        for p in pairs
    ] == [
        ("main.tex", True, True, False, False),
        ("sections/results.tex", True, False, False, True),
    ]
    assert pairs[1].left == left.sections[0].file


# ---------------------------------------------------------------------------
# resolve_body_file
# ---------------------------------------------------------------------------


def test_resolve_body_file_finds_markdown(tmp_path: Path) -> None:
    version_dir = _make_version(tmp_path, "acme", 1, "hello\n")
    found = sources.resolve_body_file(version_dir)
    assert found == version_dir / "acme.md"


def test_resolve_body_file_finds_tex_when_no_markdown(tmp_path: Path) -> None:
    version_dir = tmp_path / "spec.2"
    version_dir.mkdir()
    (version_dir / "spec.tex").write_text("\\section{X}\n", encoding="utf-8")
    found = sources.resolve_body_file(version_dir)
    assert found == version_dir / "spec.tex"


def test_resolve_body_file_falls_back_to_largest_candidate(tmp_path: Path) -> None:
    version_dir = tmp_path / "thing.1"
    version_dir.mkdir()
    (version_dir / "small.md").write_text("x\n", encoding="utf-8")
    (version_dir / "bigger.md").write_text("x" * 500 + "\n", encoding="utf-8")
    found = sources.resolve_body_file(version_dir, slug="thing")
    assert found == version_dir / "bigger.md"


def test_resolve_body_file_fixed_deck_name_beats_larger_speaker_notes(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "pitch.1"
    version_dir.mkdir()
    (version_dir / "deck.md").write_text("---\n# North\n---\n", encoding="utf-8")
    (version_dir / "speaker-notes.md").write_text("Notes.\n" * 100, encoding="utf-8")
    found = sources.resolve_body_file(version_dir, slug="pitch")
    assert found == version_dir / "deck.md"


def test_resolve_body_file_fixed_deck_name_beats_larger_changelog_and_notes(
    tmp_path: Path,
) -> None:
    version_dir = tmp_path / "talk.2"
    version_dir.mkdir()
    (version_dir / "deck.md").write_text("---\n# South\n---\n", encoding="utf-8")
    (version_dir / "changelog.md").write_text("Changed.\n" * 100, encoding="utf-8")
    notes_dir = version_dir / "notes"
    notes_dir.mkdir()
    (notes_dir / "slide-1.md").write_text("Long notes.\n" * 100, encoding="utf-8")
    found = sources.resolve_body_file(version_dir, slug="talk")
    assert found == version_dir / "deck.md"


@pytest.mark.parametrize("body_name", FIXED_BODY_NAMES)
def test_resolve_body_file_fixed_name_beats_larger_sibling(
    tmp_path: Path, body_name: str
) -> None:
    version_dir = tmp_path / "acme.1"
    version_dir.mkdir()
    (version_dir / body_name).write_text("body\n", encoding="utf-8")
    (version_dir / "other.md").write_text("x" * 500 + "\n", encoding="utf-8")
    found = sources.resolve_body_file(version_dir)
    assert found == version_dir / body_name


def test_resolve_body_file_slug_markdown_beats_fixed_name(tmp_path: Path) -> None:
    version_dir = tmp_path / "acme.1"
    version_dir.mkdir()
    (version_dir / "acme.md").write_text("body\n", encoding="utf-8")
    (version_dir / "deck.md").write_text("x" * 500 + "\n", encoding="utf-8")
    found = sources.resolve_body_file(version_dir)
    assert found == version_dir / "acme.md"


def test_resolve_body_file_slug_tex_beats_fixed_name(tmp_path: Path) -> None:
    version_dir = tmp_path / "widget.2"
    version_dir.mkdir()
    (version_dir / "widget.tex").write_text("\\section{X}\n", encoding="utf-8")
    (version_dir / "report.md").write_text("x" * 500 + "\n", encoding="utf-8")
    found = sources.resolve_body_file(version_dir)
    assert found == version_dir / "widget.tex"


def test_resolve_body_file_returns_none_when_nothing_found(tmp_path: Path) -> None:
    version_dir = tmp_path / "empty.1"
    version_dir.mkdir()
    assert sources.resolve_body_file(version_dir) is None


def test_resolve_body_file_missing_dir_returns_none(tmp_path: Path) -> None:
    assert sources.resolve_body_file(tmp_path / "nope.1") is None


# ---------------------------------------------------------------------------
# enumerate_versions
# ---------------------------------------------------------------------------


def test_enumerate_versions_sorted(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    _make_version(tmp_path, "acme", 3, "v3\n")
    _make_version(tmp_path, "acme", 2, "v2\n")
    assert sources.enumerate_versions(tmp_path, "acme") == [1, 2, 3]


def test_enumerate_versions_missing_thread_dir(tmp_path: Path) -> None:
    assert sources.enumerate_versions(tmp_path / "nope", "acme") == []


def test_enumerate_versions_ignores_critic_siblings(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    (tmp_path / "acme.1.review").mkdir()
    assert sources.enumerate_versions(tmp_path, "acme") == [1]


# ---------------------------------------------------------------------------
# resolve_version_pair
# ---------------------------------------------------------------------------


def test_resolve_version_pair_defaults_to_latest_and_previous(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    _make_version(tmp_path, "acme", 2, "v2\n")
    _make_version(tmp_path, "acme", 3, "v3\n")

    left, right = sources.resolve_version_pair(tmp_path, "acme")
    assert left.name == "acme.2"
    assert right.name == "acme.3"


def test_resolve_version_pair_explicit_from_to(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    _make_version(tmp_path, "acme", 2, "v2\n")
    _make_version(tmp_path, "acme", 3, "v3\n")

    left, right = sources.resolve_version_pair(tmp_path, "acme", from_n=1, to_n=3)
    assert left.name == "acme.1"
    assert right.name == "acme.3"


def test_resolve_version_pair_honors_pinned_latest_symlink(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    _make_version(tmp_path, "acme", 2, "v2\n")
    _make_version(tmp_path, "acme", 3, "v3\n")
    # Pin .latest at v2 even though v3 exists (issue #288's load-bearing
    # AC, re-verified here through resolve_version_pair's default path).
    os.symlink("acme.2", tmp_path / "acme.latest")

    left, right = sources.resolve_version_pair(tmp_path, "acme")
    assert right == tmp_path / "acme.latest"
    assert left.name == "acme.1"


def test_resolve_version_pair_no_versions_raises(tmp_path: Path) -> None:
    with pytest.raises(sources.VersionPairError):
        sources.resolve_version_pair(tmp_path, "acme")


def test_resolve_version_pair_single_version_requires_explicit_from(
    tmp_path: Path,
) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    with pytest.raises(sources.VersionPairError):
        sources.resolve_version_pair(tmp_path, "acme")


def test_resolve_version_pair_explicit_missing_from_raises(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    with pytest.raises(sources.VersionPairError):
        sources.resolve_version_pair(tmp_path, "acme", from_n=99, to_n=1)


def test_resolve_version_pair_explicit_missing_to_raises(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    with pytest.raises(sources.VersionPairError):
        sources.resolve_version_pair(tmp_path, "acme", to_n=99)


def test_resolve_version_pair_reports_missing_to_before_missing_from(
    tmp_path: Path,
) -> None:
    _make_version(tmp_path, "acme", 1, "v1\n")
    with pytest.raises(sources.VersionPairError, match=r"acme\.99$"):
        sources.resolve_version_pair(tmp_path, "acme", from_n=98, to_n=99)


def test_resolve_version_pair_explicit_from_to_skips_predecessor_scan(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _make_portfolio(tmp_path)
    enumerations = _record_predecessor_enumeration(monkeypatch)
    listings, child_checks = _record_thread_dir_probes(monkeypatch, tmp_path)

    left, right = sources.resolve_version_pair(tmp_path, "acme", from_n=1, to_n=3)

    assert (left, right) == (tmp_path / "acme.1", tmp_path / "acme.3")
    assert enumerations == []
    assert listings == []
    assert sorted(child_checks) == sorted([tmp_path / "acme.3", tmp_path / "acme.1"])


def test_resolve_version_pair_explicit_from_pinned_latest_skips_predecessor_scan(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _make_portfolio(tmp_path)
    os.symlink("acme.2", tmp_path / "acme.latest")
    enumerations = _record_predecessor_enumeration(monkeypatch)
    listings, child_checks = _record_thread_dir_probes(monkeypatch, tmp_path)

    left, right = sources.resolve_version_pair(tmp_path, "acme", from_n=1)

    assert (left, right) == (tmp_path / "acme.1", tmp_path / "acme.latest")
    assert enumerations == []
    assert listings == []
    assert child_checks == [tmp_path / "acme.1"]


def test_resolve_version_pair_implicit_from_enumerates_once(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _make_portfolio(tmp_path)
    enumerations = _record_predecessor_enumeration(monkeypatch)

    left, right = sources.resolve_version_pair(tmp_path, "acme")

    assert (left.name, right.name) == ("acme.2", "acme.3")
    assert enumerations == [tmp_path]


# ---------------------------------------------------------------------------
# resolve_version_dir
# ---------------------------------------------------------------------------


def test_resolve_version_dir_passes_numbered_dir_through(tmp_path: Path) -> None:
    version_dir = _make_version(tmp_path, "acme", 3, "v3\n")
    assert sources.resolve_version_dir(version_dir) == version_dir


def test_resolve_version_dir_follows_symlink_to_numbered_target(tmp_path: Path) -> None:
    target = _make_version(tmp_path, "acme", 3, "v3\n")
    os.symlink("acme.3", tmp_path / "acme.latest")
    base = sources.resolve_version_dir(tmp_path / "acme.latest")
    assert base == target.resolve()
    assert base.name == "acme.3"


def test_resolve_version_dir_keeps_real_latest_directory(tmp_path: Path) -> None:
    latest = tmp_path / "acme.latest"
    latest.mkdir()
    assert sources.resolve_version_dir(latest) == latest


def test_resolve_version_dir_dangling_symlink_falls_back(tmp_path: Path) -> None:
    latest = tmp_path / "acme.latest"
    os.symlink("acme.9", latest)
    assert sources.resolve_version_dir(latest) == latest


def test_resolve_version_dir_falls_back_when_target_stat_is_denied(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    target = _make_version(tmp_path, "acme", 3, "v3\n").resolve()
    latest = tmp_path / "acme.latest"
    latest.symlink_to(target)

    def deny_directory_check(path: Path) -> bool:
        assert path == target
        raise PermissionError(path)

    monkeypatch.setattr(Path, "is_dir", deny_directory_check)
    assert sources.resolve_version_dir(latest) == latest


# ---------------------------------------------------------------------------
# resolve_deslop_pair
# ---------------------------------------------------------------------------


def test_resolve_deslop_pair(tmp_path: Path) -> None:
    origin = tmp_path / "index.md"
    origin.write_text("Sloppy prose.\n", encoding="utf-8")

    thread_dir = tmp_path / "scratch" / "index"
    emit_dir = thread_dir / "emit"
    emit_dir.mkdir(parents=True)
    (emit_dir / "cleaned.txt").write_text("Clean prose.\n", encoding="utf-8")
    (emit_dir / "rationale.md").write_text(
        "# Deslop rationale\n\n- Tightened the opener.\n", encoding="utf-8"
    )

    resolved_origin, cleaned, rationale = sources.resolve_deslop_pair(
        thread_dir, origin
    )
    assert resolved_origin == origin
    assert cleaned == emit_dir / "cleaned.txt"
    assert rationale == emit_dir / "rationale.md"


def test_resolve_deslop_pair_missing_cleaned_raises(tmp_path: Path) -> None:
    origin = tmp_path / "index.md"
    origin.write_text("x\n", encoding="utf-8")
    with pytest.raises(sources.VersionPairError):
        sources.resolve_deslop_pair(tmp_path / "scratch", origin)


def test_resolve_deslop_pair_missing_origin_raises(tmp_path: Path) -> None:
    thread_dir = tmp_path / "scratch"
    emit_dir = thread_dir / "emit"
    emit_dir.mkdir(parents=True)
    (emit_dir / "cleaned.txt").write_text("clean\n", encoding="utf-8")
    with pytest.raises(sources.VersionPairError):
        sources.resolve_deslop_pair(thread_dir, tmp_path / "missing.md")


def test_resolve_deslop_pair_no_rationale_is_none(tmp_path: Path) -> None:
    origin = tmp_path / "index.md"
    origin.write_text("x\n", encoding="utf-8")
    thread_dir = tmp_path / "scratch"
    emit_dir = thread_dir / "emit"
    emit_dir.mkdir(parents=True)
    (emit_dir / "cleaned.txt").write_text("y\n", encoding="utf-8")

    _, _, rationale = sources.resolve_deslop_pair(thread_dir, origin)
    assert rationale is None


# ---------------------------------------------------------------------------
# Output guard: version_dir_inputs / deslop_inputs / check_output_path (#1628)
# ---------------------------------------------------------------------------


def _protected_names(inputs) -> list:
    return sorted(item.path.name for item in inputs)


@pytest.mark.parametrize("relative", [False, True])
def test_version_dir_inputs_cover_the_dir_and_every_sibling(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, relative: bool
) -> None:
    version_dir = _make_version(tmp_path, "acme", 2, "body\n")
    (tmp_path / "acme.2.review").mkdir()
    (tmp_path / "acme.2.review" / "_review.json").write_text("{}", encoding="utf-8")
    # No recognizable review payload: discover_critics would skip it, but a
    # `<thread>.{N}.<tag>/` sibling is immutable whatever it holds.
    (tmp_path / "acme.2.handout").mkdir()
    # Not siblings of acme.2: another version, a sibling of another
    # version, a two-segment tag, and a plain file with a sibling's name.
    _make_version(tmp_path, "acme", 20, "other\n")
    (tmp_path / "acme.20.review").mkdir()
    (tmp_path / "acme.2.review.bak").mkdir()
    (tmp_path / "acme.2.html").write_text("<html>", encoding="utf-8")

    if relative:
        monkeypatch.chdir(tmp_path)
        version_dir = Path(version_dir.name)
    inputs = sources.version_dir_inputs(version_dir)

    assert _protected_names(inputs) == ["acme.2", "acme.2.handout", "acme.2.review"]
    assert all(item.tree for item in inputs)


def test_version_dir_inputs_follow_a_latest_symlink(tmp_path: Path) -> None:
    _make_version(tmp_path, "acme", 2, "body\n")
    (tmp_path / "acme.2.review").mkdir()
    try:
        os.symlink("acme.2", tmp_path / "acme.latest")
        os.symlink("acme.2.review", tmp_path / "acme.latest.review")
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")

    inputs = sources.version_dir_inputs(tmp_path / "acme.latest")

    assert _protected_names(inputs) == [
        "acme.2",
        "acme.2.review",
        "acme.latest",
        "acme.latest.review",
    ]


def test_thread_version_inputs_cover_every_version_dir_of_the_slug(
    tmp_path: Path,
) -> None:
    _make_portfolio(tmp_path)
    (tmp_path / "acme.3.review").mkdir()
    (tmp_path / "acme.3.handout").mkdir()
    (tmp_path / "acme.4.md").write_text("a file, not a version\n", encoding="utf-8")
    try:
        os.symlink("acme.2", tmp_path / "acme.latest")
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")

    inputs = sources.thread_version_inputs(tmp_path, "acme")

    assert _protected_names(inputs) == [
        "acme.1",
        "acme.2",
        "acme.3",
        "acme.3.handout",
        "acme.3.review",
    ]
    assert all(item.tree for item in inputs)
    assert {item.why for item in inputs} == {
        "every version directory of the thread and its critic siblings is "
        "immutable once written, so anvil:diff never writes into one"
    }
    assert [item.role for item in inputs] == [
        "unselected version directory",
        "unselected version directory",
        "unselected version directory",
        "sibling directory of acme.3",
        "sibling directory of acme.3",
    ]


def test_thread_version_inputs_names_the_unselected_dir_in_a_refusal(
    tmp_path: Path,
) -> None:
    _make_portfolio(tmp_path)
    protected = sources.thread_version_inputs(tmp_path, "acme")

    with pytest.raises(sources.OutputConflictError) as excinfo:
        sources.check_output_path(tmp_path / "acme.3" / "new.html", protected)

    message = str(excinfo.value)
    assert (
        f"it is inside {tmp_path / 'acme.3'} (unselected version directory)" in message
    )
    assert "an input of this diff" not in message
    sources.check_output_path(tmp_path / "report.html", protected)


def test_thread_version_inputs_follow_a_version_symlink(
    tmp_path: Path,
) -> None:
    draft = tmp_path / "drafts" / "third"
    draft.mkdir(parents=True)
    (draft / "acme.md").write_text("v3\n", encoding="utf-8")
    for n in (1, 2):
        _make_version(tmp_path, "acme", n, f"v{n}\n")
    try:
        (tmp_path / "acme.3").symlink_to(draft, target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")

    inputs = sources.thread_version_inputs(tmp_path, "acme")

    assert _protected_names(inputs) == ["acme.1", "acme.2", "acme.3", "third"]


def test_thread_version_inputs_fails_closed_on_an_unlistable_thread_dir(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """``enumerate_versions`` answers ``[]`` and lets a comparison proceed;
    the export guard cannot afford the same silence."""

    _make_portfolio(tmp_path)
    real_iterdir = Path.iterdir

    def deny(path: Path):
        if path == tmp_path:
            raise PermissionError(str(path))
        return real_iterdir(path)

    monkeypatch.setattr(Path, "iterdir", deny)

    assert sources.enumerate_versions(tmp_path, "acme") == []
    with pytest.raises(sources.OutputInspectionError, match="cannot list directory"):
        sources.thread_version_inputs(tmp_path, "acme")


def test_thread_version_inputs_fails_closed_on_an_uninspectable_child(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _make_portfolio(tmp_path)
    real_stat = os.stat

    def deny(path, *args, **kwargs):
        if Path(path) == tmp_path / "acme.3":
            raise PermissionError(str(path))
        return real_stat(path, *args, **kwargs)

    monkeypatch.setattr(os, "stat", deny)

    with pytest.raises(sources.OutputInspectionError, match="cannot inspect .*acme.3"):
        sources.thread_version_inputs(tmp_path, "acme")


def test_deslop_inputs_name_origin_cleaned_and_the_rationale_slot(
    tmp_path: Path,
) -> None:
    origin = tmp_path / "index.md"
    thread_dir = tmp_path / "scratch"

    inputs = sources.deslop_inputs(thread_dir, origin)

    assert [item.path for item in inputs] == [
        origin,
        thread_dir / "emit" / "cleaned.txt",
        thread_dir / "emit" / "rationale.md",
    ]
    assert not any(item.tree for item in inputs)


def test_check_output_path_allows_a_destination_outside_the_inputs(
    tmp_path: Path,
) -> None:
    version_dir = _make_version(tmp_path, "acme", 2, "body\n")
    body = version_dir / "acme.md"
    protected = [
        sources.ProtectedInput(body, "body file"),
        *sources.version_dir_inputs(version_dir),
    ]

    # Beside the version dir, a similarly-named sibling FILE, a missing
    # parent directory, and a prefix-only name match are all fine.
    for out in (
        tmp_path / "report.html",
        tmp_path / "acme.2.html",
        tmp_path / "missing-dir" / "report.html",
        tmp_path / "acme.22" / "report.html",
    ):
        sources.check_output_path(out, protected)


def test_check_output_path_refuses_a_protected_file_and_names_it(
    tmp_path: Path,
) -> None:
    left = tmp_path / "before.md"
    left.write_text("a\n", encoding="utf-8")

    with pytest.raises(sources.OutputConflictError) as excinfo:
        sources.check_output_path(
            tmp_path / "sub" / ".." / "before.md",
            [sources.ProtectedInput(left, "left input file")],
        )

    message = str(excinfo.value)
    assert str(left) in message
    assert "left input file" in message
    assert "--out" in message


def test_check_output_path_refuses_a_protected_file_that_does_not_exist_yet(
    tmp_path: Path,
) -> None:
    slot = tmp_path / "emit" / "rationale.md"

    with pytest.raises(sources.OutputConflictError):
        sources.check_output_path(slot, [sources.ProtectedInput(slot, "rationale")])


def test_check_output_path_refuses_anything_at_or_under_a_protected_tree(
    tmp_path: Path,
) -> None:
    version_dir = _make_version(tmp_path, "acme", 2, "body\n")
    protected = sources.version_dir_inputs(version_dir)

    for out in (
        version_dir,
        version_dir / "new.html",
        version_dir / "not-yet" / "deeper" / "new.html",
        tmp_path / "acme.2" / ".." / "acme.2" / "new.html",
    ):
        with pytest.raises(sources.OutputConflictError) as excinfo:
            sources.check_output_path(out, protected)
        assert str(version_dir) in str(excinfo.value)


def test_check_output_path_sees_through_symlinks_and_hard_links(
    tmp_path: Path,
) -> None:
    version_dir = _make_version(tmp_path, "acme", 2, "body\n")
    body = version_dir / "acme.md"
    outside = tmp_path / "outside"
    outside.mkdir()
    try:
        os.symlink(version_dir, outside / "dir-link")
        os.symlink(body, outside / "file-link.md")
        os.symlink(version_dir / "pending.html", outside / "dangling.html")
        os.link(body, outside / "hard-link.md")
    except (OSError, NotImplementedError):
        pytest.skip("links not supported on this filesystem")
    protected = [
        sources.ProtectedInput(body, "body file"),
        *sources.version_dir_inputs(version_dir),
    ]

    for out in (
        outside / "dir-link" / "new.html",
        outside / "file-link.md",
        outside / "dangling.html",
        outside / "hard-link.md",
    ):
        with pytest.raises(sources.OutputConflictError):
            sources.check_output_path(out, protected)


def test_check_output_path_inspects_a_directory_shared_by_trees_once(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The versions of a thread often link one figures directory. Protecting
    every version (#1694) must not inspect that directory's files once per
    version, and the shared directory must stay protected."""

    shared = tmp_path / "shared"
    shared.mkdir()
    figure = shared / "figure.svg"
    figure.write_text("<svg/>\n", encoding="utf-8")
    for n in (1, 2, 3):
        version = _make_version(tmp_path, "acme", n, f"v{n}\n")
        try:
            os.symlink(os.path.relpath(shared, version), version / "figures")
        except (OSError, NotImplementedError):
            pytest.skip("symlinks not supported on this filesystem")
    protected = sources.thread_version_inputs(tmp_path, "acme")
    real_stat = os.stat
    inspections: List[Path] = []

    def counting_stat(path, *args, **kwargs):
        if Path(path).name == figure.name:
            inspections.append(Path(path))
        return real_stat(path, *args, **kwargs)

    monkeypatch.setattr(os, "stat", counting_stat)

    sources.check_output_path(tmp_path / "report.html", protected)

    assert len(inspections) == 1
    with pytest.raises(sources.OutputConflictError):
        sources.check_output_path(shared / "new-report.html", protected)
