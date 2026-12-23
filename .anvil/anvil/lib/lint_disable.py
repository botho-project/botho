"""Shared ``anvil-lint-disable`` suppression-directive parsing (issue #1614).

``<!-- anvil-lint-disable: <rule>[, <rule>...] -->`` is the escape hatch
the deterministic lints honor: a finding on a suppressed line is
downgraded (recorded, never gating) instead of hidden. Seven modules each
defined this regex byte-for-byte and eight functions re-implemented one
of the two placement models below, each documenting itself as a mirror of
an earlier copy. This module is the one definition:

- ``anvil/lib/numeric_consistency.py``, ``anvil/lib/pending_marker.py``,
  ``anvil/lib/audience_check.py``, ``anvil/lib/reader_flow_lint.py`` —
  the next-line model
- ``anvil/lib/parity.py``, ``anvil/lib/rhetoric_lint.py``,
  ``anvil/lib/render_gate/`` (placeholder scan, image dimensions),
  ``anvil/skills/memo/lib/memo_image_refs.py``,
  ``anvil/skills/memo/lib/image_accessibility.py`` — the next-content
  model

Two placement models, deliberately not merged
---------------------------------------------

Both suppress the directive's own line. They differ in how far a
directive reaches past it:

- :func:`disabled_lines_next_content` — a directive sharing its line
  with other text reaches no further. A *standalone* directive (only
  whitespace around it) also suppresses the next line that is neither
  blank nor itself carrying a directive.
- :func:`disabled_lines_next_line` — every directive on line ``L``, inline
  or standalone, suppresses lines ``L`` and ``L + 1``, whatever line
  ``L + 1`` holds.

For ``directive / blank line / claim`` the first suppresses the claim and
the second does not; for ``claim + inline directive / claim`` it is the
other way round. Unifying them would change which findings a consumer's
existing directives suppress, so each lint keeps the model it shipped
with.

What this module does not absorb
--------------------------------

- ``anvil/lib/marp_lint.py`` anchors the directive to a whole line and
  collects rules per slide, not per line.
- ``anvil/lib/audience_check.py`` also accepts the LaTeX comment form
  ``% anvil-lint-disable: <rule>``. It keeps that wider pattern and
  passes it here as ``pattern=``; ``reader_flow_lint`` inherits it.
- ``anvil/skills/deck/lib/figure_legibility.py`` parses a different
  directive (``anvil-figure-legibility-disable``).

Stdlib-only, so a skill-local lint can import it without pulling in
anything beyond the ``anvil.lib`` package itself.
"""

from __future__ import annotations

import re
from typing import Iterable, Union

__all__ = [
    "LINT_DISABLE_RE",
    "disabled_lines_next_content",
    "disabled_lines_next_line",
]

LINT_DISABLE_RE = re.compile(
    r"<!--\s*anvil-lint-disable:\s*(?P<rules>[a-zA-Z0-9_,\-\s]+?)\s*-->",
)
"""The directive, matched anywhere on a line. ``rules`` is the raw
comma-separated rule list."""


def _lines(source: Union[str, Iterable[str]]) -> list[str]:
    """Split text with ``str.splitlines``; take pre-split lines as given."""
    if isinstance(source, str):
        return source.splitlines()
    return list(source)


def _names(match: re.Match[str], rules: tuple[str, ...]) -> bool:
    """Whether the directive ``match`` lists any of ``rules``."""
    listed = {r.strip() for r in match.group("rules").split(",")}
    listed.discard("")
    return not listed.isdisjoint(rules)


def disabled_lines_next_content(
    source: Union[str, Iterable[str]],
    *rules: str,
    pattern: re.Pattern[str] = LINT_DISABLE_RE,
) -> frozenset[int]:
    """1-based lines suppressed for ``rules`` under the next-content model.

    Two placements are honored:

    1. **Same line** — a directive anywhere on a line suppresses that line.
    2. **Line above** — a directive alone on its line (only whitespace
       before and after it) additionally suppresses the next line that is
       not blank and does not itself carry a directive. Blank lines and
       other directives in between are skipped, so stacked directives for
       different rules all reach the same line.

    ``rules`` are the rule names to honor, one positional argument each; a
    directive counts when it lists any of them. ``source`` is the text
    (split with ``str.splitlines``) or an already-split sequence of lines.
    ``pattern`` replaces the directive regex — it must expose a ``rules``
    group — and is also what marks a line as "carrying a directive" for
    the skip.
    """
    lines = _lines(source)
    disabled: set[int] = set()
    for i, line in enumerate(lines):
        for m in pattern.finditer(line):
            if not _names(m, rules):
                continue
            disabled.add(i + 1)
            if line[: m.start()].strip() or line[m.end():].strip():
                # Inline directive: same-line suppression only.
                continue
            for j in range(i + 1, len(lines)):
                next_line = lines[j]
                if not next_line.strip() or pattern.search(next_line):
                    continue
                disabled.add(j + 1)
                break
    return frozenset(disabled)


def disabled_lines_next_line(
    source: Union[str, Iterable[str]],
    *rules: str,
    pattern: re.Pattern[str] = LINT_DISABLE_RE,
) -> frozenset[int]:
    """1-based lines suppressed for ``rules`` under the next-line model.

    A directive on line ``L`` suppresses lines ``L`` and ``L + 1`` — the
    same line or the line immediately above a finding. Nothing is skipped:
    a blank line directly under the directive absorbs the reach. A
    directive on the last line therefore also yields ``L + 1``, one past
    the end, which no real line can match.

    Arguments are as for :func:`disabled_lines_next_content`.
    """
    disabled: set[int] = set()
    for lineno, line in enumerate(_lines(source), start=1):
        if any(_names(m, rules) for m in pattern.finditer(line)):
            disabled.update((lineno, lineno + 1))
    return frozenset(disabled)
