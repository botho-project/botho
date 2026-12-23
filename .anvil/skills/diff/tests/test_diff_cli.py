"""Tests for `anvil/skills/diff/lib/cli.py` (issue #925).

Mirrors the ``project-share``/``cli.py`` precedent (issue #755): a
directly runnable argparse entry point that loads its sibling `lib/`
package via ``anvil.lib.skill_lib_loader`` at call time (not at module
import time -- module-level imports stay stdlib-only, verified in a
subprocess with a stripped ``sys.path``).

Covered:

- CLI module present + module-level imports are stdlib-only.
- ``files`` mode happy path with ``--no-serve``: exit 0, HTML printed,
  nothing written (no ``--out``).
- ``files`` mode with ``--out``: the HTML lands at the given path.
- ``versions`` mode happy path against two real version dirs (with a
  ``.review`` sidecar on the newer one) — exit 0, overlay content present.
- ``versions`` mode review-note placement (issue #1651): a note is inline
  only when its evidence span names the displayed body and that line has a
  row; a span in an included file, or past the body's end, is a
  document-level note on the same side, shown exactly once with its span.
- ``deslop`` mode happy path against a real ``emit/`` dir.
- Missing-file / missing-version error paths: exit 1, diagnostic on
  stderr, nothing written.

Test filename is distinct per the #58 packaging convention.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

_HERE = Path(__file__).resolve().parent
_LIB_DIR = _HERE.parent / "lib"
_CLI_PY = _LIB_DIR / "cli.py"


_PANE_NOTE_RE = re.compile(
    r'<li class="note-[^"]+"><strong>\[review:[^\]]+\]</strong>(.*?)</li>',
    re.DOTALL,
)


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


class TestCliModuleShape(unittest.TestCase):
    def test_cli_file_present(self) -> None:
        self.assertTrue(_CLI_PY.is_file(), f"missing CLI module: {_CLI_PY}")

    def test_module_import_is_stdlib_only(self) -> None:
        with TemporaryDirectory() as td:
            code = (
                "import sys; "
                "sys.path = [p for p in sys.path if p not in ('', '.')]; "
                "import importlib.util as u; "
                f"s = u.spec_from_file_location('cli_probe', {str(_CLI_PY)!r}); "
                "m = u.module_from_spec(s); s.loader.exec_module(m); "
                "print('ok')"
            )
            env = {k: v for k, v in os.environ.items() if k != "PYTHONPATH"}
            result = subprocess.run(
                [sys.executable, "-c", code],
                capture_output=True,
                text=True,
                cwd=td,
                env=env,
            )
        self.assertEqual(
            result.returncode, 0, f"standalone import failed:\n{result.stderr}"
        )
        self.assertIn("ok", result.stdout)


class TestCliFilesMode(unittest.TestCase):
    def test_no_serve_prints_html_and_writes_nothing(self) -> None:
        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            left.write_text("The cat sat.\n", encoding="utf-8")
            right.write_text("The cat sat quietly.\n", encoding="utf-8")

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    ["files", str(left), str(right), "--no-serve", "--lint", "none"]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("<!DOCTYPE html>", out)
            self.assertIn("quietly", out)
            # No stray output files.
            self.assertEqual(sorted(p.name for p in Path(td).iterdir()), ["after.md", "before.md"])

    def test_out_flag_writes_html_file(self) -> None:
        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            left.write_text("a\n", encoding="utf-8")
            right.write_text("b\n", encoding="utf-8")
            out_path = Path(td) / "view.html"

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    [
                        "files",
                        str(left),
                        str(right),
                        "--no-serve",
                        "--out",
                        str(out_path),
                        "--lint",
                        "none",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertTrue(out_path.is_file())
            self.assertIn("<!DOCTYPE html>", out_path.read_text(encoding="utf-8"))

    def test_missing_file_exits_nonzero(self) -> None:
        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            left.write_text("a\n", encoding="utf-8")
            buf_out, buf_err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(buf_out), contextlib.redirect_stderr(
                buf_err
            ):
                rc = cli.main(
                    ["files", str(left), str(Path(td) / "missing.md"), "--no-serve"]
                )
            self.assertEqual(rc, 1)
            self.assertIn("not found", buf_err.getvalue())


class TestCliVersionsMode(unittest.TestCase):
    def test_versions_mode_with_review_overlay(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            v1 = thread_dir / "acme.1"
            v1.mkdir()
            (v1 / "acme.md").write_text("Opening line.\nSecond line.\n", encoding="utf-8")

            v2 = thread_dir / "acme.2"
            v2.mkdir()
            (v2 / "acme.md").write_text(
                "Opening line revised.\nSecond line.\n", encoding="utf-8"
            )
            review_dir = thread_dir / "acme.2.review"
            review_dir.mkdir()
            (review_dir / "_review.json").write_text(
                json.dumps(
                    {
                        "schema_version": "1",
                        "kind": "judgment",
                        "version_dir": "acme.2",
                        "critic_id": "diff-test",
                        "scores": [
                            {
                                "dimension": "9_rhetorical_economy",
                                "score": 6,
                                "max": 7,
                                "evidence_span": "acme.md:L1",
                                "justification": "Tightened.",
                            }
                        ],
                        "findings": [],
                    }
                ),
                encoding="utf-8",
            )

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    ["versions", str(thread_dir), "acme", "--no-serve", "--lint", "none"]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("Tightened", out)
            self.assertIn("revised", out)

    def test_versions_mode_explicit_from_renders_named_and_pinned_panes(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            bodies = {
                1: "The cat sat.\n",
                2: "The cat sat calmly.\n",
                3: "The cat sat loudly.\n",
            }
            for n, body in bodies.items():
                version_dir = thread_dir / f"acme.{n}"
                version_dir.mkdir()
                (version_dir / "acme.md").write_text(body, encoding="utf-8")
            os.symlink("acme.2", thread_dir / "acme.latest")

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    [
                        "versions",
                        td,
                        "acme",
                        "--from",
                        "1",
                        "--no-review-overlay",
                        "--no-serve",
                        "--lint",
                        "none",
                    ]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("<h2>acme.1</h2>", out)
            self.assertIn("<h2>acme.latest</h2>", out)
            self.assertIn("calmly", out)
            self.assertNotIn("loudly", out)

    def test_versions_mode_diffs_deck_source_not_larger_speaker_notes(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            notes = "ZZSPEAKERNOTE token that dwarfs the slide source.\n" * 40
            for n, heading in ((1, "North"), (2, "South")):
                version_dir = thread_dir / f"pitch.{n}"
                version_dir.mkdir()
                (version_dir / "deck.md").write_text(
                    f"---\nmarp: true\n---\n\n# {heading}\n", encoding="utf-8"
                )
                (version_dir / "speaker-notes.md").write_text(notes, encoding="utf-8")

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    [
                        "versions",
                        str(thread_dir),
                        "pitch",
                        "--no-serve",
                        "--lint",
                        "none",
                    ]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("North", out)
            self.assertIn("South", out)
            self.assertNotIn("ZZSPEAKERNOTE", out)

    def test_versions_mode_diffs_deck_source_not_larger_changelog(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            changelog = "ZZCHANGELOG token that dwarfs the slide source.\n" * 40
            for n, heading in ((1, "North"), (2, "South")):
                version_dir = thread_dir / f"talk.{n}"
                version_dir.mkdir()
                (version_dir / "deck.md").write_text(
                    f"---\nmarp: true\n---\n\n# {heading}\n", encoding="utf-8"
                )
                (version_dir / "changelog.md").write_text(changelog, encoding="utf-8")
                notes_dir = version_dir / "notes"
                notes_dir.mkdir()
                (notes_dir / "slide-1.md").write_text(
                    "Long notes.\n" * 40, encoding="utf-8"
                )

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    [
                        "versions",
                        str(thread_dir),
                        "talk",
                        "--no-serve",
                        "--lint",
                        "none",
                    ]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("North", out)
            self.assertIn("South", out)
            self.assertNotIn("ZZCHANGELOG", out)

    def test_versions_mode_missing_thread_exits_nonzero(self) -> None:
        with TemporaryDirectory() as td:
            buf_out, buf_err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(buf_out), contextlib.redirect_stderr(
                buf_err
            ):
                rc = cli.main(["versions", td, "acme", "--no-serve"])
            self.assertEqual(rc, 1)
            self.assertTrue(buf_err.getvalue())


# Review placements from issue #1651, as ``marker -> evidence_span``. The
# body is ``paper.tex`` (three lines); it includes ``sections/method.tex``
# (six lines).
_SPANS = {
    "BODY-L3": "paper.tex:L3",
    "LEADING-SPACE": " paper.tex:L1",
    "INCLUDED-L2": "sections/method.tex:L2",
    "INCLUDED-L6": "sections/method.tex:L6",
    "BODY-PAST-EOF": "paper.tex:L40-L42",
    "THREAD-ONLY": "alias.tex:L2",
    "SLIDE": "deck.pdf:slide=7",
    "PAGE": "paper.pdf:page=2",
}


def _write_paper_version(version_dir: Path, closing: str) -> None:
    (version_dir / "sections").mkdir(parents=True)
    (version_dir / "paper.tex").write_text(
        "\\section{Method}\n\\input{sections/method}\n" + closing + "\n",
        encoding="utf-8",
    )
    (version_dir / "sections" / "method.tex").write_text(
        "".join(f"Method sentence {n}.\n" for n in range(1, 7)),
        encoding="utf-8",
    )


def _write_placement_review(critic_dir: Path, spans: dict) -> None:
    """One scored dimension and one finding per ``marker -> span``."""

    critic_dir.mkdir()
    payload = {
        "schema_version": "1",
        "kind": "judgment",
        "version_dir": critic_dir.name.rsplit(".", 1)[0],
        "critic_id": "diff-test",
        "scores": [
            {
                "dimension": f"dim_{n}",
                "score": 4,
                "max": 7,
                "evidence_span": span,
                "justification": f"SCORE-{marker}",
            }
            for n, (marker, span) in enumerate(spans.items(), start=1)
        ],
        "findings": [
            {
                "severity": "minor",
                "evidence_span": span,
                "rationale": f"FINDING-{marker}",
                "suggested_fix": "Fix it.",
            }
            for marker, span in spans.items()
        ],
    }
    (critic_dir / "_review.json").write_text(
        json.dumps(payload), encoding="utf-8"
    )


def _page_regions(page: str) -> dict:
    """Cut a rendered page into the four places a note can be shown."""

    rail, sep, panes = page.partition('<main class="panes')
    assert sep, "page has no panes"
    left, sep, right = panes.partition('<section class="pane pane-right">')
    assert sep, "page has no right pane"
    before, _, after = rail.partition("Document-level notes (after)")
    return {
        "rail_before": before,
        "rail_after": after,
        "pane_left": left,
        "pane_right": right,
    }


def _row(pane: str, line: int) -> str:
    match = re.search(
        rf'<div class="line[^"]*" data-line="{line}">(.*?)</div>', pane, re.S
    )
    assert match, f"pane has no row for line {line}"
    return match.group(1)


class TestCliVersionsReviewNotePlacement(unittest.TestCase):
    """Issue #1651: place a review note by the file its span names."""

    def _render(self, td: str, *, review_on: str) -> str:
        thread_dir = Path(td)
        _write_paper_version(thread_dir / "paper.1", "The closing claim holds.")
        _write_paper_version(
            thread_dir / "paper.2", "The closing claim holds broadly."
        )
        # Neither a colliding thread-relative path nor a thread-only
        # alias makes the review's version-relative path name the body.
        body = thread_dir / review_on / "paper.tex"
        (body.parent / " paper.tex").write_text("Separate file.\n", encoding="utf-8")
        (thread_dir / "sections").mkdir()
        (thread_dir / "sections" / "method.tex").symlink_to(body)
        (thread_dir / "alias.tex").symlink_to(body)
        _write_placement_review(thread_dir / f"{review_on}.review", _SPANS)

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cli.main(
                [
                    "versions",
                    str(thread_dir),
                    "paper",
                    "--from",
                    "1",
                    "--to",
                    "2",
                    "--lint",
                    "none",
                    "--no-serve",
                ]
            )
        self.assertEqual(rc, 0)
        return buf.getvalue()

    def test_numbered_span_is_inline_for_explicit_and_latest_destination(self) -> None:
        from anvil.lib.latest_resolution import update_latest_symlinks

        with TemporaryDirectory() as td:
            thread = Path(td)
            _write_paper_version(thread / "paper.1", "First closing.")
            _write_paper_version(thread / "paper.2", "Revised closing.")
            _write_placement_review(
                thread / "paper.2.review", {"NUMBERED": "paper.2/paper.tex:L2-L3"}
            )
            update_latest_symlinks(thread, "paper")
            self.assertTrue((thread / "paper.latest").samefile(thread / "paper.2"))
            args = ["versions", td, "paper", "--from", "1", "--lint", "none", "--no-serve"]
            for destination in (["--to", "2"], []):
                with self.subTest(destination=destination):
                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main([*args, *destination])
                    self.assertEqual(rc, 0)
                    page = buf.getvalue()
                    row = _row(_page_regions(page)["pane_right"], 2)
                    for note in ("SCORE-NUMBERED", "FINDING-NUMBERED"):
                        self.assertEqual(page.count(note), 1)
                        self.assertIn(note, row)

    def test_every_note_is_shown_once_and_only_the_body_anchor_is_inline(
        self,
    ) -> None:
        with TemporaryDirectory() as td:
            page = self._render(td, review_on="paper.2")
        regions = _page_regions(page)

        # Scored dimensions and findings follow the same rule.
        for kind in ("SCORE", "FINDING"):
            for marker in _SPANS:
                note = f"{kind}-{marker}"
                with self.subTest(note=note):
                    self.assertEqual(page.count(note), 1, "visible exactly once")
                    if marker == "BODY-L3":
                        self.assertIn(note, _row(regions["pane_right"], 3))
                    else:
                        self.assertIn(note, regions["rail_after"])

        # Nothing sits beside the include directive, or anywhere on the
        # side that was not reviewed.
        self.assertNotIn('class="notes"', _row(regions["pane_right"], 2))
        self.assertNotIn('class="notes"', regions["pane_left"])
        self.assertNotIn("Document-level notes (before)", page)

        # A note that is not inline keeps its original evidence span --
        # once for the scored dimension, once for the finding.
        for marker, span in _SPANS.items():
            if marker != "BODY-L3":
                with self.subTest(span=span):
                    self.assertEqual(regions["rail_after"].count(span), 2)

    def test_notes_stay_on_the_side_of_the_reviewed_version(self) -> None:
        with TemporaryDirectory() as td:
            page = self._render(td, review_on="paper.1")
        regions = _page_regions(page)

        for kind in ("SCORE", "FINDING"):
            for marker in _SPANS:
                note = f"{kind}-{marker}"
                with self.subTest(note=note):
                    self.assertEqual(page.count(note), 1, "visible exactly once")
                    if marker == "BODY-L3":
                        self.assertIn(note, _row(regions["pane_left"], 3))
                    else:
                        self.assertIn(note, regions["rail_before"])

        self.assertNotIn('class="notes"', regions["pane_right"])
        self.assertNotIn("Document-level notes (after)", page)


