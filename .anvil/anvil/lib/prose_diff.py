"""Word-level prose diff engine + self-contained HTML renderer (issue #925).

Motivation
----------

`git diff` (and any line-oriented diff) is the wrong tool for prose review:
a reflowed paragraph reads as "one deleted line, one added line" even when
only three words changed, because the diff granularity is the line, not the
word. This module diffs **word tokens**, not lines, so a pure rewrap (same
words, different line breaks) renders as a near-empty diff instead of a
full-paragraph replacement.

Design
------

``diff_prose(left_text, right_text)`` tokenizes each side into a flat
stream of whitespace-run / non-whitespace-run tokens (:func:`_tokenize`),
tags every token with the **1-based source line number** it starts on
(:func:`_tokens_with_lines` — computed independently per side, from that
side's own line breaks), then runs a single
``difflib.SequenceMatcher`` over the two *whole-document* token streams.
Because the comparison is over the flat token stream rather than
line-paired blocks, a rewrap that changes line-break positions but not
word content produces a diff of just the (few) whitespace tokens that
actually changed — not a wholesale line replacement.

The result is then regrouped **per line, per side** (still driven by each
side's own line tags — the two sides are never row-aligned against each
other) so the HTML renderer can show a stable line gutter and so callers
can anchor sidecar overlay findings (`_review.json` scores, `rhetoric_lint`
findings — both keyed by 1-based line number) to the rendered line they
describe.

Multi-file pages
----------------

:func:`render_files_html` puts several file pairs on one page (issue
#1663): a TeX master and each ``\\input``-ed section it reaches, each
pair diffed on its own so line numbers stay local to the file and the
page can name the file an edit sits in. The one-file
:func:`render_html` is this renderer with a single unnamed file. A side
that could not read every source it expected reports the ones it missed
(``left_unread`` / ``right_unread``); such a page never claims the
documents are identical, because the unread sources were never compared.
A file both sides include that one of them could not read is headed
``unavailable`` on that side, never ``added`` or ``removed``: an
unreadable source is not an edit.

Stdlib only
-----------

``difflib``, ``re``, ``html``, ``dataclasses`` — nothing else. This module
is the "stdlib-only" half of the issue #925 constraint: it must be usable
(and unit-testable) with zero third-party imports, so the diff/render
core has no dependency on ``pydantic``-based modules like
``anvil.lib.review_schema`` even though a *consumer* (the ``anvil:diff``
skill) composes this module with those. Overlay data crosses this
boundary as the plain :class:`OverlayNote` dataclass, not as a
``review_schema`` type.
"""

from __future__ import annotations

import difflib
import html as _html
import re
from dataclasses import dataclass, field
from typing import List, Optional, Sequence, Tuple

__all__ = [
    "LineDiff",
    "SideDiff",
    "ProseDiffResult",
    "FileDiff",
    "OverlayNote",
    "diff_prose",
    "single_sided_prose",
    "render_html",
    "render_files_html",
]


# A token is either a whitespace run or a non-whitespace run. Unicode-aware
# by default (Python 3 `str` regexes are unicode; `\S`/`\s` cover non-ASCII
# word characters and emoji as single-codepoint-or-more non-whitespace
# runs without any extra flags).
_TOKEN_RE = re.compile(r"\s+|\S+")


def _tokenize(text: str) -> List[str]:
    """Split ``text`` into whitespace-run / non-whitespace-run tokens."""

    return _TOKEN_RE.findall(text)


def _tokens_with_lines(text: str) -> List[Tuple[str, int]]:
    """Tokenize ``text`` and tag each token with its 1-based start line.

    A token is tagged with the line number that is active *before* the
    token is consumed. Only whitespace tokens can contain ``\\n`` (the
    tokenizer never splits a non-whitespace run around a newline), so a
    non-whitespace (word) token's tag is unambiguous: the exact line it
    visually sits on.
    """

    line = 1
    out: List[Tuple[str, int]] = []
    for tok in _tokenize(text):
        out.append((tok, line))
        if "\n" in tok:
            line += tok.count("\n")
    return out


