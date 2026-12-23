r"""Recursive ``\input``/``\include`` resolver for multi-file LaTeX threads.

Issue #643: ``paper`` is the one anvil skill explicitly designed for
genuinely multi-file LaTeX documents — a master ``main.tex`` that
``\input{sections/...}``s many section files is a normal, expected
whitepaper shape. But the review/verify pipeline historically named only
the master file (``paper-review.md`` step 4 "load ``main.tex``", the
``source_paths`` list at step 4b, and ``evidence_check.py``'s single-file
body detection), so a reviewer that obeyed the literal instruction scored
a near-empty ~90-line shell against the /44 rubric and silently missed the
entire paper body.

There is (was) **no** ``\input``/``\include`` resolver anywhere in the
codebase — ``render_gate.py``'s ``source_paths`` is a caller-supplied path
list, not a walker (verified in the issue #643 curation). This module is
the missing primitive. It ships lib-scoped (not skill-local) because three
consumers exist on day one: (1) ``paper-review.md`` step 4's content read,
(2) step 4b's render-gate ``source_paths`` construction, and (3)
``evidence_check.py``'s quote-verification body (a reviewer that now reads
the full body but whose quote-verifier only checks ``main.tex`` would
otherwise emit false ``fabricated_evidence`` findings for legitimate quotes
drawn from ``\input``-ed children).

Resolver behavior (each verified explicitly in ``tests/lib/test_tex_includes.py``):

- Recognizes ``\input{path}`` and ``\include{path}`` (braced form) and the
  brace-less ``\input path`` form (whitespace-terminated).
- ``.tex`` extension defaulting: ``\input{sections/intro}`` resolves to
  ``sections/intro.tex``; ``\input{sections/intro.tex}`` (extension already
  present) is NOT doubled to ``sections/intro.tex.tex``.
- Nested ``\input``: a child that itself ``\input``s further files is
  walked recursively (depth-first, document order).
- Comment-awareness: an ``\input{...}`` after an unescaped ``%`` on the
  same line (a LaTeX comment) is NOT resolved — reuses the same
  comment-masking primitive precedent as ``numeric_consistency._mask_text``
  (``latex=True``): the ``(?<!\\)%[^\n]*`` rule.
- Missing target: an ``\input``/``\include`` whose file is absent on disk
  does NOT crash — it is surfaced as a ``missing`` entry (a dangling
  ``\input`` is itself useful reviewer signal: a broken document). The
  same holds for a child that cannot be read; ``unreached`` keeps each
  such include's name and key, so a comparison can still place the
  section it stands for.
- Cycle guard: two files ``\input``-ing each other (malformed but possible)
  do NOT infinite-loop — visited real paths are tracked.

Reading order and source lines (issue #1634)
---------------------------------------------

``ResolvedTex.body`` joins whole files end to end, master first. That is
enough to find a quote, but it is not the order a reader meets the text
in: master text that follows an ``\input`` lands ahead of the included
section, and a line number in the joined text names no file.
:func:`flatten_tex_inputs` is the walk for a check that depends on either.
It expands each ``\input``/``\include`` where it stands, under the same
rules as above, and maps character offsets back to source files and lines.
``numeric_consistency.py`` and ``pending_marker.py`` scan that text, so a
section file is compared against its neighbours and a finding cites
the file it is in.

The module is pure-stdlib (no third-party deps), mirroring
``numeric_consistency.py``'s subprocess-free posture.
"""

from __future__ import annotations

import re
import os
import stat
import sys
from bisect import bisect_right
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Dict, Iterable, List, Optional, Tuple


# ---------------------------------------------------------------------------
# Comment masking (shared precedent with numeric_consistency._mask_text)
# ---------------------------------------------------------------------------

# An unescaped ``%`` starts a LaTeX comment to end-of-line. ``\%`` is a
# literal percent and does NOT start a comment. Identical rule to
# ``numeric_consistency._LATEX_COMMENT_RE`` — a documented sharp edge this
# codebase already masks for the same reason (a commented-out ``\input``
# must not be resolved as a real include).
_LATEX_COMMENT_RE = re.compile(r"(?<!\\)%[^\n]*")


