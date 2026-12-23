"""Read-only-over-inputs regression tests for `anvil:diff` (issue #925).

`anvil:diff` must NEVER write into a version dir, an origin file, or any
other input path -- version dirs are immutable, and that invariant is
load-bearing for the whole framework (the issue's own Constraints
section). These tests hash every input path before and after a full
CLI run (in each of the three modes) and assert byte-for-byte equality,
mirroring the SHA-256 zero-mutation discipline
`anvil:deslop`/`anvil:project-photos`/`anvil:project-scout` use for
their own read-only contracts.

Issue #1628 closed the one way that contract could still be broken: an
explicit ``--out`` naming an input. The second half of this file aims the
export at every protected input in each mode (through plain, relative,
symlinked and hard-linked spellings) and asserts the run fails with the
conflicting path named and the whole input tree byte-identical, while an
export to a separate report file keeps working.

Test filename is distinct per the #58 packaging convention.
"""

from __future__ import annotations

import contextlib
import errno
import hashlib
import importlib.util
import io
import json
import os
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Dict, List, Optional, Tuple
from unittest import mock

import pytest

_HERE = Path(__file__).resolve().parent
_CLI_PY = _HERE.parent / "lib" / "cli.py"


def _load_cli():
    name = "diff_cli"
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, _CLI_PY)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


cli = _load_cli()


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def test_versions_mode_never_mutates_a_tex_include_tree(tmp_path: Path) -> None:
    """A TeX comparison reads every file the masters reach; none is written."""

    master = (
        "\\documentclass{article}\n"
        "\\begin{document}\n"
        "\\input{sections/experiments}\n"
        "\\end{document}\n"
    )
    for n, word in enumerate(("provisional", "confirmed"), start=1):
        version_dir = tmp_path / f"acme.{n}"
        (version_dir / "sections").mkdir(parents=True)
        (version_dir / "main.tex").write_text(master, encoding="utf-8")
        (version_dir / "sections" / "experiments.tex").write_text(
            "\\input{sections/results}\n", encoding="utf-8"
        )
        (version_dir / "sections" / "results.tex").write_text(
            f"The result is {word}.\n", encoding="utf-8"
        )
        (version_dir / "sections" / "unused.tex").write_text(
            f"Draft {n}.\n", encoding="utf-8"
        )

    tracked = {p: _sha256(p) for p in tmp_path.rglob("*") if p.is_file()}
    before_tree = sorted(str(p) for p in tmp_path.rglob("*"))

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(
            [
                "versions",
                str(tmp_path),
                "acme",
                "--from",
                "1",
                "--to",
                "2",
                "--no-serve",
                "--lint",
                "none",
            ]
        )

    assert rc == 0
    assert "confirmed" in buf.getvalue()
    for path, digest in tracked.items():
        assert _sha256(path) == digest
    assert sorted(str(p) for p in tmp_path.rglob("*")) == before_tree


def test_files_mode_never_mutates_either_input(tmp_path: Path) -> None:
    left = tmp_path / "before.md"
    right = tmp_path / "after.md"
    left.write_text("Some prose here.\n", encoding="utf-8")
    right.write_text("Some revised prose here.\n", encoding="utf-8")
    before_left, before_right = _sha256(left), _sha256(right)
    before_listing = sorted(p.name for p in tmp_path.iterdir())

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(["files", str(left), str(right), "--no-serve"])

    assert rc == 0
    assert _sha256(left) == before_left
    assert _sha256(right) == before_right
    assert sorted(p.name for p in tmp_path.iterdir()) == before_listing


def test_versions_mode_never_mutates_version_dirs_or_sidecar(
    tmp_path: Path,
) -> None:
    thread_dir = tmp_path
    v1 = thread_dir / "acme.1"
    v1.mkdir()
    (v1 / "acme.md").write_text("First version.\n", encoding="utf-8")
    v2 = thread_dir / "acme.2"
    v2.mkdir()
    (v2 / "acme.md").write_text("Second version, revised.\n", encoding="utf-8")
    review_dir = thread_dir / "acme.2.review"
    review_dir.mkdir()
    review_path = review_dir / "_review.json"
    review_path.write_text(
        json.dumps(
            {
                "schema_version": "1",
                "kind": "judgment",
                "version_dir": "acme.2",
                "critic_id": "diff-test",
                "scores": [
                    {"dimension": "1_evidence", "score": 6, "max": 7}
                ],
                "findings": [],
            }
        ),
        encoding="utf-8",
    )

    tracked = {
        v1 / "acme.md": _sha256(v1 / "acme.md"),
        v2 / "acme.md": _sha256(v2 / "acme.md"),
        review_path: _sha256(review_path),
    }
    before_tree = sorted(str(p) for p in thread_dir.rglob("*"))

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(["versions", str(thread_dir), "acme", "--no-serve"])

    assert rc == 0
    for path, digest in tracked.items():
        assert _sha256(path) == digest
    assert sorted(str(p) for p in thread_dir.rglob("*")) == before_tree