# ``difflib`` opcode tag -> the per-side status this module renders. Each
# opcode names how the token span in *this* side's slice relates to the
# other side; "equal" tokens are unmarked, "delete"/"replace" tokens on the
# left are removed, "insert"/"replace" tokens on the right are added.
_STATUS_UNCHANGED = "unchanged"
_STATUS_REMOVED = "removed"
_STATUS_ADDED = "added"


@dataclass(frozen=True)
class _TaggedToken:
    text: str
    line: int
    status: str  # one of _STATUS_*


def _tag_side(
    tokens_with_lines: Sequence[Tuple[str, int]],
    start: int,
    end: int,
    status: str,
) -> List[_TaggedToken]:
    return [
        _TaggedToken(text=tok, line=ln, status=status)
        for tok, ln in tokens_with_lines[start:end]
    ]


@dataclass(frozen=True)
class OverlayNote:
    """One annotation to render alongside a diff side.

    Deliberately a plain stdlib dataclass, not a ``review_schema`` /
    ``rhetoric_lint`` type — this module stays dependency-free (see module
    docstring). Callers (the ``anvil:diff`` skill's ``lib/overlay.py``)
    translate ``Score`` / ``Finding`` / ``RhetoricFinding`` objects into
    this shape before calling :func:`render_html`.

    ``line`` is the 1-based line of the *displayed* text the note belongs
    on, or ``None`` for a document-level note (no anchor). Every note is
    rendered exactly once (issue #1651): inline when its pane has a row
    for ``line``, otherwise in that side's document-level section -- which
    is where a ``line`` past the end of the text, or on a line with no row
    of its own, ends up rather than being dropped.

    ``location`` is the note's own pointer to what it describes (a critic's
    ``evidence_span``, say). It is shown beside a document-level note so
    the passage can still be found; a note with a ``line`` and no
    ``location`` shows ``line <N>`` there instead.
    """

    line: Optional[int]
    severity: str  # free-form, e.g. "warning" | "info" | "blocker" | "major" | "minor" | "nit"
    message: str
    source: str  # e.g. "rhetoric_lint" | "review:9_rhetorical_economy"
    location: Optional[str] = None


@dataclass(frozen=True)
class LineDiff:
    """One rendered line on one side of the diff."""

    line: int
    changed: bool
    html: str  # pre-escaped, word-level-highlighted inner HTML for this line


@dataclass(frozen=True)
class SideDiff:
    """The full set of rendered lines for one side of the diff."""

    lines: List[LineDiff] = field(default_factory=list)

    @property
    def changed_line_count(self) -> int:
        return sum(1 for ln in self.lines if ln.changed)


@dataclass(frozen=True)
class ProseDiffResult:
    """The output of :func:`diff_prose`: two independently line-tagged sides."""

    left: SideDiff
    right: SideDiff
    identical: bool


@dataclass(frozen=True)
class FileDiff:
    """One file's place on a multi-file page (:func:`render_files_html`).

    ``path`` is the name the page gives the file (a version-relative path
    such as ``sections/results.tex``). A page with several files heads
    each one with it; a page with a single file shows no heading whatever
    its ``path``, which is what :func:`render_html` renders.
    ``left_present`` / ``right_present`` false mean the file was not
    read on that side: the pane says so instead of showing lines,
    whatever the other side holds. ``left_unavailable`` /
    ``right_unavailable`` true say which of those the document includes
    but could not read: its counterpart on the other side is then
    neither an addition nor a removal, and whether the two differ is
    unknown.

    The overlays are this file's own notes, with ``line`` numbered inside
    this file.
    """

    result: ProseDiffResult
    path: Optional[str] = None
    left_present: bool = True
    right_present: bool = True
    left_unavailable: bool = False
    right_unavailable: bool = False
    left_overlay: Optional[Sequence[OverlayNote]] = None
    right_overlay: Optional[Sequence[OverlayNote]] = None