def _strip_latex_comments(text: str) -> str:
    """Blank every LaTeX comment region to spaces, preserving newlines.

    Masking (rather than deleting) keeps line numbers stable so a future
    caller wanting line anchors can map back to the source. Matches the
    offset-preserving discipline of ``numeric_consistency._mask_text``.
    """

    def blank(m: "re.Match[str]") -> str:
        return "".join(c if c == "\n" else " " for c in m.group(0))

    return _LATEX_COMMENT_RE.sub(blank, text)


# ---------------------------------------------------------------------------
# \input / \include extraction
# ---------------------------------------------------------------------------

# Braced form: ``\input{path}`` / ``\include{path}``. The path is any run
# of non-``}`` characters (LaTeX paths never contain a literal ``}``).
_BRACED_INCLUDE_RE = re.compile(r"\\(?:input|include)\s*\{([^}]*)\}")

# Brace-less ``\input`` form: ``\input path`` — TeX accepts this, the path
# runs to the next whitespace. ``\include`` requires braces in LaTeX, so we
# only support the brace-less form for ``\input`` (matching TeX semantics).
# The negative lookahead ``(?!\s*\{)`` keeps this from double-matching the
# braced form above.
_BARE_INPUT_RE = re.compile(r"\\input(?!\s*\{)\s+([^\s%{}]+)")


def _include_spans(text: str) -> List[Tuple[int, int, str]]:
    """Return ``(start, end, target)`` for each include command, in document order.

    ``start``/``end`` are the command's offsets in ``text``. Comments are
    masked first so a commented-out include is invisible; masking keeps
    offsets, so the spans index the original text.
    """
    masked = _strip_latex_comments(text)
    hits: List[Tuple[int, int, str]] = []
    for pattern in (_BRACED_INCLUDE_RE, _BARE_INPUT_RE):
        for m in pattern.finditer(masked):
            target = m.group(1).strip()
            if target:
                hits.append((m.start(), m.end(), target))
    hits.sort(key=lambda hit: hit[0])
    return hits


def _extract_targets(text: str) -> List[str]:
    """Return the raw ``\\input``/``\\include`` target strings in document order."""
    return [target for _start, _end, target in _include_spans(text)]


def _candidate_paths(target: str, including_dir: Path, job_dir: Path) -> List[Path]:
    r"""Return the candidate filesystem paths for a raw ``\input`` target.

    ``.tex`` extension defaulting: a target with no ``.tex`` suffix gets one
    appended (``sections/intro`` → ``sections/intro.tex``); a target that
    already ends in ``.tex`` is left alone (no ``.tex.tex`` doubling).

    Two resolution roots are tried, in order:

    1. The **job directory** (``job_dir``, the master file's directory) —
       LaTeX's own semantics: a compile run is rooted at the master, so
       ``\input``/``\include`` targets (even inside nested children) are
       conventionally written relative to the job root. This is the
       overwhelmingly common real-paper shape (e.g. a ``sections/method.tex``
       that ``\input{sections/details}`` — the path is job-relative, not
       child-relative).
    2. The **including file's directory** (``including_dir``) — the fallback
       for the rarer relative-to-child authoring style.

    The first candidate that exists on disk wins (checked by the caller);
    both are returned so a fully-missing target can report the job-relative
    form (candidate 1) as its canonical ``missing`` entry.
    """
    if not target.endswith(".tex"):
        target = target + ".tex"
    job_candidate = job_dir / target
    including_candidate = including_dir / target
    # De-dup when the two roots coincide (master \input-ing a sibling).
    if job_candidate == including_candidate:
        return [job_candidate]
    return [job_candidate, including_candidate]


