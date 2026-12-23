"""Editorial-override matcher for the slides critics (issue #1373).

A document's ``editorial_overrides:`` list (project ``BRIEF.md``) records
operator decisions the critics must not re-flag. Matching is structured
and exact: a finding matches an override only when its ``evidence_span``
names the override's slide (``...:slide=<N>``) AND its ``dimension``
equals the override's dimension. A finding with no slide span or no
dimension never matches, so an override cannot swallow unrelated findings.
"""

from __future__ import annotations

import re
from typing import Any, Iterable, Optional

_SLIDE_SPAN_RE = re.compile(r":slide=(\d+)(?!\d)")


def slide_from_span(evidence_span: Optional[str]) -> Optional[int]:
    """Return the slide number from a ``...:slide=<N>`` span, or ``None``."""
    if not evidence_span:
        return None
    m = _SLIDE_SPAN_RE.search(evidence_span)
    return int(m.group(1)) if m else None


def match_override(
    finding: Any, overrides: Iterable[Any]
) -> Optional[Any]:
    """Return the first override matching ``finding`` (slide + dimension), else ``None``.

    ``finding`` needs ``evidence_span`` and ``dimension`` attributes (or
    dict keys); ``overrides`` are ``EditorialOverride`` objects.
    """
    get = (lambda k: finding.get(k)) if isinstance(finding, dict) else (
        lambda k: getattr(finding, k, None)
    )
    slide = slide_from_span(get("evidence_span"))
    dimension = get("dimension")
    if slide is None or dimension is None or not str(dimension).strip():
        return None
    for ov in overrides:
        if ov.slide == slide and ov.dimension == str(dimension).strip():
            return ov
    return None
