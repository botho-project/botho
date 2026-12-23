#!/usr/bin/env python3
"""Runnable CLI entry point for `anvil:diff` (issue #925).

``commands/diff.md`` documents the flow as "one library call per mode" --
but per the ``project-share`` precedent (issue #755), there is no
runnable path to a skill-local ``lib/`` package short of a script that
does its own ``importlib`` bootstrap: the package needs the repo root on
``sys.path`` before ``anvil.lib.skill_lib_loader`` (itself under
``anvil.lib``) is importable, and this skill's ``lib/`` modules use
relative imports (``from .sources import ...``) so they must be loaded as
a package, not as loose modules.

Runnable as::

    python3 .anvil/anvil/skills/diff/lib/cli.py versions <thread-dir> <slug>
    python3 .anvil/anvil/skills/diff/lib/cli.py deslop <thread-dir> --origin <path>
    python3 .anvil/anvil/skills/diff/lib/cli.py files <left> <right>

(from a consumer install; from the anvil source repo the path is
``anvil/skills/diff/lib/cli.py``).

Inputs are read-only in all three modes. Non-interactive runs report an
output path, using a private temporary HTML file when ``--out`` is omitted.
Explicit ``--no-serve`` without ``--out`` streams HTML to stdout. An
``--out`` that names an input of the selected mode -- or a path inside a
version dir of the compared thread or one of its critic siblings,
selected or not -- is refused with exit 1 before anything is written
(issues #1628, #1694).

``versions`` on a TeX thread compares each version's whole ``\\input``/
``\\include`` tree, file by file, not just the two masters (issue #1663):
a revision made inside an included section is shown where it was made.
"""

from __future__ import annotations

import argparse
import os
import sys
import tempfile
from pathlib import Path
from types import ModuleType
from typing import Optional

_PACKAGE_NAME = "diff_lib"
# Dependency-safe load order: sources and overlay have no intra-package
# dependency on each other; server has none either. Listed in the order
# a reader would want them introduced.
_MODULES = ["sources", "overlay", "server"]


def _bootstrap_sys_path() -> None:
    """Make ``import anvil`` resolvable when run as a bare script.

    Byte-identical, intentionally duplicated copy of the algorithm in
    ``anvil.lib.skill_lib_loader.bootstrap_sys_path`` — a bootstrap that
    makes ``anvil`` importable can't itself import from ``anvil`` yet, so
    this can't just delegate to it (issue #1100). See that function's
    docstring for the full layout-resolution explanation, and
    ``tests/lib/test_bootstrap_sys_path_consistency.py`` for the check
    that keeps this copy honest.
    """

    here = Path(__file__).resolve()
    for ancestor in here.parents:
        if (ancestor / "anvil" / "__init__.py").is_file():
            if str(ancestor) not in sys.path:
                sys.path.insert(0, str(ancestor))
            return


def _load_lib() -> ModuleType:
    """Load this skill's ``lib/`` package and return it (with submodules
    bound as attributes: ``.sources``, ``.overlay``, ``.server``)."""

    _bootstrap_sys_path()
    from anvil.lib.skill_lib_loader import load_skill_lib

    lib_dir = Path(__file__).resolve().parent
    ns = load_skill_lib("diff", lib_dir, _MODULES, package_name=_PACKAGE_NAME)
    return ns


FRAMEWORK_IMPORT_REMEDIATION = (
    "diff cli: could not import the anvil framework (anvil.lib.*). In a "
    "consumer install, run `uv sync --project .anvil` once, then "
    "re-invoke as `uv run --project .anvil python "
    ".anvil/anvil/skills/diff/lib/cli.py <mode> ...`."
)


def _read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