def _simplify_path(path: Path, base: Optional[Path] = None) -> Path:
    """Drop each ``..`` that can be dropped without changing the file named.

    After a symlinked directory, ``..`` leaves the link's *target*, so
    ``tables/../x`` names a different file there and is kept as written.
    For a relative path, ``base`` is the actual directory it was resolved
    from, even when the displayed name points somewhere else.
    """
    out = Path(path.anchor)
    for part in path.parts[1:] if path.anchor else path.parts:
        actual = out if base is None else base / out
        if part == ".." and out.name not in ("", "..") and not actual.is_symlink():
            out = out.parent
        else:
            out = out / part
    return out


def _locate_master(master: Path) -> Tuple[Path, Path]:
    """Return ``(master, job_dir)``, keeping a symlinked master's own name.

    A compile run is rooted in the directory holding the master as it was
    selected, so relative includes are looked up there even when the
    master is a link to a file elsewhere.
    """
    master = Path(master)
    job_dir = master.parent.resolve()
    master = job_dir / master.name
    if not master.is_file():
        raise FileNotFoundError(
            f"tex_includes: master file {master!s} does not exist."
        )
    return master, job_dir


@dataclass(frozen=True)
class TexInclude:
    """A reached file and the include relationship used to reach it.

    A job-relative include has a one-component key (its absolute include
    path). A child-relative include appends its relative target to its
    includer's key. The key records the include independently of other
    files reached during the walk.
    """

    name: Path
    file: Path
    key: Tuple[Path, ...]


def _resolve_child(target: str, parent: TexInclude, job_dir: Path) -> Optional[TexInclude]:
    """Locate one include, keeping its written path independent of its display name."""
    directory = parent.file.parent
    candidates = _candidate_paths(target, directory, job_dir)
    for path in candidates:
        try:
            if stat.S_ISREG(path.stat().st_mode):
                break
        except (FileNotFoundError, NotADirectoryError):
            continue
    else:
        return None

    real = path.resolve()
    if path == candidates[0]:
        return TexInclude(_simplify_path(path), real, (path,))

    # Found beside the including file: project the name beside the includer's
    # name, but simplify ".." only against the directory actually traversed.
    relative = path.relative_to(directory)
    name = (
        _simplify_path(path)
        if parent.name.parent == directory
        else parent.name.parent / _simplify_path(relative, directory)
    )
    return TexInclude(name, real, (*parent.key, relative))


def _unlocated_child(target: str, parent: TexInclude, job_dir: Path) -> TexInclude:
    """The include relationship of a target that could not be located.

    It takes the job-relative path as both its name and its key -- the
    form a missing target is reported under -- and that path as its
    ``file``, whether or not anything is there.
    """

    path = _candidate_paths(target, parent.file.parent, job_dir)[0]
    return TexInclude(_simplify_path(path), path, (path,))


def _name_includes(reached: List[TexInclude]) -> List[Tuple[Path, Path]]:
    """Return ``(name, real)`` pairs, telling apart files that share a name.

    A child found beside its includer whose name also belongs to a
    different file is renamed ``<includer> > <target>``.
    """
    files_named: Dict[Path, set] = {}
    for include in reached:
        files_named.setdefault(include.name, set()).add(include.file)

    named = []
    for include in reached:
        name = include.name
        if len(files_named[name]) > 1:
            name = Path(" > ".join(map(str, include.key)))
        named.append((name, include.file))
    return list(dict.fromkeys(named))


# ---------------------------------------------------------------------------
# Result type
# ---------------------------------------------------------------------------


