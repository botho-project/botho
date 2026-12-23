"""Shared body-file resolution for version-dir-scoped verifiers (issue #1110).

``_body_path`` / ``_record_body_path`` were hand-maintained, near-identical
copies duplicated across three modules: :mod:`anvil.lib.pending_marker`,
:mod:`anvil.lib.numeric_consistency`, and :mod:`anvil.lib.evidence_check`.
Each docstring already pointed at its siblings ("Mirrors
``anvil/lib/numeric_consistency.py::_body_path``") — acknowledging the drift
risk without eliminating it. This module is the single canonical home,
following the :mod:`anvil.lib.atomic_write` precedent (issue #1104).

Public API:

- :func:`resolve_body_path` — locate a version dir's body file (slug-echo
  ``<slug>.md`` then ``<slug>.tex`` first, then a caller-supplied
  ``fallback_names`` chain), or resolve an explicit ``body`` override.
- :func:`record_body_path` — portfolio-relative path string for the
  result / sidecar (bare filename when inside ``version_dir``, else a path
  relative to the portfolio root, else absolute).
- :data:`FIXED_BODY_NAMES` — the per-skill fixed body filenames (issue
  #475), checked after the slug-echo shape.
- :func:`record_source_paths` — the same for a body together with the
  files it pulls in (LaTeX ``\\input`` children), so a finding can cite
  the file it is in (issue #1634).
"""

from __future__ import annotations

from collections import Counter
from os.path import relpath
from pathlib import Path
from typing import Dict, Optional, Sequence, Tuple

FIXED_BODY_NAMES: Tuple[str, ...] = (
    "main.tex",       # paper
    "report.md",      # report
    "deck.md",        # deck, slides
    "proposal.tex",   # proposal
    "installation.tex",  # installation
    "datasheet.tex",  # datasheet
    "spec.tex",       # ip-uspto, ip-uspto-provisional
)
"""Per-skill fixed body filenames checked after the slug-echo shape.

Issue #475 rollout: the verifier resolves the slug-echo ``<slug>.md``
(memo, essay) and ``<slug>.tex`` (spec, memoir — issue #1667) first,
then these fixed names in order. Order is load-bearing only for the
pathological version dir carrying two body files — first hit wins.
"""

DEFAULT_FALLBACK_NAMES: Sequence[str] = ("main.tex",)
"""Default single-name fallback chain (the paper shape).

``evidence_check.py`` passes the extended ``FIXED_BODY_NAMES`` (issue
#475) instead of relying on this default.
"""


def resolve_body_path(
    version_dir: Path,
    *,
    body: Optional[Path] = None,
    fallback_names: Sequence[str] = DEFAULT_FALLBACK_NAMES,
    caller_name: str = "",
) -> Path:
    """Locate the body file inside a version directory.

    Detection order: ``<slug>.md`` (the #295 slug-echo shape — the slug is
    the parent dir name), then ``<slug>.tex`` (the same slug echo for the
    TeX-bodied skills — spec, memoir; issue #1667), then each name in
    ``fallback_names`` in order. Raises ``FileNotFoundError`` listing the
    full chain when none exists.

    When ``body`` is supplied (the adopted-in-place legacy-thread
    override — e.g. a ``paper.tex`` entry point outside
    ``fallback_names``), the discovery chain is skipped entirely: a
    relative override resolves against ``version_dir``, an absolute one is
    used as-is, and the resolved path must exist (``FileNotFoundError``
    naming the override, not the chain, otherwise).

    ``caller_name`` prefixes every raised message (e.g. ``"pending_marker"``)
    so each consumer's historical error text is preserved verbatim.
    """
    prefix = f"{caller_name}: " if caller_name else ""
    if body is not None:
        override = Path(body)
        if not override.is_absolute():
            override = version_dir / override
        if not override.is_file():
            raise FileNotFoundError(
                f"{prefix}--body override {override!s} does not exist or "
                f"is not a file."
            )
        return override
    for suffix in (".md", ".tex"):
        slug_echo = version_dir / f"{version_dir.parent.name}{suffix}"
        if slug_echo.is_file():
            return slug_echo
    for name in fallback_names:
        candidate = version_dir / name
        if candidate.is_file():
            return candidate
    fallback_chain = ", ".join(repr(n) for n in fallback_names)
    slug_echo_names = ", ".join(
        repr(f"{version_dir.parent.name}{suffix}") for suffix in (".md", ".tex")
    )
    raise FileNotFoundError(
        f"{prefix}no body file found in {version_dir!s} (looked for "
        f"{slug_echo_names} per the #295 slug-echo convention, then "
        f"{fallback_chain})."
    )


def record_body_path(version_dir: Path, body: Path) -> str:
    """Portfolio-relative body-path string for the result / sidecar.

    For the common case (body lives inside ``version_dir``) this is the
    bare filename (``body.name``), byte-identical to the pre-#670
    contract. For an override that points outside ``version_dir`` (the
    adopted-in-place / scratch-staging case), records the path relative to
    the portfolio root (``version_dir.parent.parent`` under the
    post-#295/#296 canonical model), falling back to the absolute path
    when the body lives outside the portfolio tree entirely.
    """
    body = body.resolve()
    version_dir = version_dir.resolve()
    try:
        body.relative_to(version_dir)
        return body.name
    except ValueError:
        pass
    portfolio_root = version_dir.parent.parent
    try:
        return str(body.relative_to(portfolio_root))
    except ValueError:
        return str(body)


def record_source_paths(
    version_dir: Path, sources: Sequence[Path]
) -> Dict[Path, str]:
    """Identify each file in a split body, including a nested entry file.

    Prefer version-relative paths. An external source uses its usual
    portfolio-relative label unless that label also names a version-local
    file, in which case a path relative to the version directory distinguishes it.
    """
    version_dir = version_dir.resolve()
    labels: Dict[Path, str] = {}
    for source in sources:
        resolved = source.resolve()
        try:
            labels[source] = resolved.relative_to(version_dir).as_posix()
        except ValueError:
            labels[source] = record_body_path(version_dir, resolved)
    counts = Counter(labels.values())
    for source, label in labels.items():
        if counts[label] > 1 and not source.resolve().is_relative_to(version_dir):
            labels[source] = Path(relpath(source.resolve(), version_dir)).as_posix()
    return labels


__all__ = [
    "resolve_body_path",
    "record_body_path",
    "record_source_paths",
    "FIXED_BODY_NAMES",
]