def _add_common_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--left-label", default=None, help="Override the left-pane label."
    )
    parser.add_argument(
        "--right-label", default=None, help="Override the right-pane label."
    )
    parser.add_argument(
        "--lint",
        choices=["left", "right", "both", "none"],
        default="right",
        help=(
            "Which side(s) to run the deterministic rhetoric lint over "
            "and overlay inline (default: right -- the newer/revised "
            "side, the natural target for polishing)."
        ),
    )
    parser.add_argument(
        "--port",
        type=int,
        default=0,
        help="TCP port to bind (default: 0, an OS-assigned ephemeral port).",
    )
    serve_group = parser.add_mutually_exclusive_group()
    serve_group.add_argument(
        "--no-serve",
        action="store_true",
        help=(
            "Do not start the localhost server; print the rendered HTML "
            "to stdout instead (or write it via --out)."
        ),
    )
    serve_group.add_argument(
        "--serve",
        action="store_true",
        help=(
            "Start the localhost server even when ANTIGRAVITY_AGENT is set "
            "or stdout is redirected."
        ),
    )
    parser.add_argument(
        "--out",
        default=None,
        help=(
            "Also write the rendered HTML to this path. This is the ONLY "
            "path anvil:diff ever writes to -- an operator-chosen new "
            "output location, never an input path: a path that is one "
            "of this run's inputs (a compared file, the deslop rationale) "
            "or inside a version dir of the compared thread or one of "
            "its critic siblings, selected or not, is refused with exit "
            "1 and nothing is written."
        ),
    )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="cli.py",
        description=(
            "Local, read-only, word-level side-by-side prose diff viewer. "
            "See commands/diff.md for the full procedure."
        ),
    )
    sub = parser.add_subparsers(dest="mode", required=True)

    p_versions = sub.add_parser(
        "versions",
        help="Diff two {slug}.{N} version dirs under thread_dir.",
    )
    p_versions.add_argument(
        "thread_dir", help="Portfolio directory containing {slug}.{N}/ dirs."
    )
    p_versions.add_argument("slug", help="Thread slug, e.g. 'acme-seed'.")
    p_versions.add_argument(
        "--from",
        dest="from_n",
        type=int,
        default=None,
        help="Older version N (default: the version just before --to).",
    )
    p_versions.add_argument(
        "--to",
        dest="to_n",
        type=int,
        default=None,
        help="Newer version N (default: the .latest-resolved version).",
    )
    p_versions.add_argument(
        "--no-review-overlay",
        action="store_true",
        help="Skip the .review/ sidecar overlay even when present.",
    )
    _add_common_args(p_versions)

    p_deslop = sub.add_parser(
        "deslop",
        help="Diff a deslop origin file against its emit/cleaned.txt.",
    )
    p_deslop.add_argument(
        "thread_dir", help="Deslop scratch thread dir (contains emit/)."
    )
    p_deslop.add_argument(
        "--origin", required=True, help="Path to the original source file."
    )
    _add_common_args(p_deslop)

    p_files = sub.add_parser("files", help="Diff two arbitrary files.")
    p_files.add_argument("left", help="Path to the 'before' file.")
    p_files.add_argument("right", help="Path to the 'after' file.")
    _add_common_args(p_files)

    return parser


def _rationale_notes(rationale_path: Optional[Path]) -> list:
    """Deslop rationale.md -> a flat list of unanchored OverlayNote.

    ``emit()`` writes rationale as a plain bullet list with no per-hunk
    anchor (see ``anvil/skills/deslop/lib/orchestrate.py::emit``), so
    these render as document-level notes rather than line-anchored ones
    -- an honest reflection of what the underlying data carries.
    """

    from anvil.lib.prose_diff import OverlayNote

    if rationale_path is None:
        return []
    notes = []
    for line in rationale_path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("- "):
            notes.append(
                OverlayNote(
                    line=None,
                    severity="info",
                    message=stripped[2:].strip(),
                    source="deslop:rationale",
                )
            )
    return notes