def test_deslop_mode_never_mutates_origin_or_emit_dir(tmp_path: Path) -> None:
    origin = tmp_path / "site-copy.md"
    origin.write_text("Original sloppy copy.\n", encoding="utf-8")

    thread_dir = tmp_path / "scratch"
    emit_dir = thread_dir / "emit"
    emit_dir.mkdir(parents=True)
    cleaned = emit_dir / "cleaned.txt"
    cleaned.write_text("Cleaned copy.\n", encoding="utf-8")
    rationale = emit_dir / "rationale.md"
    rationale.write_text("# Deslop rationale\n\n- Tightened.\n", encoding="utf-8")

    tracked = {
        origin: _sha256(origin),
        cleaned: _sha256(cleaned),
        rationale: _sha256(rationale),
    }

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(
            ["deslop", str(thread_dir), "--origin", str(origin), "--no-serve"]
        )

    assert rc == 0
    for path, digest in tracked.items():
        assert _sha256(path) == digest


def test_out_flag_only_ever_writes_the_named_output_path(tmp_path: Path) -> None:
    """`--out` is the one documented write path -- confirm it writes
    exactly the one file named, nothing else, and inputs stay untouched."""

    left = tmp_path / "before.md"
    right = tmp_path / "after.md"
    left.write_text("a\n", encoding="utf-8")
    right.write_text("b\n", encoding="utf-8")
    before_left, before_right = _sha256(left), _sha256(right)
    out_path = tmp_path / "view.html"

    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(
            ["files", str(left), str(right), "--no-serve", "--out", str(out_path)]
        )

    assert rc == 0
    assert _sha256(left) == before_left
    assert _sha256(right) == before_right
    assert sorted(p.name for p in tmp_path.iterdir()) == sorted(
        ["before.md", "after.md", "view.html"]
    )


# ---------------------------------------------------------------------------
# `--out` must never land on an input (issue #1628)
# ---------------------------------------------------------------------------


def _snapshot(root: Path) -> Dict[str, Optional[str]]:
    """Every path under ``root`` -> its SHA-256 (``None`` for a directory).

    Comparing two snapshots catches a rewritten input AND a stray new
    file, so "the input tree is byte-identical" is one equality.
    """

    return {
        str(path.relative_to(root)): (_sha256(path) if path.is_file() else None)
        for path in sorted(root.rglob("*"))
    }


def _run(argv: List[str]) -> Tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = cli.main(argv)
    return rc, out.getvalue(), err.getvalue()


def _assert_refused(
    result: Tuple[int, str, str], *, names: Path, root: Path, before: dict
) -> None:
    rc, out, err = result
    assert rc == 1, f"expected a refusal, got rc={rc} stdout={out!r} stderr={err!r}"
    assert "--out" in err and "refusing" in err, err
    assert str(names) in err, f"error must name the affected path: {err!r}"
    assert "wrote" not in out
    assert _snapshot(root) == before, "a refused export must not touch the inputs"


@pytest.mark.parametrize("side", ["left", "right"])
@pytest.mark.parametrize("readable", [True, False], ids=["readable", "unreadable"])
def test_versions_mode_protects_external_tex_includes(
    tmp_path: Path, side: str, readable: bool, monkeypatch: pytest.MonkeyPatch
) -> None:
    for number, name in enumerate(("left", "right"), start=1):
        version = tmp_path / f"acme.{number}"
        version.mkdir()
        (version / "main.tex").write_text(f"\\input{{../{name}}}\n", encoding="utf-8")
        (tmp_path / f"{name}.tex").write_text(f"{name} section\n", encoding="utf-8")

    args = ["versions", str(tmp_path), "acme", "--no-serve", "--out"]
    section = tmp_path / f"{side}.tex"
    alias = tmp_path / "chapter-link.html"
    alias.hardlink_to(section)
    if not readable:
        read_text = Path.read_text

        def deny_chapter_read(path, *args, **kwargs):
            if path == section:
                raise PermissionError(str(path))
            return read_text(path, *args, **kwargs)

        monkeypatch.setattr(Path, "read_text", deny_chapter_read)

    before = _snapshot(tmp_path)
    for destination in (section, alias):
        _assert_refused(
            _run([*args, str(destination)]), names=section, root=tmp_path, before=before
        )

    report = tmp_path / "report.html"
    assert _run([*args, str(report)])[0] == 0
    html = report.read_text(encoding="utf-8")
    assert html.startswith("<!DOCTYPE html>")
    if readable:
        assert f"../{side}.tex" in html
    else:
        assert "comparison incomplete" in html
        assert f"../{side} — included from main.tex" in html