def _write_review(critic_dir: Path, version_dir: str) -> None:
    critic_dir.mkdir(parents=True, exist_ok=True)
    (critic_dir / "_review.json").write_text(
        json.dumps(
            {
                "schema_version": "1",
                "kind": "judgment",
                "version_dir": version_dir,
                "critic_id": "diff-test",
                "scores": [
                    {
                        "dimension": "9_rhetorical_economy",
                        "score": 6,
                        "max": 7,
                        "evidence_span": "acme.md:L1",
                        "justification": f"Reviewed {version_dir}.",
                    }
                ],
                "findings": [],
            }
        ),
        encoding="utf-8",
    )


def _make_thread(thread_dir: Path, revisions: int, reviewed: tuple) -> None:
    for n in range(1, revisions + 1):
        version_dir = thread_dir / f"acme.{n}"
        version_dir.mkdir()
        (version_dir / "acme.md").write_text(
            f"Revision {n} opening line.\nSecond line.\n", encoding="utf-8"
        )
        if n in reviewed:
            _write_review(thread_dir / f"acme.{n}.review", f"acme.{n}")


def _render_versions(thread_dir: Path, *extra: str) -> str:
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = cli.main(
            ["versions", str(thread_dir), "acme", "--no-serve", "--lint", "none", *extra]
        )
    assert rc == 0
    return buf.getvalue()