def _render_line_html(tokens: Sequence[_TaggedToken]) -> str:
    """Render one line's tokens to inner HTML, coalescing same-status runs."""

    if not tokens:
        return ""
    parts: List[str] = []
    run_status = tokens[0].status
    run_text: List[str] = []

    def _flush() -> None:
        if not run_text:
            return
        escaped = _html.escape("".join(run_text))
        if run_status == _STATUS_UNCHANGED:
            parts.append(escaped)
        elif run_status == _STATUS_REMOVED:
            parts.append(f"<del>{escaped}</del>")
        else:
            parts.append(f"<ins>{escaped}</ins>")

    for tok in tokens:
        if tok.status != run_status:
            _flush()
            run_status = tok.status
            run_text = []
        run_text.append(tok.text)
    _flush()
    return "".join(parts)


def _group_by_line(tokens: Sequence[_TaggedToken]) -> SideDiff:
    lines: "dict[int, List[_TaggedToken]]" = {}
    for tok in tokens:
        lines.setdefault(tok.line, []).append(tok)

    out: List[LineDiff] = []
    for line_no in sorted(lines):
        line_tokens = lines[line_no]
        changed = any(t.status != _STATUS_UNCHANGED for t in line_tokens)
        out.append(
            LineDiff(
                line=line_no,
                changed=changed,
                html=_render_line_html(line_tokens),
            )
        )
    return SideDiff(lines=out)


def diff_prose(left_text: str, right_text: str) -> ProseDiffResult:
    """Word-level diff of ``left_text`` -> ``right_text``.

    Returns a :class:`ProseDiffResult` with one :class:`SideDiff` per side,
    each a per-line rendering with word-level ``<del>``/``<ins>`` spans
    already applied. The two sides are tagged with their own independent
    line numbers (no line-pairing/row-alignment between sides) so a
    rewrap that changes line-break positions does not inflate the diff —
    see the module docstring.
    """

    left_tagged = _tokens_with_lines(left_text)
    right_tagged = _tokens_with_lines(right_text)
    left_tokens = [tok for tok, _ in left_tagged]
    right_tokens = [tok for tok, _ in right_tagged]

    matcher = difflib.SequenceMatcher(
        a=left_tokens, b=right_tokens, autojunk=False
    )

    left_out: List[_TaggedToken] = []
    right_out: List[_TaggedToken] = []
    identical = True
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag == "equal":
            left_out.extend(_tag_side(left_tagged, i1, i2, _STATUS_UNCHANGED))
            right_out.extend(
                _tag_side(right_tagged, j1, j2, _STATUS_UNCHANGED)
            )
            continue
        identical = False
        if tag in ("delete", "replace"):
            left_out.extend(_tag_side(left_tagged, i1, i2, _STATUS_REMOVED))
        if tag in ("insert", "replace"):
            right_out.extend(_tag_side(right_tagged, j1, j2, _STATUS_ADDED))

    return ProseDiffResult(
        left=_group_by_line(left_out),
        right=_group_by_line(right_out),
        identical=identical,
    )


def single_sided_prose(text: str) -> ProseDiffResult:
    """``text`` as a comparison with nothing marked on either side.

    For a file one side could not read: it is shown as it is, not as one
    insertion or deletion, because nothing was compared against it.
    """

    return diff_prose(text, text)


# ---------------------------------------------------------------------------
# HTML rendering
# ---------------------------------------------------------------------------

_PAGE_TEMPLATE = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
{css}
</style>
</head>
<body>
<header>
  <h1>{title}</h1>
  <p class="subtitle">{subtitle}</p>
