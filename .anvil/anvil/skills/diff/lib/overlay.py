"""Sidecar overlay assembly for `anvil:diff` (issue #925).

Translates the framework's typed review payloads into the plain
:class:`anvil.lib.prose_diff.OverlayNote` shape the renderer consumes.
This is deliberately a separate module from ``anvil.lib.prose_diff``: the
diff/render core is stdlib-only (see that module's docstring), while this
module is where the ``pydantic``-based ``review_schema`` /
``anvil.lib.critics`` and the ``rhetoric_lint`` overlays are composed --
both already base-dep / stdlib framework modules, just not ones the core
diff renderer should have to import.

Two overlay sources, both **read-only** and **non-throwing** (a missing
or malformed sidecar degrades to an empty overlay, never an exception --
the issue's "degrades gracefully" acceptance criterion):

- :func:`load_review_overlay` -- every ``.review``-shaped critic sibling
  of a version dir (found via ``anvil.lib.critics.discover_critics`` /
  ``load_review``), translated into per-dimension score notes and
  per-finding notes. Anchored to a line only when the critic's
  ``evidence_span`` (``<path>:L<start>-L<end>`` -- see
  ``anvil/lib/review_schema.py``'s ``Score.evidence_span`` docs) names
  the body file the pane displays; a span in any other file is a
  document-level (unanchored) note that keeps the span as its location
  (issue #1651).
- :func:`load_rhetoric_lint_overlay` -- runs the deterministic
  ``anvil.lib.rhetoric_lint`` pass over a text and translates its
  findings, which already carry a real 1-based ``line`` (or ``None`` for
  a document-level finding).
"""

from __future__ import annotations

import re
from pathlib import Path
from typing import List, Optional, Tuple

from anvil.lib import critics
from anvil.lib.prose_diff import OverlayNote
from anvil.lib.rhetoric_lint import lint_rhetoric

__all__ = ["load_review_overlay", "load_rhetoric_lint_overlay"]


# Matches the trailing ``:L<start>`` or ``:L<start>-L<end>`` of the
# documented evidence_span format; anchors on the start line. Whatever
# precedes the match is the span's path.
_SPAN_LINE_RE = re.compile(r":L(\d+)(?:-L\d+)?\s*$")


def _names_body(span_path: str, version_dir: Path, body_file: Path) -> bool:
    """True when ``span_path`` is the body file the pane displays.

    The documented span path is relative to the version dir. If it is
    missing there, a thread-relative path led by the version dir's own name
    (``acme-seed.3/memo.md``, the shape
    ``anvil/lib/examples/review-example.json`` uses) is accepted too,
    including when ``.latest`` points at that numbered directory.
    Files are compared by identity, so a same-named file in an included
    directory or in a sibling version is not the body.
    """

    path = Path(span_path)
    try:
        try:
            return (version_dir / path).samefile(body_file)
        except FileNotFoundError:
            if path.parts and path.parts[0] in (
                version_dir.name, version_dir.resolve().name
            ):
                return (version_dir.parent / path).samefile(body_file)
    except (OSError, RuntimeError, ValueError):
        return False
    return False


def _place(
    span: Optional[str], version_dir: Path, body_file: Path
) -> Tuple[Optional[int], Optional[str]]:
    """``(line, location)`` for a note whose critic wrote ``span``.

    ``line`` is set only for a line reference into the displayed body.
    Keep the original span as the location for document-level notes,
    including page and slide references.
    """

    if not span:
        return None, None
    match = _SPAN_LINE_RE.search(span)
    if not match or not _names_body(span[: match.start()], version_dir, body_file):
        return None, span
    try:
        return int(match.group(1)), span
    except ValueError:  # a digit run longer than int() accepts
        return None, span


def load_review_overlay(version_dir: Path, body_file: Path) -> List[OverlayNote]:
    """Load every critic sibling's scorecard + findings for ``version_dir``.

    ``body_file`` is the file of ``version_dir`` the pane displays: a
    note's line is meaningful only against that file (see :func:`_place`).
    Whether the line has a row in the pane is the renderer's call -- a
    reference past the body's end comes back with its ``line`` set and is
    shown document-level by ``render_html``.

    Read-only over ``version_dir``'s siblings; never writes anything.
    Non-throwing: any discovery/parse failure (missing sibling, malformed
    ``_review.json``, unrecognized legacy shape) is skipped rather than
    raised, so a missing or partial ``.review/`` sidecar degrades to
    fewer notes instead of an error.
    """

    version_dir = Path(version_dir)
    body_file = Path(body_file)
    notes: List[OverlayNote] = []
    try:
        critic_dirs = critics.discover_critics(version_dir)
    except OSError:
        return notes

    for critic_dir in critic_dirs:
        try:
            review = critics.load_review(critic_dir)
        except Exception:
            # Malformed / unrecognized sidecar payload -- skip it, don't
            # let one bad critic sibling blank the whole overlay.
            continue

        tag = critic_dir.name.rsplit(".", 1)[-1]

        for score in review.scores:
            if score.score is None:
                continue
            message = f"{score.dimension}: {score.score}/{score.max}"
            if score.justification:
                message = f"{message} -- {score.justification}"
            line, location = _place(score.evidence_span, version_dir, body_file)
            notes.append(
                OverlayNote(
                    line=line,
                    severity="major" if score.critical else "info",
                    message=message,
                    source=f"review:{tag}",
                    location=location,
                )
            )

        for finding in review.findings:
            message = finding.rationale
            if finding.suggested_fix:
                message = f"{message} -- {finding.suggested_fix}"
            line, location = _place(finding.evidence_span, version_dir, body_file)
            notes.append(
                OverlayNote(
                    line=line,
                    severity=finding.severity,
                    message=message,
                    source=f"review:{tag}",
                    location=location,
                )
            )

    return notes


def load_rhetoric_lint_overlay(text: str) -> List[OverlayNote]:
    """Run the deterministic rhetoric lint over ``text`` and translate it.

    Non-throwing: any lint failure degrades to an empty overlay rather
    than raising (the lint itself is documented as advisory-only and
    already non-throwing in practice, but this keeps the contract
    explicit at the overlay boundary too).
    """

    try:
        result = lint_rhetoric(text)
    except Exception:
        return []

    return [
        OverlayNote(
            line=finding.line,
            severity=finding.severity,
            message=f"[{finding.rule_id}] {finding.message}",
            source="rhetoric_lint",
        )
        for finding in result.findings
    ]