@dataclass
class ResolvedTex:
    r"""Result of resolving a master ``.tex`` file's ``\input``/``\include`` tree.

    Attributes:
        files: The resolved files in depth-first document order, master
            FIRST, then each ``\input``/``\include`` child (and its own
            children, recursively). Every entry is an existing file on
            disk. De-duplicated: a file included twice appears once, at its
            first-seen position (the cycle/repeat guard).
        missing: ``(target, including_file)`` pairs for includes that could
            not be located or read. The target is spelled as written in
            the including file.
        unreached: One entry per ``missing`` pair for a child, in the same
            order: the include relationship whose file was not read, with
            the name and key it would have under :attr:`include_sources`
            had its file been readable. ``file`` is where the target is
            expected, which may be nowhere. A comparison of two trees uses
            these to place a section one side could not read; they are
            never walked and their text is never read.
        body: The concatenated text of every file in ``files``, in order,
            joined by a single newline. This is the reviewable document —
            the master PLUS its resolved children — for scoring,
            quoted-evidence checks, and section-keyed comments.
        includes: ``(name, file)`` pairs in document order, master first:
            ``name`` is the path a file was included under, symlinks NOT
            followed, and ``file`` is its entry in ``files``. Unlike
            ``files``, two names for one backing file are both listed.
            A child found beside its including file is named beside that
            file's *name*. Where that would give two different files one
            name (includers that are file symlinks), each such child is
            named ``<includer> > <target>``. Names depend only on the
            includes that resolved, never on unreached files.
        include_sources: Each distinct include relationship, before
            disambiguation of names. A comparison of two trees can use these
            keys to disambiguate the same name consistently on both sides.
    """

    files: List[Path] = field(default_factory=list)
    missing: List[tuple] = field(default_factory=list)
    unreached: List[TexInclude] = field(default_factory=list)
    body: str = ""
    includes: List[tuple] = field(default_factory=list)
    include_sources: List[TexInclude] = field(default_factory=list)

    @property
    def has_missing(self) -> bool:
        return bool(self.missing)


def resolve_tex_inputs(
    master: Path,
    *,
    encoding: str = "utf-8",
    errors: str = "strict",
) -> ResolvedTex:
    r"""Recursively resolve a master ``.tex`` file's ``\input``/``\include`` tree.

    Walks ``master`` depth-first in document order, following each
    ``\input``/``\include`` child (with ``.tex`` extension defaulting,
    LaTeX-comment awareness, and a cycle/repeat guard). Missing targets are
    collected in :attr:`ResolvedTex.missing` rather than raising — a
    dangling include is surfaced as reviewer signal, not a crash.

    Args:
        master: Path to the master file (e.g. ``<thread>.{N}/main.tex``).
        encoding: Text encoding for reads (default ``utf-8``).
        errors: Decoding error handler used for every read (default
            ``strict``).

    Returns:
        A :class:`ResolvedTex` whose ``files`` lists every resolved file
        (master first), ``missing`` lists dangling includes, and ``body``
        is the concatenated reviewable document.

    Raises:
        FileNotFoundError: only when ``master`` itself does not exist. A
        missing CHILD is surfaced in ``missing``, never raised.
    """
    master, job_dir = _locate_master(master)

    result = ResolvedTex()
    texts: dict = {}  # real file -> text, ``None`` when unreadable
    expanded: set = set()  # include keys whose children were walked
    ancestors: set = set()  # real files on the current include chain
    reached: Dict[Tuple[Path, ...], TexInclude] = {}

    def walk(include: TexInclude) -> bool:
        """Walk a reached include. Return False when its file cannot be read."""
        if include.key in expanded:
            return True
        real = include.file
        first = real not in texts
        if first:
            try:
                texts[real] = real.read_text(encoding=encoding, errors=errors)
            except OSError:
                texts[real] = None
            else:
                result.files.append(real)
        if texts[real] is None:
            return False
        reached.setdefault(include.key, include)
        if real in ancestors:
            # Cycle guard: two files \input-ing each other stop here.
            return True
        expanded.add(include.key)
        ancestors.add(real)
        # Reuse the cached text while walking each include relationship:
        # two aliases of the same file can give its children distinct keys.
        for target in _extract_targets(texts[real]):
            try:
                child = _resolve_child(target, include, job_dir)
            except OSError:
                child = None
            if child is not None and walk(child):
                continue
            if first:
                if child is None:
                    child = _unlocated_child(target, include, job_dir)
                result.missing.append((target, str(real)))
                result.unreached.append(child)
        ancestors.discard(real)
        return True

    root = TexInclude(master, master.resolve(), (master,))
    if not walk(root):
        result.missing.append((str(root.file), str(master)))
    result.include_sources = list(reached.values())
    result.includes = _name_includes(result.include_sources)
    result.body = "\n".join(texts[f] for f in result.files)
    return result