def _note(version_dir: str) -> str:
    return f" 9_rhetorical_economy: 6/7 -- Reviewed {version_dir}."


def _pane_notes(html: str) -> dict:
    """Map each pane (``left``/``right``) to the review notes rendered in it."""

    regions = _page_regions(html)
    return {
        side: _PANE_NOTE_RE.findall(regions[f"pane_{side}"])
        for side in ("left", "right")
    }


class TestCliVersionsModeReviewSelection(unittest.TestCase):
    """A pane shows the review of the revision it displays, however that
    revision was selected (#1645)."""

    def test_review_alias_behind_body_symlink_is_not_shown(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            _make_thread(thread_dir, revisions=3, reviewed=(1, 2))
            os.symlink("acme.3", thread_dir / "acme.latest")
            os.symlink("acme.2.review", thread_dir / "acme.latest.review")

            default = _pane_notes(_render_versions(thread_dir))
            explicit = _pane_notes(_render_versions(thread_dir, "--to", "3"))

            self.assertEqual(default, {"left": [_note("acme.2")], "right": []})
            self.assertEqual(default, explicit)

    def test_pinned_body_symlink_shows_its_own_review(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            _make_thread(thread_dir, revisions=3, reviewed=(2,))
            os.symlink("acme.2", thread_dir / "acme.latest")

            default = _pane_notes(_render_versions(thread_dir))
            explicit = _pane_notes(_render_versions(thread_dir, "--to", "2"))

            self.assertEqual(default, {"left": [], "right": [_note("acme.2")]})
            self.assertEqual(default, explicit)

    def test_advancing_body_symlink_keeps_body_and_review_on_same_revision(self) -> None:
        from unittest import mock

        from anvil.lib.latest_resolution import update_latest_symlinks

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            _make_thread(thread_dir, revisions=2, reviewed=(2,))
            update_latest_symlinks(thread_dir, "acme")
            new_version = thread_dir / "acme.3"
            read_text = cli._read_text

            def publish_before_read(path: Path) -> str:
                if not new_version.exists():
                    new_version.mkdir()
                    (new_version / "acme.md").write_text(
                        "Revision 3 opening line.\nSecond line.\n", encoding="utf-8"
                    )
                    update_latest_symlinks(thread_dir, "acme")
                return read_text(path)

            with mock.patch.object(cli, "_read_text", side_effect=publish_before_read):
                html = _render_versions(thread_dir)

            self.assertEqual((thread_dir / "acme.latest").resolve(), new_version.resolve())
            self.assertEqual(_pane_notes(html), {"left": [], "right": [_note("acme.2")]})
            right_row = _row(_page_regions(html)["pane_right"], 1)
            right_text = re.sub(r"<[^>]+>", "", right_row)
            self.assertIn("Revision 2 opening line.", right_text)
            self.assertNotIn("Revision 3 opening line.", right_text)

    def test_real_latest_directory_keeps_discovery_beside_it(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            _make_thread(thread_dir, revisions=2, reviewed=())
            latest = thread_dir / "acme.latest"
            latest.mkdir()
            (latest / "acme.md").write_text("Pinned opening line.\n", encoding="utf-8")
            _write_review(thread_dir / "acme.latest.review", "acme.latest")

            notes = _pane_notes(_render_versions(thread_dir))

            self.assertEqual(notes, {"left": [], "right": [_note("acme.latest")]})


class TestCliDeslopMode(unittest.TestCase):
    def test_deslop_mode_happy_path(self) -> None:
        with TemporaryDirectory() as td:
            origin = Path(td) / "site-copy.md"
            origin.write_text("We delve into the details.\n", encoding="utf-8")

            thread_dir = Path(td) / "scratch"
            emit_dir = thread_dir / "emit"
            emit_dir.mkdir(parents=True)
            (emit_dir / "cleaned.txt").write_text(
                "We explain the details.\n", encoding="utf-8"
            )
            (emit_dir / "rationale.md").write_text(
                "# Deslop rationale\n\n- Replaced 'delve' with a plain verb.\n",
                encoding="utf-8",
            )

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = cli.main(
                    [
                        "deslop",
                        str(thread_dir),
                        "--origin",
                        str(origin),
                        "--no-serve",
                        "--lint",
                        "none",
                    ]
                )
            self.assertEqual(rc, 0)
            out = buf.getvalue()
            self.assertIn("explain", out)
            self.assertIn("Replaced", out)


class TestCliAgentNonBlockingGuard(unittest.TestCase):
    def test_antigravity_agent_defaults_to_non_blocking_temp_file(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            left.write_text("Old sentence.\n", encoding="utf-8")
            right.write_text("New sentence.\n", encoding="utf-8")

            buf = io.StringIO()
            buf.isatty = lambda: True
            with mock.patch.dict(os.environ, {"ANTIGRAVITY_AGENT": "1"}, clear=False):
                with mock.patch("http.server.HTTPServer.serve_forever") as mock_serve:
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(
                            ["files", str(left), str(right), "--lint", "none"]
                        )
            self.assertEqual(rc, 0)
            mock_serve.assert_not_called()
            out = buf.getvalue().strip()
            self.assertTrue(out.startswith("wrote "), f"expected wrote <path>, got {out!r}")
            written_path = Path(out.removeprefix("wrote ").strip())
            try:
                self.assertTrue(written_path.is_file())
                self.assertEqual(written_path.stat().st_mode & 0o077, 0)
                self.assertIn("<!DOCTYPE html>", written_path.read_text(encoding="utf-8"))
            finally:
                written_path.unlink(missing_ok=True)

    def test_antigravity_agent_with_explicit_out_writes_out_and_exits(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            out_path = Path(td) / "diff.html"
            left.write_text("Old.\n", encoding="utf-8")
            right.write_text("New.\n", encoding="utf-8")

            buf = io.StringIO()
            with mock.patch.dict(os.environ, {"ANTIGRAVITY_AGENT": "1"}, clear=False):
                with mock.patch("http.server.HTTPServer.serve_forever") as mock_serve:
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(
                            [
                                "files",
                                str(left),
                                str(right),
                                "--out",
                                str(out_path),
                                "--lint",
                                "none",
                            ]
                        )
            self.assertEqual(rc, 0)
            mock_serve.assert_not_called()
            self.assertTrue(out_path.is_file())
            self.assertIn(str(out_path), buf.getvalue())

    def test_serve_flag_overrides_antigravity_agent_guard(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            left.write_text("Old.\n", encoding="utf-8")
            right.write_text("New.\n", encoding="utf-8")

            buf = io.StringIO()
            with mock.patch.dict(os.environ, {"ANTIGRAVITY_AGENT": "1"}, clear=False):
                with mock.patch(
                    "http.server.HTTPServer.serve_forever",
                    side_effect=KeyboardInterrupt,
                ) as mock_serve:
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(
                            ["files", str(left), str(right), "--serve", "--lint", "none"]
                        )
            self.assertEqual(rc, 0)
            mock_serve.assert_called_once()

    def test_unset_antigravity_agent_with_redirected_stdout_writes_file(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            doc = Path(td) / "source.md"
            doc.write_text("Private draft.", encoding="utf-8")
            with (
                mock.patch.dict(os.environ, {"ANTIGRAVITY_AGENT": ""}),
                mock.patch("http.server.HTTPServer.serve_forever", side_effect=AssertionError),
                contextlib.redirect_stdout(io.StringIO()) as buf,
            ):
                self.assertEqual(cli.main(["files", str(doc), str(doc), "--lint", "none"]), 0)
            path = Path(buf.getvalue().strip().removeprefix("wrote "))
            try:
                self.assertIn("Private draft.", path.read_text(encoding="utf-8"))
            finally:
                path.unlink(missing_ok=True)

    def test_unset_antigravity_agent_serves_by_default_on_tty(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            left = Path(td) / "before.md"
            right = Path(td) / "after.md"
            left.write_text("Old.\n", encoding="utf-8")
            right.write_text("New.\n", encoding="utf-8")

            env_without_agy = {
                k: v for k, v in os.environ.items() if k != "ANTIGRAVITY_AGENT"
            }
            buf = io.StringIO()
            buf.isatty = lambda: True
            with mock.patch.dict(os.environ, env_without_agy, clear=True):
                with mock.patch(
                    "http.server.HTTPServer.serve_forever",
                    side_effect=KeyboardInterrupt,
                ) as mock_serve:
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(
                            ["files", str(left), str(right), "--lint", "none"]
                        )
            self.assertEqual(rc, 0)
            mock_serve.assert_called_once()

    def test_diff_docs_mention_non_blocking_and_is_daemon(self) -> None:
        skill_md = (_HERE.parent / "SKILL.md").read_text(encoding="utf-8")
        cmd_md = (_HERE.parent / "commands" / "diff.md").read_text(encoding="utf-8")
        for doc in (skill_md, cmd_md):
            self.assertIn("--no-serve", doc)
            self.assertIn("--serve", doc)
            self.assertIn("IsDaemon: true", doc)
            self.assertIn("ANTIGRAVITY_AGENT", doc)


def _write_tex(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class TestCliVersionsModeTexIncludes(unittest.TestCase):
    """A TeX revision is compared over its ``\\input`` tree (issue #1663)."""

    IDENTICAL = "identical — no differences"
    MASTER = (
        "\\documentclass{article}\n"
        "\\begin{document}\n"
        "\\input{sections/%s}\n"
        "\\end{document}\n"
    )

    @staticmethod
    def _results(word: str) -> str:
        return (
            "\\section{Results}\n"
            "This will delve into the topic.\n"
            f"The result is {word}.\n"
        )

    def _versions(
        self,
        thread_dir: Path,
        words: tuple = ("provisional", "confirmed"),
        through: str = "results",
    ) -> None:
        """``acme.1`` and ``acme.2``: byte-identical masters whose ``\\input``
        reaches ``through``, and a results section carrying ``words[0]`` /
        ``words[1]``."""

        for n, word in enumerate(words, start=1):
            version_dir = thread_dir / f"acme.{n}"
            _write_tex(version_dir / "main.tex", self.MASTER % through)
            _write_tex(version_dir / "sections" / "results.tex", self._results(word))

    def test_advancing_version_symlink_keeps_tex_tree_and_review_together(self) -> None:
        from unittest import mock

        from anvil.lib.latest_resolution import update_latest_symlinks

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir, words=("provisional", "confirmed", "withdrawn"))
            os.symlink("acme.2", thread_dir / "acme.latest")
            _write_review(thread_dir / "acme.2.review", "acme.2")
            _write_review(thread_dir / "acme.3.review", "acme.3")
            overlay = cli._load_lib().overlay
            load_review = overlay.load_review_overlay

            def advance_before_tree_walk(version_dir: Path, body_file: Path):
                update_latest_symlinks(thread_dir, "acme", force=True)
                return load_review(version_dir, body_file)

            with mock.patch.object(
                overlay, "load_review_overlay", side_effect=advance_before_tree_walk
            ):
                page = _render_versions(thread_dir)

            self.assertEqual((thread_dir / "acme.latest").resolve(), thread_dir / "acme.3")
            self.assertIn("Reviewed acme.2.", page)
            self.assertNotIn("Reviewed acme.3.", page)
            block = self._file_block(page, "sections/results.tex")
            self.assertIn("<del>provisional.</del>", block)
            self.assertIn("<ins>confirmed.</ins>", block)
            self.assertNotIn("withdrawn", page)

    def _page(
        self, thread_dir: Path, review_overlay: bool = False, lint: str = "none"
    ) -> str:
        """The page ``versions --from 1 --to 2 --no-serve`` prints."""

        argv = [
            "versions",
            str(thread_dir),
            "acme",
            "--from",
            "1",
            "--to",
            "2",
            "--no-serve",
            "--lint",
            lint,
        ]
        if not review_overlay:
            argv.append("--no-review-overlay")
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = cli.main(argv)
        self.assertEqual(rc, 0)
        return buf.getvalue()

    def _file_block(self, page: str, path: str) -> str:
        """The ``<main>`` block the page gives the file at ``path``."""

        start = page.index(f'<h2 class="file">{path}<span')
        return page[start : page.index("</main>", start)]

    def test_swapped_section_symlinks_are_paired_by_include_path(self) -> None:
        """The backing files never change; which one each section shows does."""

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            swaps = (("control", "treated"), ("treated", "control"))
            for n, targets in enumerate(swaps, start=1):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(
                    version_dir / "main.tex",
                    "\\input{sections/primary}\n\\input{sections/secondary}\n",
                )
                _write_tex(version_dir / "variants" / "control.tex", "No response.\n")
                _write_tex(
                    version_dir / "variants" / "treated.tex", "Strong response.\n"
                )
                (version_dir / "sections").mkdir()
                for name, target in zip(("primary", "secondary"), targets):
                    os.symlink(
                        f"../variants/{target}.tex",
                        version_dir / "sections" / f"{name}.tex",
                    )
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        primary = self._file_block(page, "sections/primary.tex")
        self.assertIn("<del>No</del>", primary)
        self.assertIn("<ins>Strong</ins>", primary)
        secondary = self._file_block(page, "sections/secondary.tex")
        self.assertIn("<del>Strong</del>", secondary)
        self.assertIn("<ins>No</ins>", secondary)

    def test_include_through_a_directory_symlink_and_dotdot_is_compared(
        self,
    ) -> None:
        """``tables/../results`` is not ``results`` when ``tables`` is a link."""

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            for n, word in enumerate(("provisional", "confirmed"), start=1):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(
                    version_dir / "main.tex",
                    "\\input{results}\n\\input{tables/../results}\n",
                )
                _write_tex(version_dir / "results.tex", "Same.\n")
                _write_tex(version_dir / "archive" / "results.tex", f"{word}.\n")
                (version_dir / "archive" / "tables").mkdir()
                os.symlink("archive/tables", version_dir / "tables")
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        block = self._file_block(page, "tables/../results.tex")
        self.assertRegex(block, r"<del>[^<]*provisional")
        self.assertRegex(block, r"<ins>[^<]*confirmed")

    def test_job_relative_include_stays_paired_when_directory_becomes_link(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            for n in (1, 2):
                version = thread / f"acme.{n}"
                _write_tex(version / "main.tex", "\\input{sections/tables/../results}\n")
                _write_tex(version / "sections/results.tex", "Same results.\n")
            (thread / "acme.1/sections/tables").mkdir()
            (thread / "acme.2/sections/data").mkdir()
            (thread / "acme.2/sections/tables").symlink_to("data", target_is_directory=True)
            page = self._page(thread)

        self.assertIn(f"{self.IDENTICAL} · 2 files compared", page)

    def test_swapped_section_directories_pair_their_children_by_include_path(
        self,
    ) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            swaps = (("control", "treated"), ("treated", "control"))
            for n, targets in enumerate(swaps, start=1):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(
                    version_dir / "main.tex",
                    "\\input{sections/primary/section}\n"
                    "\\input{sections/secondary/section}\n",
                )
                for variant, text in (
                    ("control", "No response.\n"),
                    ("treated", "Strong response.\n"),
                ):
                    directory = version_dir / "variants" / variant
                    _write_tex(directory / "section.tex", "\\input{results}\n")
                    _write_tex(directory / "results.tex", text)
                (version_dir / "sections").mkdir()
                for name, target in zip(("primary", "secondary"), targets):
                    os.symlink(
                        f"../variants/{target}", version_dir / "sections" / name
                    )
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        primary = self._file_block(page, "sections/primary/results.tex")
        self.assertIn("<del>No</del>", primary)
        self.assertIn("<ins>Strong</ins>", primary)
        secondary = self._file_block(page, "sections/secondary/results.tex")
        self.assertIn("<del>Strong</del>", secondary)
        self.assertIn("<ins>No</ins>", secondary)

    def test_children_of_swapped_section_file_symlinks_are_compared(self) -> None:
        """No file exists beside the links, so the includer names the child."""

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            swaps = (("control", "treated"), ("treated", "control"))
            for n, targets in enumerate(swaps, start=1):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(
                    version_dir / "main.tex",
                    "\\input{sections/primary}\n\\input{sections/secondary}\n",
                )
                for variant, text in (
                    ("control", "No response.\n"),
                    ("treated", "Strong response.\n"),
                ):
                    directory = version_dir / "variants" / variant
                    _write_tex(directory / "section.tex", "\\input{results}\n")
                    _write_tex(directory / "results.tex", text)
                (version_dir / "sections").mkdir()
                for name, target in zip(("primary", "secondary"), targets):
                    os.symlink(
                        f"../variants/{target}/section.tex",
                        version_dir / "sections" / f"{name}.tex",
                    )
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        primary = self._file_block(page, "sections/primary.tex &gt; results.tex")
        self.assertIn("<del>No</del>", primary)
        self.assertIn("<ins>Strong</ins>", primary)

    def test_symlinked_master_reads_sections_from_the_version_dir(self) -> None:
        """TeX runs in the version dir, not beside the master's target."""

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            for n, word in enumerate(("provisional", "confirmed"), start=1):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(
                    version_dir / "template" / "master.tex",
                    "\\input{sections/results}\n",
                )
                _write_tex(
                    version_dir / "template" / "sections" / "results.tex",
                    "Example only.\n",
                )
                _write_tex(version_dir / "sections" / "results.tex", f"{word}.\n")
                os.symlink("template/master.tex", version_dir / "main.tex")
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        self.assertNotIn("Example only", page)
        block = self._file_block(page, "sections/results.tex")
        self.assertRegex(block, r"<del>[^<]*provisional")
        self.assertRegex(block, r"<ins>[^<]*confirmed")

    def test_unused_file_does_not_rename_a_linked_sections_child(self) -> None:
        """The pairing key comes from the include, not from what lies beside it."""

        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            for n in (1, 2):
                version_dir = thread_dir / f"acme.{n}"
                _write_tex(version_dir / "acme.tex", "\\input{sections/primary}\n")
                _write_tex(version_dir / "variants" / "primary.tex", "\\input{results}\n")
                _write_tex(version_dir / "variants" / "results.tex", "Same.\n")
                (version_dir / "sections").mkdir()
                os.symlink(
                    "../variants/primary.tex", version_dir / "sections" / "primary.tex"
                )
            os.symlink(
                "../variants/results.tex",
                thread_dir / "acme.2" / "sections" / "results.tex",
            )
            page = self._page(thread_dir)

        self.assertIn(self.IDENTICAL, page)
        self.assertIn("sections/results.tex", page)
        self.assertNotIn("primary.tex &gt; results.tex", page)

    def _linked_sections(self, version_dir: Path, links: dict[str, str]) -> None:
        _write_tex(
            version_dir / "acme.tex",
            "".join(f"\\input{{sections/{name}}}\n" for name in links),
        )
        words = {"control": "provisional", "treated": "confirmed"}
        for variant in dict.fromkeys(links.values()):
            directory = version_dir / "variants" / variant
            _write_tex(directory / "entry.tex", "\\input{results}\n")
            _write_tex(directory / "results.tex", f"{words[variant]}.\n")
        (version_dir / "sections").mkdir()
        for name, variant in links.items():
            os.symlink(
                f"../variants/{variant}/entry.tex",
                version_dir / "sections" / f"{name}.tex",
            )

    def test_retargeting_a_repeat_section_compares_its_child(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            self._linked_sections(
                thread / "acme.1",
                {"primary": "control", "secondary": "treated", "repeat": "control"},
            )
            self._linked_sections(
                thread / "acme.2",
                {"primary": "control", "secondary": "treated", "repeat": "treated"},
            )
            page = self._page(thread)

        self.assertNotIn(self.IDENTICAL, page)
        self.assertIn("7 files compared, 1 changed", page)
        repeat = self._file_block(page, "sections/repeat.tex &gt; results.tex")
        self.assertRegex(repeat, r"<del>[^<]*provisional")
        self.assertRegex(repeat, r"<ins>[^<]*confirmed")

    def test_new_linked_section_keeps_existing_child_paired(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            self._linked_sections(thread / "acme.1", {"primary": "control"})
            self._linked_sections(
                thread / "acme.2", {"primary": "control", "secondary": "treated"}
            )
            page = self._page(thread)

        self.assertIn("5 files compared, 3 changed", page)
        primary = self._file_block(page, "sections/primary.tex &gt; results.tex")
        self.assertIn('<span class="status">unchanged</span>', primary)
        secondary = self._file_block(page, "sections/secondary.tex &gt; results.tex")
        self.assertIn('<span class="status">added</span>', secondary)

    def test_unused_directory_link_does_not_rename_a_linked_sections_child(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            for n in (1, 2):
                version = thread / f"acme.{n}"
                _write_tex(version / "acme.tex", "\\input{sections/primary}\n")
                _write_tex(
                    version / "variants" / "primary.tex",
                    "\\input{tables/../results}\n",
                )
                _write_tex(version / "variants" / "results.tex", "Same.\n")
                (version / "variants" / "tables").mkdir()
                (version / "sections").mkdir()
                os.symlink("../variants/primary.tex", version / "sections/primary.tex")
            os.symlink("../variants/tables", thread / "acme.2/sections/tables")
            page = self._page(thread)

        self.assertIn(f"{self.IDENTICAL} · 3 files compared", page)
        self.assertIn("sections/results.tex", page)

    def test_child_relative_dotdot_through_a_reached_symlink_is_preserved(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            for n, word in enumerate(("provisional", "confirmed"), start=1):
                version = thread / f"acme.{n}"
                _write_tex(version / "acme.tex", "\\input{sections/primary}\n")
                _write_tex(
                    version / "variants" / "primary.tex",
                    "\\input{results}\n\\input{tables/../results}\n",
                )
                _write_tex(version / "variants" / "results.tex", "Same.\n")
                _write_tex(version / "archive" / "results.tex", f"{word}.\n")
                (version / "archive" / "tables").mkdir()
                (version / "sections").mkdir()
                os.symlink("../archive/tables", version / "variants" / "tables")
                os.symlink("../variants/primary.tex", version / "sections/primary.tex")
            page = self._page(thread)

        self.assertIn("4 files compared, 1 changed", page)
        results = self._file_block(page, "sections/tables/../results.tex")
        self.assertRegex(results, r"<del>[^<]*provisional")
        self.assertRegex(results, r"<ins>[^<]*confirmed")

    def test_retargeted_sections_keep_child_identity_when_dotdot_changes_meaning(
        self,
    ) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            for n, targets in enumerate(
                (("control", "treated"), ("treated", "control")), start=1
            ):
                version = thread / f"acme.{n}"
                _write_tex(
                    version / "acme.tex",
                    "\\input{sections/primary}\n\\input{sections/secondary}\n",
                )
                for variant in ("control", "treated"):
                    _write_tex(
                        version / "variants" / variant / "entry.tex",
                        "\\input{tables/../results}\n",
                    )
                _write_tex(version / "variants/control/results.tex", "provisional.\n")
                _write_tex(version / "archive/results.tex", "confirmed.\n")
                (version / "variants/control/tables").mkdir()
                (version / "archive/tables").mkdir()
                os.symlink("../../archive/tables", version / "variants/treated/tables")
                (version / "sections").mkdir()
                for name, target in zip(("primary", "secondary"), targets):
                    os.symlink(
                        f"../variants/{target}/entry.tex",
                        version / "sections" / f"{name}.tex",
                    )
            page = self._page(thread)

        self.assertIn("5 files compared, 2 changed", page)
        primary = self._file_block(page, "sections/primary.tex &gt; tables/../results.tex")
        self.assertRegex(primary, r"<del>[^<]*provisional")
        self.assertRegex(primary, r"<ins>[^<]*confirmed")

    def test_child_relative_cycle_does_not_repeat_the_master(self) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            for n in (1, 2):
                version = thread / f"acme.{n}"
                _write_tex(version / "acme.tex", "\\input{sections/primary}\n")
                _write_tex(version / "sections" / "primary.tex", "\\input{../acme}\n")
            page = self._page(thread)

        self.assertIn(f"{self.IDENTICAL} · 2 files compared", page)

    def test_edit_inside_an_included_section_is_shown(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir)
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        self.assertIn(
            '<h2 class="file">main.tex<span class="status">unchanged</span></h2>', page
        )
        self.assertIn(
            '<h2 class="file">sections/results.tex<span class="status">changed</span>'
            "</h2>",
            page,
        )
        results = self._file_block(page, "sections/results.tex")
        self.assertRegex(results, r"<del>[^<]*provisional")
        self.assertRegex(results, r"<ins>[^<]*confirmed")
        # Line numbers are local to the section: the edit is line 3 of
        # results.tex, not line 6 of a master-plus-section concatenation.
        self.assertIn('class="line changed" data-line="3"', results)

    def test_edit_behind_a_nested_include_is_shown(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir, through="experiments")
            for n in (1, 2):
                _write_tex(
                    thread_dir / f"acme.{n}" / "sections" / "experiments.tex",
                    "\\section{Experiments}\n\\input{sections/results}\n",
                )
            page = self._page(thread_dir)

        results = self._file_block(page, "sections/results.tex")
        self.assertRegex(results, r"<del>[^<]*provisional")
        self.assertRegex(results, r"<ins>[^<]*confirmed")
        self.assertIn(
            '<h2 class="file">sections/experiments.tex<span class="status">unchanged'
            '</span></h2>',
            page,
        )

    def test_legacy_encoded_single_file_papers_are_compared(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            for n, word in enumerate(("provisional", "confirmed"), start=1):
                master = thread_dir / f"acme.{n}" / "main.tex"
                master.parent.mkdir()
                body = "\\documentclass{article}\n" f"Café result is {word}.\n"
                master.write_bytes(body.encode("latin-1"))
            page = self._page(thread_dir)

        self.assertRegex(page, r"<del>[^<]*provisional")
        self.assertRegex(page, r"<ins>[^<]*confirmed")
        self.assertIn("Caf\ufffd", page)
        self.assertNotIn('class="file"', page)

    def test_legacy_encoded_section_does_not_hide_another_sections_edit(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir)
            for n in (1, 2):
                version = thread_dir / f"acme.{n}"
                _write_tex(
                    version / "main.tex",
                    (self.MASTER % "results").replace(
                        "\\end{document}",
                        "\\input{sections/legacy}\n\\end{document}",
                    ),
                )
                (version / "sections" / "legacy.tex").write_bytes(b"caf\xe9\n")
            page = self._page(thread_dir)

        results = self._file_block(page, "sections/results.tex")
        self.assertRegex(results, r"<del>[^<]*provisional")
        self.assertRegex(results, r"<ins>[^<]*confirmed")
        legacy = self._file_block(page, "sections/legacy.tex")
        self.assertIn("caf\ufffd", legacy)
        self.assertIn('<span class="status">unchanged</span>', legacy)

    def test_tex_file_outside_the_include_tree_is_ignored(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir, words=("alike", "alike"))
            drafts = ((1, "ZZORPHANED old draft.\n"), (2, "ZZORPHANED new draft.\n"))
            for n, draft in drafts:
                _write_tex(thread_dir / f"acme.{n}" / "sections" / "unused.tex", draft)
            page = self._page(thread_dir)

        self.assertIn(self.IDENTICAL, page)
        self.assertNotIn("ZZORPHANED", page)
        self.assertNotIn("unused.tex", page)

    def test_identical_single_file_papers_keep_the_identical_verdict(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            for n in (1, 2):
                _write_tex(
                    thread_dir / f"acme.{n}" / "main.tex",
                    "\\documentclass{article}\nSame paper.\n",
                )
            page = self._page(thread_dir)

        self.assertIn(self.IDENTICAL, page)
        self.assertNotIn('class="file"', page)

    def test_unresolved_include_is_reported_on_its_side(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir, words=("alike", "alike"))
            (thread_dir / "acme.1" / "sections" / "results.tex").unlink()
            page = self._page(thread_dir)

        self.assertNotIn(self.IDENTICAL, page)
        self.assertIn("comparison incomplete", page)
        self.assertNotIn("Sources not compared (after)", page)
        before = page.split("Sources not compared (before)")[1].split("</div>")[0]
        self.assertIn("sections/results", before)
        self.assertIn("main.tex", before)

    def test_inaccessible_include_reports_its_site_and_compares_readable_sections(self) -> None:
        from unittest import mock

        with TemporaryDirectory() as td:
            thread = Path(td)
            self._versions(thread)
            for n in (1, 2):
                version = thread / f"acme.{n}"
                _write_tex(
                    version / "main.tex",
                    "\\input{private/detail}\n\\input{sections/results}\n",
                )
                _write_tex(version / "private/detail.tex", "Other detail.\n")
            child = thread / "acme.1/private/detail.tex"
            for method in ("stat", "open"):
                original = getattr(Path, method)

                def deny_child(path, *args, **kwargs):
                    if path == child:
                        raise PermissionError(str(child))
                    return original(path, *args, **kwargs)

                with self.subTest(method=method), mock.patch.object(Path, method, deny_child):
                    page = self._page(thread)
                    before = page.split("Sources not compared (before)")[1].split("</div>")[0]
                    self.assertIn("private/detail — included from main.tex", before)
                    self.assertNotIn("Sources not compared (after)", page)
                    self.assertIn("comparison incomplete", page)
                    block = self._file_block(page, "sections/results.tex")
                    self.assertIn("<del>provisional.</del>", block)
                    self.assertIn("<ins>confirmed.</ins>", block)

    def test_section_only_the_newer_version_reaches_is_marked_added(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir, words=("alike", "alike"))
            newer = thread_dir / "acme.2"
            _write_tex(newer / "main.tex", self.MASTER % "discussion")
            _write_tex(newer / "sections" / "discussion.tex", "A new discussion.\n")
            page = self._page(thread_dir)

        added = self._file_block(page, "sections/discussion.tex")
        self.assertIn('<span class="status">added</span>', added)
        left_pane, right_pane = added.split('pane-left">')[1].split('pane-right">')
        self.assertIn("not present on this side", left_pane)
        self.assertRegex(right_pane, r"<ins>[^<]*discussion")
        self.assertIn(
            '<h2 class="file">sections/results.tex<span class="status">removed</span>'
            "</h2>",
            page,
        )
        self.assertNotIn(self.IDENTICAL, page)

    def _versions_with_appendix(
        self, thread_dir: Path, words: tuple = ("provisional", "confirmed")
    ) -> None:
        """``acme.1`` and ``acme.2``: each master includes an identical
        background section, the results section and an identical appendix."""

        for n, word in enumerate(words, start=1):
            version_dir = thread_dir / f"acme.{n}"
            _write_tex(
                version_dir / "main.tex",
                "\\documentclass{article}\n"
                "\\begin{document}\n"
                "\\input{sections/background}\n"
                "\\input{sections/results}\n"
                "\\input{sections/appendix}\n"
                "\\end{document}\n",
            )
            _write_tex(version_dir / "sections/background.tex", "Background.\n")
            _write_tex(version_dir / "sections/results.tex", self._results(word))
            _write_tex(version_dir / "sections/appendix.tex", "Extra data.\n")

    def _page_without(self, thread_dir: Path, child: Path, method: str) -> str:
        """The page rendered while ``Path.<method>`` refuses ``child``."""
        from unittest import mock

        original = getattr(Path, method)

        def deny_child(path, *args, **kwargs):
            if path == child:
                raise PermissionError(str(child))
            return original(path, *args, **kwargs)

        with mock.patch.object(Path, method, deny_child):
            return self._page(thread_dir)

    def test_unreadable_section_is_unavailable_on_its_side(self) -> None:
        """Both versions include the appendix, so it is neither added nor
        removed; only the results edit counts as a change."""
        with TemporaryDirectory() as td:
            thread = Path(td)
            self._versions_with_appendix(thread)
            for n, side in ((1, "before"), (2, "after")):
                child = thread / f"acme.{n}" / "sections" / "appendix.tex"
                for method in ("stat", "open"):
                    with self.subTest(side=side, method=method):
                        page = self._page_without(thread, child, method)
                        appendix = self._file_block(page, "sections/appendix.tex")
                        self.assertIn(
                            f'<span class="status">unavailable {side}</span>', appendix
                        )
                        left_pane, right_pane = appendix.split('pane-left">')[1].split(
                            'pane-right">'
                        )
                        panes = {"before": left_pane, "after": right_pane}
                        other = "after" if side == "before" else "before"
                        unread, read = panes[side], panes[other]
                        self.assertIn("could not be read on this side", unread)
                        self.assertNotIn("Extra data", unread)
                        self.assertIn("Extra data", read)
                        self.assertNotIn("<ins>", read)
                        self.assertNotIn("<del>", read)
                        self.assertNotIn("not present on this side", page)
                        self.assertIn(f"Sources not compared ({side})", page)
                        self.assertNotIn(f"Sources not compared ({other})", page)
                        self.assertIn(
                            "3 files compared, 1 changed, 1 unavailable"
                            " — comparison incomplete",
                            page,
                        )
                        self.assertNotIn(self.IDENTICAL, page)
                        results = self._file_block(page, "sections/results.tex")
                        self.assertIn("<del>provisional.</del>", results)
                        self.assertIn("<ins>confirmed.</ins>", results)

    def test_unreadable_section_keeps_an_otherwise_identical_comparison_incomplete(
        self,
    ) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            self._versions_with_appendix(thread, words=("alike", "alike"))
            child = thread / "acme.1" / "sections" / "appendix.tex"
            page = self._page_without(thread, child, "open")

        self.assertNotIn("<del>", page)
        self.assertIn(
            "no differences in the files that could be compared"
            " · 3 files compared, 1 unavailable — comparison incomplete",
            page,
        )
        self.assertIn(
            '<h2 class="file">sections/appendix.tex'
            '<span class="status">unavailable before</span></h2>',
            page,
        )

    def test_one_sided_sections_beside_an_unreadable_one_are_added_and_removed(
        self,
    ) -> None:
        with TemporaryDirectory() as td:
            thread = Path(td)
            self._versions_with_appendix(thread)
            for n, name in ((1, "retired"), (2, "fresh")):
                version = thread / f"acme.{n}"
                _write_tex(
                    version / "main.tex",
                    (self.MASTER % name).replace(
                        "\\end{document}", "\\input{sections/appendix}\n\\end{document}"
                    ),
                )
                _write_tex(version / "sections" / f"{name}.tex", f"{name.title()}.\n")
            child = thread / "acme.1" / "sections" / "appendix.tex"
            page = self._page_without(thread, child, "open")

        retired = self._file_block(page, "sections/retired.tex")
        self.assertIn('<span class="status">removed</span>', retired)
        self.assertRegex(retired.split('pane-left">')[1], r"<del>[^<]*Retired")
        fresh = self._file_block(page, "sections/fresh.tex")
        self.assertIn('<span class="status">added</span>', fresh)
        self.assertRegex(fresh.split('pane-right">')[1], r"<ins>[^<]*Fresh")
        self.assertIn(
            '<span class="status">unavailable before</span>',
            self._file_block(page, "sections/appendix.tex"),
        )
        self.assertIn(
            "3 files compared, 3 changed, 1 unavailable — comparison incomplete", page
        )

    def test_review_notes_still_render_for_a_tex_comparison(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir)
            review_dir = thread_dir / "acme.2.review"
            review_dir.mkdir()
            (review_dir / "_review.json").write_text(
                json.dumps(
                    {
                        "schema_version": "1",
                        "kind": "judgment",
                        "version_dir": "acme.2",
                        "critic_id": "diff-test",
                        "scores": [
                            {
                                "dimension": "9_rhetorical_economy",
                                "score": 6,
                                "max": 7,
                                "evidence_span": "main.tex:L2",
                                "justification": "Tightened.",
                            }
                        ],
                        "findings": [],
                    }
                ),
                encoding="utf-8",
            )
            page = self._page(thread_dir, review_overlay=True)

        right_pane = self._file_block(page, "main.tex").split('pane-right">')[1]
        row = right_pane[right_pane.index('<div class="line" data-line="2">') :]
        self.assertIn("Tightened.", row[: row.index("</div>")])
        self.assertNotIn("Tightened.", self._file_block(page, "sections/results.tex"))

    def test_lint_runs_over_each_compared_section(self) -> None:
        with TemporaryDirectory() as td:
            thread_dir = Path(td)
            self._versions(thread_dir)
            page = self._page(thread_dir, lint="right")

        results = self._file_block(page, "sections/results.tex")
        left_pane, right_pane = results.split('pane-left">')[1].split('pane-right">')
        self.assertIn("rhetoric_lint", right_pane)
        self.assertNotIn("rhetoric_lint", left_pane)
        self.assertNotIn("rhetoric_lint", self._file_block(page, "main.tex"))


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