def test_external_include_below_a_regular_file_allows_separate_report(tmp_path: Path) -> None:
    (tmp_path / "chapters").write_text("Chapter index\n", encoding="utf-8")
    for number in (1, 2):
        version = tmp_path / f"acme.{number}"
        version.mkdir()
        (version / "main.tex").write_text("\\input{../chapters/results}\n", encoding="utf-8")

    report = tmp_path / "report.html"
    rc, _, err = _run(["versions", str(tmp_path), "acme", "--no-serve", "--out", str(report)])
    assert rc == 0, err
    assert "comparison incomplete" in report.read_text(encoding="utf-8")


def _files_pair(root: Path) -> Tuple[Path, Path]:
    left = root / "before.md"
    right = root / "after.md"
    left.write_text("The original draft.\n", encoding="utf-8")
    right.write_text("The revised draft.\n", encoding="utf-8")
    return left, right


def _versions_thread(root: Path) -> Path:
    """A thread with three versions; each one carries a critic sibling.

    ``acme.2.handout`` has no ``_review.json`` -- the viewer's overlay skips
    it, but ``<thread>.{N}.<tag>/`` siblings are immutable by layout
    convention whatever they hold, so it is protected all the same.
    """

    thread_dir = root / "thread"
    for n, body in ((1, "First version.\n"), (2, "Second version.\n"), (3, "Third.\n")):
        version_dir = thread_dir / f"acme.{n}"
        (version_dir / "figures").mkdir(parents=True)
        (version_dir / "acme.md").write_text(body, encoding="utf-8")
    for name in ("acme.1.review", "acme.2.review", "acme.3.review"):
        review_dir = thread_dir / name
        review_dir.mkdir()
        (review_dir / "_review.json").write_text(
            json.dumps(
                {
                    "schema_version": "1",
                    "kind": "judgment",
                    "version_dir": name.rsplit(".", 1)[0],
                    "critic_id": "diff-test",
                    "scores": [{"dimension": "1_evidence", "score": 6, "max": 7}],
                    "findings": [],
                }
            ),
            encoding="utf-8",
        )
    handout = thread_dir / "acme.2.handout"
    handout.mkdir()
    (handout / "handout.md").write_text("Terminal export.\n", encoding="utf-8")
    return thread_dir


def _deslop_run(root: Path, *, rationale: bool = True) -> Tuple[Path, Path]:
    origin = root / "site-copy.md"
    origin.write_text("Original sloppy copy.\n", encoding="utf-8")
    thread_dir = root / "scratch"
    emit_dir = thread_dir / "emit"
    emit_dir.mkdir(parents=True)
    (emit_dir / "cleaned.txt").write_text("Cleaned copy.\n", encoding="utf-8")
    if rationale:
        (emit_dir / "rationale.md").write_text(
            "# Deslop rationale\n\n- Tightened.\n", encoding="utf-8"
        )
    return thread_dir, origin


@pytest.mark.parametrize("side", ["left", "right"])
def test_files_mode_refuses_out_aimed_at_either_compared_file(
    tmp_path: Path, side: str
) -> None:
    """The reported incident: a typo'd ``--out`` replaced the draft's first
    line with ``<!DOCTYPE html>`` and the run exited 0."""

    left, right = _files_pair(tmp_path)
    victim = left if side == "left" else right
    before = _snapshot(tmp_path)

    result = _run(["files", str(left), str(right), "--no-serve", "--out", str(victim)])

    _assert_refused(result, names=victim, root=tmp_path, before=before)


@pytest.mark.parametrize("spelling", ["relative", "dotdot", "symlink", "hardlink"])
def test_files_mode_refuses_out_that_aliases_a_compared_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, spelling: str
) -> None:
    """The guard compares filesystem identity, not the typed string."""

    left, right = _files_pair(tmp_path)
    (tmp_path / "sub").mkdir()
    if spelling == "relative":
        monkeypatch.chdir(tmp_path)
        out_arg = "before.md"
    elif spelling == "dotdot":
        out_arg = str(tmp_path / "sub" / ".." / "before.md")
    else:
        alias = tmp_path / "sub" / "alias.md"
        try:
            if spelling == "symlink":
                alias.symlink_to(left)
            else:
                os.link(left, alias)
        except (OSError, NotImplementedError):
            pytest.skip(f"{spelling} not supported on this filesystem")
        out_arg = str(alias)
    before = _snapshot(tmp_path)

    result = _run(["files", str(left), str(right), "--no-serve", "--out", out_arg])

    _assert_refused(result, names=left, root=tmp_path, before=before)