# ---------------------------------------------------------------------------
# Reading-order flattening with a source map (issue #1634)
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class SourceLine:
    """Where one line of a flattened document came from."""

    path: Path
    """The resolved file the line was read from."""

    lineno: int
    """Its 1-based line number in that file."""


@dataclass
class FlattenedTex:
    r"""A master ``.tex`` file with every ``\input``/``\include`` expanded in place.

    Attributes:
        text: The document in reading order. Each expanded include command
            is replaced by its file's lines; a command that is not expanded
            (missing target, or a file already expanded earlier) is left as
            written. With nothing to expand, ``text`` is the master's text
            unchanged.
        starts, origins: Each source-line fragment begins at a character
            offset in ``starts`` and comes from the corresponding ``origins``
            entry. One output line can contain fragments from several files.
        files: The files read, master first, in first-seen order — the
            same list as :attr:`ResolvedTex.files`.
        missing: Dangling includes, as in :attr:`ResolvedTex.missing`.
        sources: The raw text of each file in ``files``.
    """

    text: str = ""
    starts: List[int] = field(default_factory=list)
    origins: List[SourceLine] = field(default_factory=list)
    files: List[Path] = field(default_factory=list)
    missing: List[tuple] = field(default_factory=list)
    sources: Dict[Path, str] = field(default_factory=dict)

    def origin_at(self, offset: int) -> SourceLine:
        """File and 1-based line containing the character at ``offset``."""
        if not 0 <= offset < len(self.text):
            raise IndexError(offset)
        return self.origins[bisect_right(self.starts, offset) - 1]

    def selected_lines(self, select: Callable[[str], Iterable[int]]) -> frozenset:
        """Apply a line selector independently to each original file."""
        return frozenset(
            SourceLine(path, line)
            for path, text in self.sources.items()
            for line in select(text)
        )