def main(argv: Optional[list] = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    try:
        lib = _load_lib()
    except ImportError:
        print(FRAMEWORK_IMPORT_REMEDIATION, file=sys.stderr)
        return 1

    from anvil.lib.prose_diff import (
        FileDiff,
        diff_prose,
        render_files_html,
        single_sided_prose,
    )

    sources = lib.sources
    overlay = lib.overlay
    server = lib.server

    left_overlay: list = []
    right_overlay: list = []
    rationale_notes: list = []
    # Every path --out must not land on, collected per mode (issue #1628).
    protected: list = []
    pairs: list = []
    unread: tuple = ((), ())

    try:
        if args.mode == "versions":
            thread_dir = Path(args.thread_dir)
            from_path, to_path = sources.resolve_version_pair(
                thread_dir, args.slug, from_n=args.from_n, to_n=args.to_n
            )
            left_version = sources.resolve_version_dir(from_path)
            right_version = sources.resolve_version_dir(to_path)
            left_file = sources.resolve_body_file(left_version, args.slug)
            right_file = sources.resolve_body_file(right_version, args.slug)
            if left_file is None:
                raise sources.VersionPairError(
                    f"could not find a body file inside {from_path}"
                )
            if right_file is None:
                raise sources.VersionPairError(
                    f"could not find a body file inside {to_path}"
                )
            left_label = args.left_label or from_path.name
            right_label = args.right_label or to_path.name
            if args.out:
                # Name bodies first so a refusal identifies the file,
                # including a symlink to a body outside the version tree.
                protected += [
                    sources.ProtectedInput(left_file, "left body file"),
                    sources.ProtectedInput(right_file, "right body file"),
                ]
                protected += sources.version_dir_inputs(from_path, resolved_dir=left_version)
                protected += sources.version_dir_inputs(to_path, resolved_dir=right_version)
                protected += sources.thread_version_inputs(thread_dir, args.slug)

        elif args.mode == "deslop":
            thread_dir = Path(args.thread_dir)
            origin, cleaned, rationale = sources.resolve_deslop_pair(
                thread_dir, Path(args.origin)
            )
            left_file, right_file = origin, cleaned
            left_label = args.left_label or "origin"
            right_label = args.right_label or "cleaned"
            protected += sources.deslop_inputs(thread_dir, origin)

        else:  # files
            left_file, right_file = Path(args.left), Path(args.right)
            if not left_file.is_file():
                raise sources.VersionPairError(f"file not found: {left_file}")
            if not right_file.is_file():
                raise sources.VersionPairError(f"file not found: {right_file}")
            left_label = args.left_label or left_file.name
            right_label = args.right_label or right_file.name
            protected += [
                sources.ProtectedInput(left_file, "left input file"),
                sources.ProtectedInput(right_file, "right input file"),
            ]

        # Check the known inputs before reading TeX includes or overlays.
        if args.out:
            sources.check_output_path(Path(args.out), protected)

        if args.mode == "versions" and left_file.suffix == right_file.suffix == ".tex":
            left_tree = sources.resolve_tex_tree(left_version, left_file)
            right_tree = sources.resolve_tex_tree(right_version, right_file)
            if args.out:
                # Even a chapter the resolver couldn't read may be writable.
                includes = (
                    sources.ProtectedInput(section.file, "included TeX file")
                    for tree in (left_tree, right_tree)
                    for section in tree.sections + tree.unreached
                )
                sources.check_output_path(Path(args.out), includes)
            pairs = sources.pair_tex_trees(left_tree, right_tree)
            unread = (left_tree.unresolved, right_tree.unresolved)

    except (sources.VersionPairError, sources.OutputConflictError) as exc:
        print(f"diff cli: {exc}", file=sys.stderr)
        return 1
    except sources.OutputInspectionError as exc:
        print(f"diff cli: refusing to write --out {args.out}: {exc}", file=sys.stderr)
        return 1

    if args.mode == "versions" and not args.no_review_overlay:
        left_overlay += overlay.load_review_overlay(left_version, left_file)
        right_overlay += overlay.load_review_overlay(right_version, right_file)
    elif args.mode == "deslop":
        rationale_notes = _rationale_notes(rationale)

    if not pairs:
        pairs = [sources.FilePair(None, left_file, right_file)]

    sections = []
    for index, pair in enumerate(pairs):
        is_entry = index == 0
        pair_left_overlay = list(left_overlay) if is_entry else []
        pair_right_overlay = list(right_overlay) if is_entry else []
        left_text = _read_text(pair.left) if pair.left is not None else ""
        right_text = _read_text(pair.right) if pair.right is not None else ""
        if pair.left_unavailable or pair.right_unavailable:
            result = single_sided_prose(left_text or right_text)
        else:
            result = diff_prose(left_text, right_text)
        if args.lint in ("left", "both") and pair.left is not None:
            pair_left_overlay += overlay.load_rhetoric_lint_overlay(left_text)
        if args.lint in ("right", "both") and pair.right is not None:
            pair_right_overlay += overlay.load_rhetoric_lint_overlay(right_text)
        if is_entry:
            pair_right_overlay += rationale_notes
        sections.append(
            FileDiff(
                result=result,
                path=pair.path,
                left_present=pair.left is not None,
                right_present=pair.right is not None,
                left_unavailable=pair.left_unavailable,
                right_unavailable=pair.right_unavailable,
                left_overlay=pair_left_overlay or None,
                right_overlay=pair_right_overlay or None,
            )
        )

    page = render_files_html(
        sections,
        left_label=left_label,
        right_label=right_label,
        title=f"anvil:diff -- {left_label} vs {right_label}",
        left_unread=unread[0],
        right_unread=unread[1],
    )

    if args.out:
        Path(args.out).write_text(page, encoding="utf-8")
        print(f"wrote {args.out}")

    if args.no_serve:
        if not args.out:
            print(page)
        return 0

    agy_env = os.environ.get("ANTIGRAVITY_AGENT", "").strip()
    is_agy_agent = bool(agy_env) and agy_env.lower() not in ("0", "false")
    if not args.serve and (is_agy_agent or not sys.stdout.isatty()):
        if not args.out:
            with tempfile.NamedTemporaryFile(
                mode="w", encoding="utf-8", prefix="anvil-diff-", suffix=".html", delete=False
            ) as output:
                output.write(page)
            print(f"wrote {output.name}")
        return 0

    httpd = server.build_server(page, port=args.port)
    server.serve_until_interrupt(httpd)
    return 0


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())


__all__ = ["FRAMEWORK_IMPORT_REMEDIATION", "main"]