@pytest.mark.parametrize("serve_flag", [[], ["--serve"]])
def test_out_conflict_is_refused_on_the_serving_paths_too(
    tmp_path: Path, serve_flag: List[str]
) -> None:
    """``--out`` writes in every serve mode, so the refusal cannot be a
    ``--no-serve``-only check -- and it fires before a server starts."""

    left, right = _files_pair(tmp_path)
    before = _snapshot(tmp_path)

    with mock.patch(
        "http.server.HTTPServer.serve_forever",
        side_effect=AssertionError("must not serve after a refused --out"),
    ):
        result = _run(["files", str(left), str(right), "--out", str(right), *serve_flag])

    _assert_refused(result, names=right, root=tmp_path, before=before)


@pytest.mark.parametrize(
    ("target", "conflict"),
    [
        ("acme.2/view.html", "acme.2"),  # a NEW file in a selected version dir
        ("acme.1/view.html", "acme.1"),
        ("acme.2/acme.md", "acme.2"),  # the compared body itself
        ("acme.2/figures/view.html", "acme.2"),  # nested, still inside
        ("acme.2.review/view.html", "acme.2.review"),  # a critic sibling
        ("acme.2.review/_review.json", "acme.2.review"),
        ("acme.1.review/view.html", "acme.1.review"),
        ("acme.2.handout/view.html", "acme.2.handout"),  # payload-less sibling
        ("acme.3/view.html", "acme.3"),  # a version this diff does not read (#1694)
        ("acme.3/acme.md", "acme.3"),  # its body -- the reported overwrite
        ("acme.3/figures/view.html", "acme.3"),
        ("acme.3.review/view.html", "acme.3.review"),  # an unread version's critic
        ("acme.3.review/_review.json", "acme.3.review"),
    ],
)
@pytest.mark.parametrize("overlay_flag", [[], ["--no-review-overlay"]])
def test_versions_mode_refuses_out_inside_any_version_dir_of_the_thread(
    tmp_path: Path, target: str, conflict: str, overlay_flag: List[str]
) -> None:
    """Every ``{thread}.{N}/`` dir is immutable once written, so the export
    is refused inside the two selected versions (#1628) and inside the
    ones the comparison never opens (#1694), overlay or not."""

    thread_dir = _versions_thread(tmp_path)
    before = _snapshot(tmp_path)

    result = _run(
        [
            "versions",
            str(thread_dir),
            "acme",
            "--from",
            "1",
            "--to",
            "2",
            "--no-serve",
            "--out",
            str(thread_dir / target),
            *overlay_flag,
        ]
    )

    _assert_refused(result, names=thread_dir / conflict, root=tmp_path, before=before)
    if conflict.startswith("acme.3"):
        role = (
            "unselected version directory"
            if conflict == "acme.3"
            else "sibling directory of acme.3"
        )
        assert f"it is inside {thread_dir / conflict} ({role})" in result[2], result[2]


def test_versions_mode_refuses_out_into_an_unselected_version_beside_a_latest_pin(
    tmp_path: Path,
) -> None:
    """The default ``.latest``-resolved comparison protects the versions
    it did not select as well (#1694)."""

    thread_dir = _versions_thread(tmp_path)
    try:
        (thread_dir / "acme.latest").symlink_to("acme.2")
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")
    before = _snapshot(tmp_path)

    result = _run(
        [
            "versions",
            str(thread_dir),
            "acme",
            "--no-serve",
            "--out",
            str(thread_dir / "acme.3" / "acme.md"),
        ]
    )

    _assert_refused(result, names=thread_dir / "acme.3", root=tmp_path, before=before)
    assert "(unselected version directory)" in result[2], result[2]


@pytest.mark.parametrize("case_sensitive", [False, True], ids=["folded", "exact"])
def test_versions_mode_finds_unselected_versions_using_filesystem_lookup(
    case_sensitive: bool,
) -> None:
    """The filesystem decides which directories belong to the requested
    slug: on a case-folding directory every ``acme.N`` is a version of
    ``ACME``; on an exact one they belong to another thread."""

    patcher_type = pytest.importorskip("pyfakefs.fake_filesystem_unittest").Patcher
    lib = cli._load_lib()
    with patcher_type() as patcher, mock.patch.object(cli, "_load_lib", return_value=lib):
        patcher.fs.is_case_sensitive = case_sensitive
        root = Path("/unselected-test")
        thread_dir = _versions_thread(root)
        if case_sensitive:
            for n in (1, 2):
                version = thread_dir / f"ACME.{n}"
                version.mkdir()
                (version / "ACME.md").write_text(
                    f"Uppercase draft {n}\n", encoding="utf-8"
                )
        before = _snapshot(root)
        args = ["versions", str(thread_dir), "ACME", "--from", "1", "--to", "2", "--no-serve"]

        for target in ("acme.3/acme.md", "acme.3.review/report.html"):
            dest = thread_dir / target
            result = _run([*args, "--out", str(dest)])
            if case_sensitive:
                assert result[0] == 0, result[2]
                assert dest.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
            else:
                _assert_refused(result, names=dest.parent, root=root, before=before)

        report = thread_dir / "report.html"
        rc, _, err = _run([*args, "--out", str(report)])
        assert rc == 0, err
        assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")