def flatten_tex_inputs(
    master: Path,
    *,
    encoding: str = "utf-8",
) -> FlattenedTex:
    r"""Expand a master ``.tex`` file's ``\input``/``\include`` tree in reading order.

    Follows the same rules as :func:`resolve_tex_inputs` — ``.tex``
    defaulting, job-directory then including-directory lookup, comment
    awareness, one expansion per file — and reads the same files. Where
    that function returns whole files end to end, this one puts each
    child's lines at its include command and records every line's file
    and line number.

    Lines are split on ``"\n"`` only. A child's final newline ends its
    last line and adds no blank line; blank lines inside it are kept, so
    its paragraph breaks survive. An include command alone on its line
    leaves no line behind.

    Args:
        master: Path to the master file (e.g. ``<thread>.{N}/main.tex``).
        encoding: Text encoding for reads (default ``utf-8``).

    Raises:
        FileNotFoundError: only when ``master`` itself does not exist. A
        missing CHILD is surfaced in ``missing``, never raised.
    """
    master, job_dir = _locate_master(master)
    master = master.resolve()

    result = FlattenedTex()
    visited: set = {master}
    pieces: List[str] = []
    # Include the newline in the preceding source line. Do not split on
    # other whitespace, which the scanners count as part of the line.
    source_line = re.compile(r"[^\n]*\n|[^\n]+")
    line_end = re.compile(r"[ \t]*(?:\n|\Z)")

    def emit(real: Path, text: str, start: int, end: int) -> None:
        lineno = text.count("\n", 0, start) + 1
        for match in source_line.finditer(text, start, end):
            piece = match.group()
            # A comment at the start of a source fragment must stay a
            # comment. Check the actual emitted neighbours, including
            # adjacent or nested includes, before a trailing backslash
            # turns the following percent delimiter into an escaped \%.
            if piece.startswith("%") and pieces and pieces[-1].endswith("\\"):
                pieces[-1] += "\n"
            pieces.append(piece)
            result.origins.append(SourceLine(real, lineno))
            lineno += 1

    def walk(real: Path, text: str) -> None:
        result.files.append(real)
        result.sources[real] = text
        cursor = 0
        for start, end, target in _include_spans(text):
            candidates = _candidate_paths(target, real.parent, job_dir)
            hit = next((c for c in candidates if c.is_file()), None)
            if hit is None:
                result.missing.append((target, str(real)))
                continue
            child = hit.resolve()
            if child in visited:
                # Expanded once already (a repeat or a cycle): the command
                # stays as written.
                continue
            visited.add(child)
            try:
                child_text = child.read_text(encoding=encoding)
            except OSError:
                result.missing.append((str(child), str(hit)))
                continue
            line_start = text.rfind("\n", 0, start) + 1
            tail = line_end.match(text, end)
            standalone = (
                tail is not None and line_start >= cursor and not text[line_start:start].strip()
            )
            emit(real, text, cursor, line_start if standalone else max(cursor, start))
            first_piece = len(pieces)
            walk(child, child_text)
            cursor = max(cursor, end)  # brace-less and braced spans can overlap
            if standalone:
                cursor = tail.end()
                # A standalone command lends its newline to an unterminated
                # child. An empty child leaves no line, and a terminated
                # child already supplies its own newline.
                if (
                    len(pieces) > first_piece
                    and not pieces[-1].endswith("\n")
                    and text[end:cursor].endswith("\n")
                ):
                    emit(real, text, cursor - 1, cursor)
            elif len(pieces) > first_piece:
                # At an inline boundary retain adjoining tokens and keep a
                # child's last comment from swallowing the parent's suffix.
                last = pieces[-1]
                next_char = text[end:end + 1]
                if next_char == "\n" and last.endswith("\n"):
                    pieces[-1] = last[:-1]
                elif _LATEX_COMMENT_RE.search(last):
                    if next_char and next_char != "\n" and not last.endswith("\n"):
                        pieces[-1] += "\n"
                elif next_char.isspace() and last.strip() and last.endswith("\n"):
                    pieces[-1] = last[:-1]
        emit(real, text, cursor, len(text))

    walk(master, master.read_text(encoding=encoding))
    offset = 0
    for piece in pieces:
        result.starts.append(offset)
        offset += len(piece)
    result.text = "".join(pieces)
    return result


# ---------------------------------------------------------------------------
# CLI entry-point
# ---------------------------------------------------------------------------


def _build_cli_parser():
    import argparse

    p = argparse.ArgumentParser(
        prog="python -m anvil.lib.tex_includes",
        description=(
            "Recursively resolve a master .tex file's \\input/\\include "
            "tree. Prints the resolved file list (master first, "
            "document order) and any dangling includes. Missing children "
            "are surfaced, never fatal."
        ),
    )
    p.add_argument(
        "master",
        help="Path to the master .tex file (e.g. <thread>.{N}/main.tex).",
    )
    p.add_argument(
        "--print-body",
        action="store_true",
        help="Print the concatenated reviewable body to stdout.",
    )
    return p


def main(argv: Optional[List[str]] = None) -> int:
    """CLI entry point. Returns the process exit code.

    Exit codes:
    - ``0``: resolved with no missing includes.
    - ``1``: resolved but ≥1 dangling ``\\input``/``\\include`` (surfaced).
    - ``2``: invocation error (master file missing).
    """
    parser = _build_cli_parser()
    args = parser.parse_args(argv)
    try:
        result = resolve_tex_inputs(Path(args.master))
    except FileNotFoundError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    print("resolved files (document order):")
    for f in result.files:
        print(f"  {f}")
    if result.missing:
        print("dangling includes:", file=sys.stderr)
        for target, including in result.missing:
            print(f"  {target!r} (from {including})", file=sys.stderr)
    if args.print_body:
        print("---8<--- body ---8<---")
        print(result.body)
    return 1 if result.missing else 0


__all__ = [
    "ResolvedTex",
    "resolve_tex_inputs",
    "SourceLine",
    "FlattenedTex",
    "flatten_tex_inputs",
    "main",
]


if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