</header>
{unanchored_html}
{panes_html}
<footer>
  <p>Generated by <code>anvil:diff</code> (issue #925). Read-only view —
  no edits made here are saved anywhere.</p>
</footer>
</body>
</html>
"""

_CSS = """
:root {
  color-scheme: light dark;
  --bg: #ffffff;
  --fg: #1a1a1a;
  --muted: #666666;
  --del-bg: #ffecec;
  --del-fg: #86181d;
  --ins-bg: #e6ffed;
  --ins-fg: #22863a;
  --line-changed-bg: #fffbea;
  --border: #d0d7de;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #0d1117;
    --fg: #e6edf3;
    --muted: #9198a1;
    --del-bg: #3a1414;
    --del-fg: #ffa198;
    --ins-bg: #10321c;
    --ins-fg: #7ee2a8;
    --line-changed-bg: #2b2111;
    --border: #30363d;
  }
}
* { box-sizing: border-box; }
body {
  margin: 0;
  padding: 0 0 2rem 0;
  background: var(--bg);
  color: var(--fg);
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
}
header, footer { padding: 1rem 1.5rem; }
header h1 { margin: 0 0 0.25rem 0; font-size: 1.25rem; }
.subtitle { margin: 0; color: var(--muted); font-size: 0.9rem; }
footer { color: var(--muted); font-size: 0.8rem; border-top: 1px solid var(--border); margin-top: 1rem; }
.panes {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 1px;
  background: var(--border);
  border-top: 1px solid var(--border);
  border-bottom: 1px solid var(--border);
}
.pane {
  background: var(--bg);
  overflow-x: auto;
  min-width: 0;
}
.pane h2 {
  position: sticky;
  top: 0;
  margin: 0;
  padding: 0.5rem 1rem;
  font-size: 0.95rem;
  background: var(--bg);
  border-bottom: 1px solid var(--border);
}
.panes + .panes { margin-top: 1rem; }
.file {
  grid-column: 1 / -1;
  margin: 0;
  padding: 0.5rem 1rem;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 0.95rem;
  background: var(--bg);
}
.file .status {
  margin-left: 0.75rem;
  padding: 0 0.4rem;
  border: 1px solid var(--border);
  border-radius: 6px;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
  font-size: 0.8rem;
  color: var(--muted);
}
.panes.status-changed .status,
.panes.status-added .status,
.panes.status-removed .status {
  color: var(--fg);
  background: var(--line-changed-bg);
}
.panes.status-unavailable .status {
  color: var(--del-fg);
  background: var(--line-changed-bg);
}
.absent {
  margin: 0;
  padding: 0.75rem 1rem;
  color: var(--muted);
  font-size: 0.85rem;
  font-style: italic;
}
.line {
  display: flex;
  padding: 0.1rem 1rem;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 0.85rem;
  white-space: pre-wrap;
  word-break: break-word;
}
.line.changed { background: var(--line-changed-bg); }
.line .ln {
  flex: 0 0 3rem;
  color: var(--muted);
  user-select: none;
  text-align: right;
  margin-right: 0.75rem;
}
.line .content { flex: 1 1 auto; }
del {
  background: var(--del-bg);
  color: var(--del-fg);
  text-decoration: line-through;
}
ins {
  background: var(--ins-bg);
  color: var(--ins-fg);
  text-decoration: none;
}
.notes { margin: 0.25rem 0 0 0; padding-left: 1.5rem; font-size: 0.78rem; }
.notes li { margin: 0.15rem 0; }
.note-blocker, .note-warning, .note-major { color: var(--del-fg); }
.note-info, .note-minor, .note-nit { color: var(--muted); }
.unanchored {
  margin: 0 1.5rem 1rem 1.5rem;
  padding: 0.75rem 1rem;
  border: 1px solid var(--border);
  border-radius: 6px;
}
.unanchored h2 { margin: 0 0 0.5rem 0; font-size: 0.95rem; }
.unanchored ul { margin: 0; padding-left: 1.25rem; font-size: 0.85rem; }
.note-loc { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
"""


def _note_item_html(note: OverlayNote, *, with_location: bool = False) -> str:
    where = ""
    if with_location:
        location = note.location
        if not location and note.line is not None:
            location = f"line {note.line}"
        if location:
            where = f'<span class="note-loc">{_html.escape(location)}</span> '
    return (
        f'<li class="note-{_html.escape(note.severity)}">'
        f"<strong>[{_html.escape(note.source)}]</strong> "
        f"{where}{_html.escape(note.message)}</li>"
    )


def _place_notes(
    side: SideDiff, overlay: Optional[Sequence[OverlayNote]]
) -> "Tuple[dict[int, List[OverlayNote]], List[OverlayNote]]":
    """Split one side's notes into ``(inline by line, document-level)``.

    The two halves are exhaustive and disjoint, so each note is rendered
    exactly once: inline only when ``side`` has a row for its line.
    """

    rows = {ln.line for ln in side.lines}
    by_line: "dict[int, List[OverlayNote]]" = {}
    document: List[OverlayNote] = []
    for note in overlay or ():
        if note.line is not None and note.line in rows:
            by_line.setdefault(note.line, []).append(note)
        else:
            document.append(note)
    return by_line, document


def _render_side(
    side: SideDiff, by_line: "dict[int, List[OverlayNote]]"
) -> str:
    rows: List[str] = []
    for ln in side.lines:
        classes = "line changed" if ln.changed else "line"
        notes = by_line.get(ln.line)
        notes_html = ""
        if notes:
            items = "".join(_note_item_html(n) for n in notes)
            notes_html = f'<ul class="notes">{items}</ul>'
        rows.append(
            f'<div class="{classes}" data-line="{ln.line}">'
            f'<span class="ln">{ln.line}</span>'
            f'<span class="content">{ln.html}{notes_html}</span>'
            f"</div>"
        )
    return "".join(rows)


def _unanchored_html(
    left_notes: Sequence[OverlayNote],
    right_notes: Sequence[OverlayNote],
) -> str:
    sections: List[str] = []
    for label, notes in (("before", left_notes), ("after", right_notes)):
        if not notes:
            continue
        items = "".join(_note_item_html(n, with_location=True) for n in notes)
        sections.append(
            f'<div class="unanchored"><h2>Document-level notes '
            f"({_html.escape(label)})</h2><ul>{items}</ul></div>"
        )
    return "".join(sections)


def render_html(
    result: ProseDiffResult,
    *,
    left_label: str = "before",
    right_label: str = "after",
    title: str = "anvil:diff",
    subtitle: str = "",
    left_overlay: Optional[Sequence[OverlayNote]] = None,
    right_overlay: Optional[Sequence[OverlayNote]] = None,
) -> str:
    """Render ``result`` to a single self-contained HTML page.

    No external resources — every style is inlined, there is no
    ``<script>`` and no CDN reference — so the page works fully offline
    and can be opened directly from disk as well as served locally.

    This is :func:`render_files_html` with one unnamed file.
    """

    return render_files_html(
        [FileDiff(result, left_overlay=left_overlay, right_overlay=right_overlay)],
        left_label=left_label,
        right_label=right_label,
        title=title,
        subtitle=subtitle,
    )


_PANE_TEMPLATE = """  <section class="pane pane-{side}">
    <h2>{label}</h2>
    {body}
  </section>
"""


def _file_status(section: FileDiff) -> str:
    """``"unchanged"``, ``"changed"``, ``"added"``, ``"removed"`` or
    ``"unavailable"``.

    A file reached on one side only counts as a difference even when it
    is empty there: the document's source tree changed. A file both
    sides reach that one of them could not read is unavailable: it is
    neither an addition nor a removal, and whether it differs is
    unknown, so it never counts as a change.
    """

    left_reached = section.left_present or section.left_unavailable
    right_reached = section.right_present or section.right_unavailable
    if not right_reached:
        return "removed"
    if not left_reached:
        return "added"
    if section.left_unavailable or section.right_unavailable:
        return "unavailable"
    return "unchanged" if section.result.identical else "changed"


def _status_label(section: FileDiff, status: str) -> str:
    """The heading's status text: an unavailable file names the side(s)
    that could not read it."""

    if status != "unavailable":
        return status
    sides = [
        side
        for side, unavailable in (
            ("before", section.left_unavailable),
            ("after", section.right_unavailable),
        )
        if unavailable
    ]
    return f"unavailable {' and '.join(sides)}"


def _files_subtitle(sections: Sequence[FileDiff], complete: bool) -> str:
    """The page's verdict line for ``sections``.

    ``complete`` false means a side left sources unread, so whatever the
    compared files show, the documents as a whole were not compared. A
    file a side could not read makes the page incomplete by itself and
    is tallied apart from the files compared: whether it differs is
    unknown, so it is never one of the changed.
    """

    statuses = [_file_status(s) for s in sections]
    unavailable = statuses.count("unavailable")
    compared = len(sections) - unavailable
    changed = compared - statuses.count("unchanged")
    identical = changed == 0

    tally = ""
    if len(sections) > 1:
        tally = f" · {compared} " + ("file" if compared == 1 else "files") + " compared"
        if not identical:
            tally += f", {changed} changed"
        if unavailable:
            tally += f", {unavailable} unavailable"

    if identical:
        summary = f"identical — no differences{tally}"
    else:
        summary = f"word-level diff (side-by-side){tally}"

    if complete and not unavailable:
        return summary
    if identical:
        summary = f"no differences in the files that could be compared{tally}"
    return f"{summary} — comparison incomplete"


def _unread_html(left_unread: Sequence[str], right_unread: Sequence[str]) -> str:
    blocks: List[str] = []
    for label, unread in (("before", left_unread), ("after", right_unread)):
        if not unread:
            continue
        items = "".join(
            f'<li class="note-warning">{_html.escape(message)}</li>'
            for message in unread
        )
        blocks.append(
            f'<div class="unanchored"><h2>Sources not compared '
            f"({_html.escape(label)}) — comparison incomplete</h2>"
            f"<ul>{items}</ul></div>"
        )
    return "".join(blocks)


def _pane_html(
    side: str,
    label: str,
    side_diff: SideDiff,
    present: bool,
    unavailable: bool,
    by_line: "dict[int, List[OverlayNote]]",
) -> str:
    """One pane's HTML; ``present`` false states the file is missing here
    rather than rendering the other side's text against nothing.
    ``unavailable`` true says why: the document includes the file, but its
    source could not be read."""

    if present:
        body = _render_side(side_diff, by_line)
    elif unavailable:
        body = '<p class="absent">could not be read on this side</p>'
    else:
        body = '<p class="absent">not present on this side</p>'
    return _PANE_TEMPLATE.format(side=side, label=_html.escape(label), body=body)


def render_files_html(
    sections: Sequence[FileDiff],
    *,
    left_label: str = "before",
    right_label: str = "after",
    title: str = "anvil:diff",
    subtitle: str = "",
    left_unread: Sequence[str] = (),
    right_unread: Sequence[str] = (),
) -> str:
    """Render several file pairs to one self-contained HTML page.

    Each :class:`FileDiff` gets its own two-pane block under a heading
    naming the file and whether it changed; its line numbers are its own.
    A single file gets no heading, so a one-file page is exactly what
    :func:`render_html` renders. ``left_unread`` / ``right_unread`` name,
    per side, the sources that side could not read (issue #1663: an
    ``\\input`` with no file behind it). They are listed under that side's
    name at the top of the page and keep the verdict from saying the
    documents are identical. A file both sides include that one of them
    could not read is headed ``unavailable`` on that side instead of
    ``added`` or ``removed``, and is left out of the changed count.

    Raises ``ValueError`` for an empty ``sections``: there is no honest
    page for a comparison of nothing.
    """

    if not sections:
        raise ValueError("render_files_html needs at least one file")

    rail = _unread_html(left_unread, right_unread)
    blocks: List[str] = []
    for section in sections:
        # An absent pane has no rows, so all of its notes are document-level.
        left_inline, left_document = _place_notes(
            section.result.left if section.left_present else SideDiff(),
            section.left_overlay,
        )
        right_inline, right_document = _place_notes(
            section.result.right if section.right_present else SideDiff(),
            section.right_overlay,
        )
        rail += _unanchored_html(left_document, right_document)
        classes = "panes"
        heading = ""
        if section.path is not None and len(sections) > 1:
            status = _file_status(section)
            classes = f"panes status-{status}"
            heading = (
                f'<h2 class="file">{_html.escape(section.path)}'
                f'<span class="status">{_status_label(section, status)}</span></h2>\n'
            )
        blocks.append(
            f'<main class="{classes}">\n{heading}'
            + _pane_html(
                "left",
                left_label,
                section.result.left,
                section.left_present,
                section.left_unavailable,
                left_inline,
            )
            + _pane_html(
                "right",
                right_label,
                section.result.right,
                section.right_present,
                section.right_unavailable,
                right_inline,
            )
            + "</main>"
        )

    if not subtitle:
        subtitle = _files_subtitle(
            sections, complete=not (left_unread or right_unread)
        )

    return _PAGE_TEMPLATE.format(
        title=_html.escape(title),
        subtitle=_html.escape(subtitle),
        css=_CSS,
        unanchored_html=rail,
        panes_html="\n".join(blocks),
    )