@pytest.mark.parametrize("private_entry", ["other.7", "other.3.review"])
def test_versions_mode_exports_beside_an_uninspectable_foreign_thread(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, private_entry: str
) -> None:
    thread_dir = _versions_thread(tmp_path)
    private = tmp_path / "private"
    private.mkdir()
    entry = thread_dir / private_entry
    try:
        entry.symlink_to(private, target_is_directory=True)
        if private_entry == "other.3.review":
            (thread_dir / "other.3").symlink_to("acme.3", target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")

    real_stat = Path.stat

    def private_target(path, *, follow_symlinks=True):
        if path == entry and follow_symlinks:
            raise PermissionError(errno.EACCES, "Permission denied", str(path))
        return real_stat(path, follow_symlinks=follow_symlinks)

    monkeypatch.setattr(Path, "stat", private_target)
    report = thread_dir / "report.html"
    rc, _, err = _run([
        "versions", str(thread_dir), "acme", "--from", "1", "--to", "2",
        "--no-serve", "--out", str(report),
    ])

    assert rc == 0, err
    assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")


def test_versions_mode_refuses_out_into_an_unselected_version_through_a_link(
    tmp_path: Path,
) -> None:
    """A directory link from outside the thread is still that version."""

    thread_dir = _versions_thread(tmp_path)
    link = tmp_path / "final-draft"
    try:
        link.symlink_to(thread_dir / "acme.3", target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")
    before = _snapshot(tmp_path)
    args = ["versions", str(thread_dir), "acme", "--from", "1", "--to", "2", "--no-serve"]

    result = _run([*args, "--out", str(link / "acme.md")])

    _assert_refused(result, names=thread_dir / "acme.3", root=tmp_path, before=before)


@pytest.mark.parametrize("export", [False, True], ids=["view", "export"])
def test_versions_mode_discovers_unselected_versions_only_for_an_export(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, export: bool
) -> None:
    """The other versions are collected for an explicit ``--out`` only, so
    a comparison that only serves the page keeps the scan-free path of an
    explicit ``--from`` (#1671, #1688)."""

    thread_dir = _versions_thread(tmp_path)
    sources = cli._load_lib().sources
    discoveries: List[Path] = []
    discover = sources.thread_version_inputs

    def recording_discovery(thread_dir: Path, slug: str) -> list:
        discoveries.append(Path(thread_dir))
        return discover(thread_dir, slug)

    monkeypatch.setattr(sources, "thread_version_inputs", recording_discovery)
    args = ["versions", str(thread_dir), "acme", "--from", "1", "--to", "2", "--no-serve"]

    if export:
        rc, out, err = _run([*args, "--out", str(tmp_path / "report.html")])
        assert "wrote" in out
    else:
        rc, out, err = _run(args)
        assert out.startswith("<!DOCTYPE html>")

    assert rc == 0, err
    assert bool(discoveries) is export


@pytest.mark.parametrize("case_sensitive", [False, True], ids=["folded", "exact"])
def test_versions_mode_matches_critic_siblings_using_filesystem_lookup(
    case_sensitive: bool,
) -> None:
    patcher_type = pytest.importorskip("pyfakefs.fake_filesystem_unittest").Patcher
    lib = cli._load_lib()
    with patcher_type() as patcher, mock.patch.object(cli, "_load_lib", return_value=lib):
        patcher.fs.is_case_sensitive = case_sensitive
        root = Path("/versions-test")
        thread_dir = _versions_thread(root)
        if case_sensitive:
            for n in (1, 2):
                version = thread_dir / f"ACME.{n}"
                version.mkdir()
                (version / "ACME.md").write_text(f"Uppercase draft {n}\n", encoding="utf-8")
        before = _snapshot(root)
        args = ["versions", str(thread_dir), "ACME", "--from", "1", "--to", "2", "--no-serve"]

        for n in (1, 2):
            review_dir = thread_dir / f"acme.{n}.review"
            dest = review_dir / "report.html"
            result = _run([*args, "--out", str(dest)])
            if case_sensitive:
                assert result[0] == 0, result[2]
                assert dest.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
            else:
                _assert_refused(result, names=review_dir, root=root, before=before)

        report = thread_dir / "report.html"
        rc, _, err = _run([*args, "--out", str(report)])
        assert rc == 0, err
        assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")


@pytest.mark.parametrize("directory", ["acme.2", "acme.2.review", "acme.3", "acme.3.review"])
@pytest.mark.parametrize(
    "destination",
    [
        "linked-figure", "shared-figure", "linked-new", "shared-new",
        "linked-parent", "shared-parent",
    ],
)
def test_versions_mode_protects_files_in_linked_subdirectories(
    tmp_path: Path, directory: str, destination: str
) -> None:
    thread_dir = _versions_thread(tmp_path)
    shared = tmp_path / "assets" / "shared-figures"
    shared.mkdir(parents=True)
    (shared / "legend.svg").write_text("<svg/>\n", encoding="utf-8")
    protected = thread_dir / directory
    figures = protected / "figures"
    if figures.exists():
        figures.rmdir()
    try:
        figures.symlink_to(shared, target_is_directory=True)
        (shared / "back").symlink_to(protected, target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")
    before = _snapshot(tmp_path)
    args = ["versions", str(thread_dir), "acme", "--from", "1", "--to", "2", "--no-serve"]
    out = {
        "linked-figure": figures / "legend.svg",
        "shared-figure": shared / "legend.svg",
        "linked-new": figures / "new-report.html",
        "shared-new": shared / "new-report.html",
        "linked-parent": figures / ".." / "report.html",
        "shared-parent": shared.parent / "report.html",
    }[destination]

    result = _run([*args, "--out", str(out)])

    if destination.endswith("-parent"):
        assert result[0] == 0, result[2]
        report = shared.parent / "report.html"
        assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
        after = _snapshot(tmp_path)
        del after[str(report.relative_to(tmp_path))]
        assert after == before
        return

    if destination.endswith("-figure"):
        _assert_refused(result, names=figures / "legend.svg", root=tmp_path, before=before)
        assert f"(file inside {protected})" in result[2]
    else:
        _assert_refused(result, names=figures, root=tmp_path, before=before)
        assert f"it is inside {figures}" in result[2]

    report = thread_dir / "report.html"
    rc, _, err = _run([*args, "--out", str(report)])
    assert rc == 0, err
    assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
    after = _snapshot(tmp_path)
    assert after.pop(str(report.relative_to(tmp_path)))
    assert after == before


@pytest.mark.parametrize(
    ("blocked_path", "operation"),
    [
        ("thread", "list directory"),
        ("thread/acme.2.review", "list directory"),
        ("thread/acme.2.review/_review.json", "inspect"),
        ("thread/acme.3", "list directory"),  # a version this diff never reads
        ("thread/acme.3/acme.md", "inspect"),
    ],
)
@pytest.mark.parametrize("existing_report", [False, True])
def test_versions_mode_refuses_out_when_input_discovery_is_incomplete(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    blocked_path: str,
    operation: str,
    existing_report: bool,
) -> None:
    thread_dir = _versions_thread(tmp_path)
    blocked = tmp_path / blocked_path
    report = tmp_path / "report.html"
    if existing_report:
        report.write_text("Previous report\n", encoding="utf-8")
    before = _snapshot(tmp_path)
    iterdir = Path.iterdir
    scandir = os.scandir
    stat = os.stat

    def guarded_iterdir(path):
        if path == blocked:
            raise PermissionError(errno.EACCES, "Permission denied", str(path))
        return iterdir(path)

    def guarded_scandir(path):
        if Path(path) == blocked:
            raise PermissionError(errno.EACCES, "Permission denied", str(path))
        return scandir(path)

    def guarded_stat(path, *args, **kwargs):
        if path in (blocked, str(blocked)):
            raise PermissionError(errno.EACCES, "Permission denied", str(path))
        return stat(path, *args, **kwargs)

    args = ["versions", str(thread_dir), "acme", "--from", "1", "--to", "2", "--no-serve"]
    with monkeypatch.context() as mock_fs:
        if operation == "inspect":
            mock_fs.setattr(os, "stat", guarded_stat)
        else:
            mock_fs.setattr(Path, "iterdir", guarded_iterdir)
            mock_fs.setattr(os, "scandir", guarded_scandir)
        export = _run([*args, "--out", str(report)])
        view = _run(args)

    _assert_refused(export, names=blocked, root=tmp_path, before=before)
    assert f"cannot {operation} {blocked}" in export[2]
    assert view[0] == 0, view[2]
    assert view[1].startswith("<!DOCTYPE html>")


@pytest.mark.parametrize("link_kind", ["hardlink", "symlink"])
def test_versions_mode_refuses_out_that_aliases_a_critic_scorecard(
    tmp_path: Path, link_kind: str
) -> None:
    thread_dir = _versions_thread(tmp_path)
    scorecard = thread_dir / "acme.2.review" / "_review.json"
    out = tmp_path / "view.html"
    try:
        if link_kind == "hardlink":
            os.link(scorecard, out)
        else:
            scorecard.rename(out)
            scorecard.symlink_to(out)
    except (OSError, NotImplementedError):
        pytest.skip(f"{link_kind} not supported on this filesystem")
    before = _snapshot(tmp_path)

    result = _run(
        ["versions", str(thread_dir), "acme", "--to", "2", "--no-serve", "--out", str(out)]
    )

    _assert_refused(result, names=scorecard, root=tmp_path, before=before)


@pytest.mark.parametrize(
    "target",
    [
        "acme.latest/view.html",  # through the pin
        "acme.2/view.html",  # the directory the pin resolves to
        "acme.latest.review/view.html",  # through the sibling pin
        "acme.2.review/view.html",  # the sibling of the resolved directory
    ],
)
def test_versions_mode_refuses_out_through_a_pinned_latest_symlink(
    tmp_path: Path, target: str
) -> None:
    """A ``.latest`` pin selects ``acme.2`` under another name; both names
    (and both spellings of its critic sibling) reach the same input."""

    thread_dir = _versions_thread(tmp_path)
    try:
        (thread_dir / "acme.latest").symlink_to("acme.2")
        (thread_dir / "acme.latest.review").symlink_to("acme.2.review")
    except (OSError, NotImplementedError):
        pytest.skip("symlinks not supported on this filesystem")
    before = _snapshot(tmp_path)

    rc, out, err = _run(
        [
            "versions",
            str(thread_dir),
            "acme",
            "--no-serve",
            "--out",
            str(thread_dir / target),
        ]
    )

    assert rc == 1, f"expected a refusal, got rc={rc} stdout={out!r} stderr={err!r}"
    assert "refusing" in err and str(thread_dir) in err, err
    assert _snapshot(tmp_path) == before


def test_versions_mode_protects_selected_review_when_latest_advances(tmp_path: Path) -> None:
    thread_dir = _versions_thread(tmp_path)
    pin = thread_dir / "acme.latest"
    pin.symlink_to("acme.2")
    scorecard = thread_dir / "acme.2.review" / "_review.json"
    before = _snapshot(tmp_path)
    lib = cli._load_lib()
    resolve_body = lib.sources.resolve_body_file

    def advance_before_body_lookup(version_dir: Path, slug: str) -> Optional[Path]:
        if pin.resolve() == thread_dir / "acme.2":
            pin.unlink()
            pin.symlink_to("acme.3")
        return resolve_body(version_dir, slug)

    with (
        mock.patch.object(cli, "_load_lib", return_value=lib),
        mock.patch.object(
            lib.sources, "resolve_body_file", side_effect=advance_before_body_lookup
        ),
        mock.patch.object(lib.overlay, "load_review_overlay") as load_review,
    ):
        result = _run(
            ["versions", str(thread_dir), "acme", "--no-serve", "--out", str(scorecard)]
        )

    assert pin.resolve() == thread_dir / "acme.3"
    _assert_refused(result, names=scorecard.parent, root=tmp_path, before=before)
    load_review.assert_not_called()


@pytest.mark.parametrize("target", ["origin", "cleaned", "rationale"])
def test_deslop_mode_refuses_out_aimed_at_an_input(tmp_path: Path, target: str) -> None:
    thread_dir, origin = _deslop_run(tmp_path)
    victim = {
        "origin": origin,
        "cleaned": thread_dir / "emit" / "cleaned.txt",
        "rationale": thread_dir / "emit" / "rationale.md",
    }[target]
    before = _snapshot(tmp_path)

    result = _run(
        [
            "deslop",
            str(thread_dir),
            "--origin",
            str(origin),
            "--no-serve",
            "--out",
            str(victim),
        ]
    )

    _assert_refused(result, names=victim, root=tmp_path, before=before)


def test_deslop_mode_checks_out_before_reading_rationale(tmp_path: Path) -> None:
    thread_dir, origin = _deslop_run(tmp_path)
    rationale = thread_dir / "emit" / "rationale.md"
    rationale.write_bytes("- Révisé.\n".encode("latin-1"))
    before = _snapshot(tmp_path)

    result = _run(
        ["deslop", str(thread_dir), "--origin", str(origin), "--no-serve", "--out", str(origin)]
    )

    _assert_refused(result, names=origin, root=tmp_path, before=before)


def test_deslop_mode_refuses_out_at_the_rationale_slot_when_absent(
    tmp_path: Path,
) -> None:
    """``emit/rationale.md`` is an input slot whether or not this run has
    one: HTML written there would be read back as rationale next time."""

    thread_dir, origin = _deslop_run(tmp_path, rationale=False)
    slot = thread_dir / "emit" / "rationale.md"
    before = _snapshot(tmp_path)

    result = _run(
        ["deslop", str(thread_dir), "--origin", str(origin), "--no-serve", "--out", str(slot)]
    )

    _assert_refused(result, names=slot, root=tmp_path, before=before)
    assert not slot.exists()


@pytest.mark.parametrize("case_sensitive", [False, True], ids=["folded", "exact"])
def test_deslop_mode_checks_absent_rationale_using_directory_case_rules(
    case_sensitive: bool,
) -> None:
    patcher_type = pytest.importorskip("pyfakefs.fake_filesystem_unittest").Patcher
    lib = cli._load_lib()
    with patcher_type() as patcher, mock.patch.object(cli, "_load_lib", return_value=lib):
        patcher.fs.is_case_sensitive = case_sensitive
        root = Path("/deslop-test")
        root.mkdir()
        thread_dir, origin = _deslop_run(root, rationale=False)
        emit_dir = thread_dir / "emit"
        slot = emit_dir / "rationale.md"
        variant = emit_dir / "RATIONALE.md"
        if case_sensitive:
            # Distinct directory entries can still share a file identity.
            os.link(emit_dir / "cleaned.txt", emit_dir / "CLEANED.TXT")
        before = _snapshot(root)
        argv = ["deslop", str(thread_dir), "--origin", str(origin), "--no-serve"]

        result = _run([*argv, "--out", str(variant)])

        if case_sensitive:
            assert result[0] == 0, result[2]
            assert variant.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
        else:
            _assert_refused(result, names=slot, root=root, before=before)
            assert not variant.exists()
        assert not slot.exists()

        report = emit_dir / "report.html"
        rc, _, err = _run([*argv, "--out", str(report)])
        assert rc == 0, err
        assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
        assert not slot.exists()


@pytest.mark.parametrize(
    ("cwd", "thread_arg"),
    [("acme.2", ".."), ("acme.2/figures", "../..")],
)
def test_versions_mode_exports_beside_versions_from_inside_a_version(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, cwd: str, thread_arg: str
) -> None:
    thread_dir = _versions_thread(tmp_path)
    before = _snapshot(thread_dir)
    monkeypatch.chdir(thread_dir / cwd)

    rc, _, err = _run(
        [
            "versions", thread_arg, "acme", "--from", "1", "--to", "2",
            "--no-serve", "--out", f"{thread_arg}/report.html",
        ]
    )

    assert rc == 0, err
    report = thread_dir / "report.html"
    assert report.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")
    after = _snapshot(thread_dir)
    del after["report.html"]
    assert after == before


def test_out_to_a_separate_report_still_writes_html_in_every_mode(
    tmp_path: Path,
) -> None:
    """The guard is narrow: a destination that is not an input -- beside
    the compared files, in the thread dir next to the version dirs, in the
    deslop scratch thread, or somewhere else entirely -- exports as before."""

    files_root = tmp_path / "files"
    files_root.mkdir()
    left, right = _files_pair(files_root)
    thread_dir = _versions_thread(tmp_path)
    scratch, origin = _deslop_run(tmp_path)
    reports = tmp_path / "reports"
    reports.mkdir()
    before = _snapshot(tmp_path)

    runs = [
        (["files", str(left), str(right)], files_root / "view.html"),
        (["files", str(left), str(right)], reports / "files.html"),
        (["versions", str(thread_dir), "acme", "--from", "1", "--to", "2"],
         thread_dir / "acme-1-vs-2.html"),
        (["versions", str(thread_dir), "acme", "--from", "1", "--to", "2"],
         reports / "versions.html"),
        (["deslop", str(scratch), "--origin", str(origin)], scratch / "report.html"),
        (["deslop", str(scratch), "--origin", str(origin)], reports / "deslop.html"),
    ]
    for argv, out_path in runs:
        rc, out, err = _run([*argv, "--no-serve", "--out", str(out_path)])
        assert rc == 0, f"{argv} -> {out_path}: rc={rc} stderr={err!r}"
        assert f"wrote {out_path}" in out
        assert out_path.read_text(encoding="utf-8").startswith("<!DOCTYPE html>")

    after = _snapshot(tmp_path)
    written = {str(out_path.relative_to(tmp_path)) for _, out_path in runs}
    assert set(after) - set(before) == written, "only the named reports are new"
    assert {k: v for k, v in after.items() if k not in written} == before
