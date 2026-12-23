"""Critic discovery, loading, aggregation, and verdict computation.

This module is the "N parallel critics, one reviser" first-class primitive
for Anvil. It handles:

- **Discovery**: walking the filesystem for sibling critic dirs at the same
  versioned thread (``<thread>.{N}.<tag>/``).
- **Loading**: parsing a critic's ``_review.json`` against the canonical
  schema in ``anvil/lib/review_schema.py``.
- **Aggregation**: merging N ``Review`` objects into one
  ``AggregatedReview`` (mean-of-non-null per dimension, OR of critical
  flags, union of fixes).
- **Verdict**: deciding ADVANCE / REVISE / BLOCK from the aggregated total
  + critical flags.
- **Legacy adapter**: reading the memo prose triple
  (``verdict.md`` + ``scoring.md`` + ``comments.md``) and the ip-uspto
  hybrid (``_summary.md`` + ``findings.md`` + ``_meta.json``) and emitting
  a ``Review`` so existing skill output remains discoverable while the
  per-skill migration to ``_review.json`` is rolled out separately. The memo
  adapter uses the advance threshold the verdict states, then the one the
  review stamped in its own ``_meta.json`` (issue #1726). Either is used
  only when it exceeds the heaviest dimension and fits within the point
  pool. Otherwise the adapter falls back to the declared pool. An
  ip-uspto-shaped sibling that records ``audit_clean``
  without a scorecard loads as an ``unscored`` review (issue #1677).
  A failed audit raises one blocking flag. A clean audit raises none.

Discovery precedence: when a critic sibling directory contains both
``_review.json`` and one of the legacy file triples, the canonical JSON
always wins as the parsed payload. Whether the co-present prose is
*stale* is a separate question, and co-presence alone does not answer it
(issue #1327): several skills — ``paper-review`` is the reference case —
write the prose quadruple **and** ``_review.json`` together, atomically,
as one canonical output, because the two serve different consumers (a
reviser/human reads the prose; ``convergence`` and
``scorecard_check`` read the JSON). That shape is declared by the
``scorecard_kind`` discriminator in ``_meta.json`` (see
``anvil/lib/snippets/scorecard_kind.md``), so ``load_review`` treats
co-present prose as part of the same canonical write and stays silent
when BOTH hold:

1. ``_meta.json`` exists and declares a non-empty ``scorecard_kind`` —
   the dir was written by a schema-aware, post-migration command; and
2. the prose does not *contradict* ``_review.json`` — ``verdict.md``'s
   ``Total: X / Y`` and ``Decision: advance: true|false`` lines, when
   present, agree with the canonical ``total`` / ``verdict``.

A ``DeprecationWarning`` is emitted, on a per-sibling-dir basis, when
either condition fails (undeclared co-presence, or a hand-edited /
left-behind prose file that disagrees) and whenever a legacy adapter is
actually invoked (prose present *without* ``_review.json`` — the
un-migrated critic signal, which ``scorecard_kind`` does NOT suppress).

Aggregation rules
-----------------

For each rubric dimension:

- ``score``: mean of non-null per-critic scores, rounded to nearest int
  with round-half-to-even (Python ``round`` default). When no critic
  scored a dimension, the aggregated score is ``None`` and the dimension
  contributes 0 to the total.
- ``critical``: logical OR across critics.
- ``fix``: deduplicated union of non-null per-critic ``fix`` strings,
  joined by ``"; "`` for human readability.
- ``evidence_span``: first non-null span (in critic order).
- ``justification``: first non-null justification (in critic order).
- ``max``: required to be consistent across critics for a given dimension;
  a mismatch raises ``ValueError``.

Findings and critical flags are deduplicated by exact-string equality on
``(severity, dimension, rationale, suggested_fix)`` and
``(type, justification)`` respectively. This is intentionally
strict — two critics emitting *almost* the same finding will both surface,
so the reviser sees both phrasings.

The aggregate's ``threshold`` is the first non-null threshold among the
scoring reviews, in the order given. An ``unscored`` review's threshold is
used only when no scoring review has one (issue #1726), and the sum of
the dimension maxima when no review has one.

An aggregate without a scorecard returns REVISE unless a critical flag
requires BLOCK or NO-GO. An unscored critic can raise a flag before a
scoring review is available.

The aggregator is a **pure function** of ``list[Review]``. It does no
filesystem access. This makes the test surface small and the orchestrator
simple.

CLI entry-point
---------------

``python -m anvil.lib.critics <version_dir> [--expect review,s112,...]``

Prints the rubric-rule aggregate for a version directory: the critics
found, the per-dimension mean of non-null critic scores, the
sum-of-means total out of the rubric total, ``aggregate()``'s
per-dimension-rounded total and verdict when they differ, and the
advance threshold. A dimension with no non-null score prints as
``missing`` (never ``0``) and flags the total as partial; expected
critics without a sibling dir (via ``--expect``) are listed as missing.
This is the report an agent or human should read instead of summing
critic ``_summary.md`` subtotals, which double-count dimensions owned
jointly by two critics (ip-uspto-provisional dim 9 — issue #1498).
"""

from __future__ import annotations

import json
import re
import sys
import warnings
from itertools import chain
from pathlib import Path
from typing import TYPE_CHECKING, Iterable, Iterator, List, Optional, Tuple

if TYPE_CHECKING:
    from markdown_it.rules_block import StateBlock
    from markdown_it.tree import SyntaxTreeNode

from anvil.lib.review_schema import (
    AggregatedReview,
    CriticalFlag,
    Finding,
    Kind,
    Review,
    Score,
    Verdict,
)


CANONICAL_REVIEW_FILENAME = "_review.json"

# The critic-metadata sidecar carrying the ``scorecard_kind``
# discriminator (anvil/lib/snippets/scorecard_kind.md).
CRITIC_META_FILENAME = "_meta.json"

# Legacy file triples that the adapter recognizes.
LEGACY_MEMO_FILES = ("verdict.md", "scoring.md", "comments.md")
LEGACY_IP_USPTO_FILES = ("_summary.md", "findings.md", "_meta.json")


class CriticDiscoveryError(Exception):
    """A discovered critic dir does not contain any recognizable review."""


# ---------------------------------------------------------------------------
# Discovery
# ---------------------------------------------------------------------------


def discover_critics(version_dir: Path) -> List[Path]:
    """Return the list of critic sibling directories for a version dir.

    A critic sibling has the form ``<version_dir>.<tag>/`` for some tag
    (``review``, ``audit``, ``critic``, ``narrative``, ``market``, etc.)
    and contains either:

    - A canonical ``_review.json`` (preferred), OR
    - One of the legacy file triples that the adapter can read.

    Discovery is filesystem-only — this function does NOT parse the
    payload. Use ``load_review`` to parse a discovered dir.

    Parameters
    ----------
    version_dir:
        The version directory whose siblings to enumerate, e.g.
        ``Path("acme-seed.3")``. The siblings searched are in
        ``version_dir.parent`` matching the pattern
        ``<version_dir.name>.<tag>``.

    Returns
    -------
    List of paths to sibling critic directories, sorted by name.
    """
    version_dir = Path(version_dir)
    parent = version_dir.parent if version_dir.parent != Path("") else Path(".")
    base_name = version_dir.name
    prefix = f"{base_name}."

    candidates: List[Path] = []
    if not parent.exists():
        return candidates
    for child in sorted(parent.iterdir()):
        if not child.is_dir():
            continue
        if not child.name.startswith(prefix):
            continue
        # The version dir itself doesn't match because it has no trailing tag.
        tag = child.name[len(prefix):]
        if not tag or "." in tag:
            # Skip sub-versions like memo.3.1; tag must be a single segment.
            continue
        if _has_recognizable_review(child):
            candidates.append(child)
    return candidates


def _has_recognizable_review(critic_dir: Path) -> bool:
    if (critic_dir / CANONICAL_REVIEW_FILENAME).exists():
        return True
    if all((critic_dir / f).exists() for f in LEGACY_MEMO_FILES):
        return True
    if all((critic_dir / f).exists() for f in LEGACY_IP_USPTO_FILES):
        return True
    return False


# ---------------------------------------------------------------------------
# Loading (canonical + legacy adapter)
# ---------------------------------------------------------------------------


def load_review(critic_dir: Path) -> Review:
    """Parse and validate a critic dir into a ``Review``.

    Precedence:

    1. If ``_review.json`` exists, use it. Co-present prose files are a
       **canonical co-write** (no warning) when ``_meta.json`` declares a
       ``scorecard_kind`` and the prose does not contradict the JSON;
       otherwise they are treated as stale and a ``DeprecationWarning``
       is emitted. See the module docstring for the full contract
       (issue #1327).
    2. Else if the memo prose triple exists, run the memo legacy adapter
       and emit ``DeprecationWarning``.
    3. Else if the ip-uspto triple exists, run the ip-uspto legacy adapter
       and emit ``DeprecationWarning``. A sibling with no scorecard that
       records ``audit_clean`` comes back ``unscored`` with the audit's
       critical flag(s) (issue #1677).
    4. Else raise ``CriticDiscoveryError``.

    Raises ``pydantic.ValidationError`` on schema violation; raises
    ``CriticDiscoveryError`` when no recognizable payload is found;
    raises ``json.JSONDecodeError`` (a ``ValueError``) when
    ``_review.json`` is not syntactically valid JSON.

    Caller convention on a corrupt sidecar (issue #1335)
    ----------------------------------------------------

    ``load_review`` deliberately **raises** rather than degrading — it has
    no way to know whether its caller is allowed to proceed without the
    payload. Which of the two behaviors a caller wants is decided by what
    the loaded review *drives*:

    - **Verdict-bearing consumers raise** (do NOT wrap): the review gates
      a lifecycle decision, so silently dropping it would invert the
      decision rather than degrade it. ``operator_feedback.
      operator_blocking_flags`` (an unreadable operator sidecar must not
      read as "no blocking flags" and let the thread advance past a
      human's blocking feedback) and ``deslop/lib/orchestrate.
      aggregate_reviews`` (a dropped sidecar silently shifts the
      aggregated mean and loses critical flags) are the reference cases.
    - **Display / report consumers degrade** (catch and skip): the review
      only adds detail to a rendering, so one bad sibling must not blank
      the whole surface. ``skills/diff/lib/overlay.py`` (skip the sibling,
      render fewer notes) and ``skills/project-book/lib/collect.py``
      (score degrades to ``None``, audit state to ``"present"``) are the
      reference cases.

    ``scorecard_check.check_review_dir`` is a third shape: it is the
    *lint* whose entire job is reporting malformedness, so it converts
    every load failure into a ``parse_error`` finding instead of either
    raising or skipping.
    """
    critic_dir = Path(critic_dir)
    canonical = critic_dir / CANONICAL_REVIEW_FILENAME

    has_canonical = canonical.exists()
    has_memo_legacy = all(
        (critic_dir / f).exists() for f in LEGACY_MEMO_FILES
    )
    has_ip_uspto_legacy = all(
        (critic_dir / f).exists() for f in LEGACY_IP_USPTO_FILES
    )

    if has_canonical:
        with canonical.open() as fh:
            data = json.load(fh)
        if has_memo_legacy or has_ip_uspto_legacy:
            _warn_on_stale_co_present_prose(critic_dir, data)
        return Review.model_validate(data)

    if has_memo_legacy:
        warnings.warn(
            f"{critic_dir}: reading legacy memo prose triple "
            f"({', '.join(LEGACY_MEMO_FILES)}). Migrate this critic to "
            f"write {CANONICAL_REVIEW_FILENAME}.",
            DeprecationWarning,
            stacklevel=2,
        )
        return _adapt_memo_legacy(critic_dir)

    if has_ip_uspto_legacy:
        warnings.warn(
            f"{critic_dir}: reading legacy ip-uspto triple "
            f"({', '.join(LEGACY_IP_USPTO_FILES)}). Migrate this critic "
            f"to write {CANONICAL_REVIEW_FILENAME}.",
            DeprecationWarning,
            stacklevel=2,
        )
        return _adapt_ip_uspto_legacy(critic_dir)

    raise CriticDiscoveryError(
        f"{critic_dir}: no recognizable review payload (neither "
        f"{CANONICAL_REVIEW_FILENAME} nor a known legacy triple)."
    )


# --- Canonical co-write vs stale prose (issue #1327) ------------------------


def _warn_on_stale_co_present_prose(critic_dir: Path, data: object) -> None:
    """Emit a ``DeprecationWarning`` iff co-present prose looks stale.

    Called only when ``_review.json`` AND at least one legacy file
    triple are present in ``critic_dir``. Silence (the canonical
    co-write case, e.g. every ``paper-review`` output) requires the dir
    to be *declared* schema-aware via ``_meta.json.scorecard_kind`` AND
    the prose to carry no field that contradicts ``data``.

    ``data`` is the **raw** parsed JSON, read before
    ``Review.model_validate`` runs, so it is not yet known to be an
    object. A syntactically-valid non-object payload (``[]``, ``"x"``,
    ``null``, ``3``) is passed over silently (issue #1335) for two
    reasons: a staleness verdict is meaningless against a payload that
    declares no comparable field and is about to fail validation anyway,
    and probing one raises ``AttributeError`` from the ``.get`` calls in
    :func:`_prose_contradicts_canonical` — replacing the
    ``ValidationError`` the caller should have seen.
    """
    if not isinstance(data, dict):
        return
    contradiction = _prose_contradicts_canonical(critic_dir, data)
    if contradiction is not None:
        warnings.warn(
            f"{critic_dir}: co-present prose disagrees with "
            f"{CANONICAL_REVIEW_FILENAME} ({contradiction}); using "
            f"{CANONICAL_REVIEW_FILENAME} as canonical and treating the "
            f"prose files as stale.",
            DeprecationWarning,
            stacklevel=3,
        )
        return
    if not _declares_scorecard_kind(critic_dir):
        warnings.warn(
            f"{critic_dir}: both {CANONICAL_REVIEW_FILENAME} and legacy "
            f"prose files are present, and no {CRITIC_META_FILENAME} "
            f"scorecard_kind declares the prose as part of a canonical "
            f"co-write; using {CANONICAL_REVIEW_FILENAME} as canonical "
            f"and treating legacy files as stale.",
            DeprecationWarning,
            stacklevel=3,
        )


def _declares_scorecard_kind(critic_dir: Path) -> bool:
    """True when ``_meta.json`` declares a non-empty ``scorecard_kind``.

    Presence of the discriminator is the marker that the directory was
    written by a schema-aware command post-migration (the field is a
    required output for every critic sibling per
    ``anvil/lib/snippets/scorecard_kind.md``), so co-present prose is by
    design rather than left over. A missing, unreadable, or
    discriminator-less ``_meta.json`` is treated as *undeclared* — the
    genuine "nobody has touched this since before the migration" signal.
    """
    meta_path = critic_dir / CRITIC_META_FILENAME
    if not meta_path.exists():
        return False
    try:
        meta = json.loads(meta_path.read_text())
    except (OSError, ValueError):  # ValueError covers JSONDecodeError
        return False
    if not isinstance(meta, dict):
        return False
    kind = meta.get("scorecard_kind")
    return isinstance(kind, str) and bool(kind.strip())


def _prose_contradicts_canonical(critic_dir: Path, data: dict) -> Optional[str]:
    """Describe a ``verdict.md`` vs ``_review.json`` disagreement, else None.

    A cheap probe, deliberately NOT a full ``_adapt_memo_legacy`` run:
    one file read plus the two public ``verdict.md`` field parsers. Only
    ``verdict.md`` is compared. ``_summary.md``'s JSON-in-markdown blocks
    are intentionally excluded — their shape is skill-specific (the paper
    skill's first block is the rubric *pool*, ``"total": 44``, not the
    scorecard's earned total), so they are not machine-comparable across
    skills without false positives.

    Fields are compared only when BOTH sides declare them; an absent or
    unparseable prose field is "no evidence", never a disagreement.
    """
    verdict_path = critic_dir / "verdict.md"
    if not verdict_path.exists():
        return None
    try:
        text = verdict_path.read_text()
    except OSError:
        return None

    canonical_total = data.get("total")
    prose_total, _ = parse_memo_verdict_total(text)
    if (
        isinstance(prose_total, int)
        and isinstance(canonical_total, int)
        and prose_total != canonical_total
    ):
        return (
            f"verdict.md declares Total {prose_total}, "
            f"{CANONICAL_REVIEW_FILENAME} declares total {canonical_total}"
        )

    prose_advance = parse_memo_verdict_decision(text)
    canonical_advance = _advance_from_verdict(data.get("verdict"))
    if (
        prose_advance is not None
        and canonical_advance is not None
        and prose_advance != canonical_advance
    ):
        return (
            f"verdict.md declares advance: {str(prose_advance).lower()}, "
            f"{CANONICAL_REVIEW_FILENAME} declares verdict "
            f"{data.get('verdict')}"
        )
    return None


def _advance_from_verdict(raw: object) -> Optional[bool]:
    """Map a raw ``_review.json`` verdict value to an advance decision.

    Returns ``None`` for an absent or non-decisive verdict (including
    ``STALLED``, which says nothing about whether the artifact advances).
    """
    if not isinstance(raw, str):
        return None
    value = raw.strip().upper().replace("-", "_")
    if value == Verdict.ADVANCE.value:
        return True
    if value in {Verdict.REVISE.value, Verdict.BLOCK.value, Verdict.NO_GO.value}:
        return False
    return None


# --- Memo legacy adapter ----------------------------------------------------

# Match the markdown scoring table row format used by memo and paper:
# | # | Dimension | Weight | Score | Justification |
#
# The weight/score cells tolerate surrounding markdown emphasis
# (``**5**``, ``*5*``, ``__5__``) — a reviewer bolding the score column
# for emphasis is natural markdown and must not silently drop the row
# (issue #912). ``_strip_emphasis`` removes the markers once matched;
# widening the digit alternation itself (rather than pre-stripping the
# whole cell) keeps the header/separator-row rejection behavior intact.
_MEMO_SCORE_ROW = re.compile(
    r"^\s*\|\s*(?P<num>\d+)\s*\|"
    r"\s*(?P<dim>[^|]+?)\s*\|"
    r"\s*(?P<weight>[*_]{0,2}\d+[*_]{0,2})\s*\|"
    r"\s*(?P<score>[*_]{0,2}(?:\d+|null|N/A|n/a|-)[*_]{0,2})\s*\|"
    r"\s*(?P<just>.*?)\s*\|\s*$"
)

# Verdict.md fields we extract from prose. The label side already
# tolerated emphasis (``\*?\*?Total\*?\*?``); the value side now does
# too (``**Total**: **44**/44``, `` `advance: **true**` ``) — issue #912.
_MEMO_TOTAL = re.compile(
    r"\*?\*?Total\*?\*?:\s*`?[*_]{0,2}(\d+)[*_]{0,2}`?"
    r"\s*/\s*[*_]{0,2}(\d+)[*_]{0,2}",
    re.IGNORECASE,
)
_MEMO_DECISION = re.compile(
    r"\*?\*?Decision\*?\*?:\s*`?advance:\s*[*_]{0,2}(true|false)[*_]{0,2}`?",
    re.IGNORECASE,
)
# NO-GO verdict line (issue #559) — surfaced when a memo-review writes the
# NO-GO shape into verdict.md (see memo SKILL.md §"NO-GO terminal state").
# Recognizes either ``**Verdict**: NO-GO`` or ``Verdict: NO-GO`` (with or
# without bold markers), matched case-insensitively. The dash variant
# matches both ``NO-GO`` (canonical) and ``NO_GO`` (defensive).
_MEMO_NO_GO_VERDICT = re.compile(
    r"\*?\*?Verdict\*?\*?:\s*`?NO[-_]GO`?", re.IGNORECASE
)
_MEMO_FLAG_NOT_RAISED = re.compile(
    r"^[*_`]*not\s+raised\b", re.IGNORECASE
)
# Match within one Markdown line, so a label cannot borrow the previous
# field's value. A period after a whole number can end a sentence.
_MEMO_THRESHOLD_GAP = r"[\s`*_]*"
# Consume a whole numerator and its optional point-pool denominator together.
# The trailing guard prevents backtracking into an invalid fraction.
_MEMO_THRESHOLD_POINTS = (
    r"(?P<value>\d+)(?!\d|\.\d)"
    rf"(?:{_MEMO_THRESHOLD_GAP}/{_MEMO_THRESHOLD_GAP}\d+(?!\d|\.\d))?"
    rf"(?!{_MEMO_THRESHOLD_GAP}/{_MEMO_THRESHOLD_GAP}\d)"
)
# After a point value, accept only field punctuation, a points unit or a
# tier qualifier. This excludes counts ("3 of 9 reviewers"), percentages
# and other units consistently for every label-first spelling.
_MEMO_THRESHOLD_POINT_END = (
    rf"(?!{_MEMO_THRESHOLD_GAP}\(\s*(?:%|percent\b|reviewers?\b|votes?\b|of\s+\d))"
    rf"(?={_MEMO_THRESHOLD_GAP}(?:$|[(),;/|.!?·–—-]"
    r"|(?:points?|for|or|and|vs|to|customer-facing|general(?:-work)?|audit[-\s]?grade)\b"
    r"|does\s+not\s+apply\b))"
)
_MEMO_THRESHOLD_SEPARATOR = (
    rf"(?:(?::|is\b){_MEMO_THRESHOLD_GAP}(?:≥|>=)?|≥|>=)"
)
_MEMO_THRESHOLD_LABEL_FIRST = re.compile(
    r"(?<!\w)[*_`]*(?:advance|audit[-\s]?grade|general-work|customer-facing)\s+threshold"
    rf"{_MEMO_THRESHOLD_GAP}{_MEMO_THRESHOLD_SEPARATOR}{_MEMO_THRESHOLD_GAP}"
    rf"{_MEMO_THRESHOLD_POINTS}{_MEMO_THRESHOLD_POINT_END}",
    re.IGNORECASE,
)
_MEMO_THRESHOLD_NUMBER_FIRST = re.compile(
    # In ``39/44`` the cutoff is the numerator; never start after the slash.
    rf"(?<![\w./])(?<!/ ){_MEMO_THRESHOLD_POINTS}{_MEMO_THRESHOLD_GAP}"
    # A preceding comparison can describe a cutoff (``< 35 advance threshold``).
    # A comparison after the number would instead compare a score to the cutoff.
    r"(?:advance|audit[-\s]?grade)\s+threshold_{0,2}\b"
    # A label with its own value belongs to the next field.
    rf"(?!{_MEMO_THRESHOLD_GAP}{_MEMO_THRESHOLD_SEPARATOR}{_MEMO_THRESHOLD_GAP}\d)",
    re.IGNORECASE,
)
# An alternative shares the original label until the field ends. Match
# alternatives before boundaries so semicolons and slashes can continue a
# tier list. A numeric fraction has already been consumed as one value.
_MEMO_THRESHOLD_JOINER = r"\bor\b|\band\b|\bvs\b\.?|\bto\b|[,;/–—-]"
_MEMO_THRESHOLD_RANGE_TAIL = re.compile(
    rf"{_MEMO_THRESHOLD_GAP}(?:[-–]|to\b){_MEMO_THRESHOLD_GAP}\d",
    re.IGNORECASE,
)
_MEMO_THRESHOLD_FIELD_TOKEN = re.compile(
    rf"(?:{_MEMO_THRESHOLD_JOINER}){_MEMO_THRESHOLD_GAP}(?:≥|>=)?{_MEMO_THRESHOLD_GAP}"
    rf"{_MEMO_THRESHOLD_POINTS}{_MEMO_THRESHOLD_POINT_END}"
    # A new count field such as "; 4 (quorum of reviewers)" is independent.
    rf"(?!{_MEMO_THRESHOLD_GAP}\(\s*(?:a\s+)?quorum\b)"
    r"|[();|·—]|[.!?](?=[`*_]*(?:\s|$))",
    re.IGNORECASE,
)
# A number-first match must not consume the second number in a count.
_MEMO_THRESHOLD_COUNT_PREFIX = re.compile(
    rf"\d+{_MEMO_THRESHOLD_GAP}of{_MEMO_THRESHOLD_GAP}$", re.IGNORECASE
)
# A number-first label (``≥35 or ≥39 advance threshold``) can follow the
# first of its alternatives, which a scan from the label would not see.
_MEMO_THRESHOLD_PRECEDING = re.compile(
    rf"(?<![\w./])(?<!/ )(?P<marker>(?:≥|>=|[(\[]){_MEMO_THRESHOLD_GAP})?"
    rf"{_MEMO_THRESHOLD_POINTS}{_MEMO_THRESHOLD_POINT_END}"
    r"[^();|,\d.!?·–—]*(?:\([^()]*\)\s*)?"
    rf"(?P<joiner>{_MEMO_THRESHOLD_JOINER}){_MEMO_THRESHOLD_GAP}"
    rf"(?:(?:≥|>=){_MEMO_THRESHOLD_GAP})?$",
    re.IGNORECASE,
)
# A bare threshold can annotate a complete field, as in AX101's
# "Advance: true** (threshold ≥39, customer-facing tier)".
_MEMO_SCORE_FIELD = re.compile(
    # A score counts only as the overall one: ``Dimension 5 score`` does not.
    rf"(?:\btotal(?:[\s*`_]+score)?|\b(?:overall|weighted)[\s*`_]+score|^[-+#>|\s*`_]*score)"
    rf"[\s:*`_]*\d+(?:{_MEMO_THRESHOLD_GAP}/{_MEMO_THRESHOLD_GAP}\d+)?"
    rf"|\badvance{_MEMO_THRESHOLD_GAP}:{_MEMO_THRESHOLD_GAP}(?:true|false)"
    r"|\brubric\b(?:[\s:*_]*`[^`]+`)?",
    re.IGNORECASE,
)
_MEMO_BARE_THRESHOLD = re.compile(
    r"(?:^|[\s`*_)]*[(,;|])"
    rf"{_MEMO_THRESHOLD_GAP}threshold{_MEMO_THRESHOLD_GAP}(?:≥|>=)"
    rf"{_MEMO_THRESHOLD_GAP}{_MEMO_THRESHOLD_POINTS}{_MEMO_THRESHOLD_POINT_END}",
    re.IGNORECASE,
)


def _adapt_memo_legacy(critic_dir: Path) -> Review:
    """Bridge: read verdict.md + scoring.md + comments.md into a Review."""
    verdict_md = (critic_dir / "verdict.md").read_text()
    scoring_md = (critic_dir / "scoring.md").read_text()
    comments_md = (critic_dir / "comments.md").read_text()

    total, pool = parse_memo_verdict_total(verdict_md)
    scores = parse_memo_scoring_table(scoring_md)
    heaviest_weight = max((score.max for score in scores), default=None)
    # A verdict that states the cutoff it was decided against is compared
    # to that cutoff. Failing that, the review is held to the cutoff it
    # stamped in its own ``_meta.json`` (issue #1726), and then to the
    # point pool. A cutoff from either source is passed over when it is
    # above the pool, which no total could ever meet, or no heavier than
    # a single dimension, which is a bar on each dimension rather than a
    # cutoff the artifact's total is held to.
    threshold = pool
    for cutoff in (
        parse_memo_verdict_threshold(verdict_md),
        _stamped_advance_threshold(critic_dir),
    ):
        if (
            cutoff is not None
            and (pool is None or cutoff <= pool)
            and (heaviest_weight is None or cutoff > heaviest_weight)
        ):
            threshold = cutoff
            break
    advance = parse_memo_verdict_decision(verdict_md)
    critical_flags = _parse_memo_critical_flags(verdict_md)
    no_go = bool(_MEMO_NO_GO_VERDICT.search(verdict_md))

    findings = _parse_memo_comments(comments_md)

    # Derive verdict using the canonical decision rule, but defer to the
    # parsed "advance" hint when the rule would require info we don't have.
    # NO-GO (issue #559) takes precedence over every other path: the prose
    # ``**Verdict**: NO-GO`` line is the load-bearing signal that the
    # evaluator concluded the thesis itself fails.
    if no_go:
        verdict = Verdict.NO_GO
    elif critical_flags:
        verdict = Verdict.BLOCK
    elif total is not None and threshold is not None:
        verdict = Verdict.ADVANCE if total >= threshold else Verdict.REVISE
    elif advance is True:
        verdict = Verdict.ADVANCE
    elif advance is False:
        verdict = Verdict.REVISE
    else:
        verdict = None  # type: ignore[assignment]

    return Review(
        schema_version="1",
        kind=Kind.JUDGMENT,
        version_dir=_infer_version_dir(critic_dir),
        critic_id=_infer_critic_id(critic_dir),
        scores=scores,
        findings=findings,
        critical_flags=critical_flags,
        total=total,
        threshold=threshold,
        verdict=verdict,
    )


def _stamped_advance_threshold(critic_dir: Path) -> Optional[int]:
    """Return the ``advance_threshold`` a sibling stamped in ``_meta.json``.

    A review written before per-review stamping has no ``_meta.json`` or
    no such field. That, an unreadable or non-object file, and a value
    that is not a whole number all return ``None``.
    """
    try:
        meta = json.loads((critic_dir / CRITIC_META_FILENAME).read_text())
    except (OSError, ValueError):  # ValueError covers JSONDecodeError
        return None
    if not isinstance(meta, dict):
        return None
    stamp = meta.get("advance_threshold")
    if isinstance(stamp, bool) or not isinstance(stamp, int):
        return None
    return stamp


def parse_memo_verdict_total(text: str) -> Tuple[Optional[int], Optional[int]]:
    """Parse ``Total: X/Y`` from memo verdict.md prose.

    Returns ``(total, denominator)`` where the denominator is the declared
    point pool (e.g. the ``44`` in ``41/44``), or ``(None, None)`` when no
    total line is found. Public per issue #392 — consumed by
    ``anvil/lib/scorecard_check.py`` in addition to the legacy adapter.
    """
    m = _MEMO_TOTAL.search(text)
    if not m:
        return None, None
    return int(m.group(1)), int(m.group(2))


def _memo_threshold_field_values(line: str, match: re.Match[str]) -> Iterable[Optional[int]]:
    """Yield point cutoffs, or None for a range without a selected cutoff."""
    if _MEMO_THRESHOLD_RANGE_TAIL.match(line, match.end()):
        yield None
        return
    yield int(match["value"])
    depth = 0
    opened_at = 0
    for token in _MEMO_THRESHOLD_FIELD_TOKEN.finditer(line, match.end()):
        if token[0] == "(":
            # A tier can have a parenthetical qualifier before the next tier.
            depth += 1
            opened_at = token.end()
        elif token[0] == ")" and depth:
            depth -= 1
        elif depth == 0:
            if token["value"] is None:
                break
            yield int(token["value"])
        elif token["value"] and not line[opened_at : token.start()].strip(" \t`*_"):
            # ``35 (or 39 for ...)``: a parenthetical that opens with a
            # joiner continues the list; a count inside one does not.
            yield int(token["value"])


def parse_memo_verdict_threshold(text: str) -> Optional[int]:
    """Parse an explicitly stated numeric advance threshold from verdict.md.

    A verdict that names the cutoff it was decided against —
    ``(threshold ≥39, customer-facing tier)``, ``(advance threshold ≥35)``,
    ``(≥ 35 advance threshold)`` — yields that number, in either word
    order. Where ``parse_memo_verdict_total``'s second element is the
    declared point pool, this is the cutoff a total is compared against.

    Returns ``None`` when no cutoff is stated, and when the text states two
    different ones — which applies is not decided here, so the caller keeps
    its fallback. Prose that merely uses the word ``threshold`` (another
    kind of threshold, an identifier, a heading), ranges, decimals,
    percentages and reviewer counts all read as "not stated".
    """
    values: set[Optional[int]] = set()
    for line in text.splitlines():
        line = line.lstrip()
        # Try bare annotations only at the start or directly after a known
        # field. Intervening prose can introduce an unrelated quorum cutoff.
        score_fields = list(_MEMO_SCORE_FIELD.finditer(line))
        annotation_starts = [0]
        annotation_starts.extend(m.end() for m in score_fields)
        for pattern in (_MEMO_THRESHOLD_LABEL_FIRST, _MEMO_THRESHOLD_NUMBER_FIRST):
            for match in pattern.finditer(line):
                # Skip cutoff matches that consume a number from a score field.
                if any(field.start() <= match.start() < field.end() for field in score_fields):
                    continue
                if (
                    pattern is _MEMO_THRESHOLD_NUMBER_FIRST
                    and _MEMO_THRESHOLD_COUNT_PREFIX.search(line[: match.start("value")])
                ):
                    continue
                values.update(_memo_threshold_field_values(line, match))
                annotation_starts.append(match.end())
                if pattern is not _MEMO_THRESHOLD_NUMBER_FIRST:
                    continue
                prior = _MEMO_THRESHOLD_PRECEDING.search(line[: match.start()])
                # A bare comma joins cutoffs only after a marked or
                # field-opening number, so a preceding score is not one.
                if (
                    prior
                    and (prior["marker"] or prior["joiner"] not in (",", "/"))
                    and not any(
                        field.start() <= prior.start("value") < field.end()
                        for field in score_fields
                    )
                ):
                    values.add(int(prior["value"]))
        for start in annotation_starts:
            while match := _MEMO_BARE_THRESHOLD.match(line, start):
                values.update(_memo_threshold_field_values(line, match))
                start = match.end()
    if len(values) != 1:
        return None
    return values.pop()


def parse_memo_verdict_decision(text: str) -> Optional[bool]:
    """Parse ``Decision: advance: true|false`` from memo verdict.md prose.

    Returns ``None`` when no decision line is found. Public per issue
    #392 — consumed by ``anvil/lib/scorecard_check.py`` in addition to
    the legacy adapter.
    """
    m = _MEMO_DECISION.search(text)
    if not m:
        return None
    return m.group(1).lower() == "true"


def parse_memo_verdict_no_go(text: str) -> bool:
    """Return True when ``verdict.md`` prose carries a ``**Verdict**: NO-GO`` line.

    Public per issue #559 — consumed by the ``memo-revise`` pre-check at
    `anvil/skills/memo/commands/memo-revise.md` step 4 to refuse to run
    against a NO-GO terminal thread, and by the orchestrator's state
    derivation to surface the NO-GO state. The terminal-sink semantics
    are documented at `anvil/skills/memo/SKILL.md` §"NO-GO terminal state".
    """
    return bool(_MEMO_NO_GO_VERDICT.search(text))


def parse_memo_verdict_kill_rationale(text: str) -> Optional[str]:
    """Extract the kill-rationale paragraph from a NO-GO ``verdict.md``.

    The NO-GO ``verdict.md`` shape (see memo SKILL.md §"NO-GO terminal
    state") carries a ``## Kill rationale`` heading followed by a
    one-paragraph rationale. This function returns the rationale text
    when both the ``Verdict: NO-GO`` line AND the heading are present;
    ``None`` otherwise. Used by ``memo-revise`` to surface the rationale
    in the refusal message.
    """
    if not parse_memo_verdict_no_go(text):
        return None
    # Find the heading and capture text up to the next heading (or EOF).
    heading_re = re.compile(
        r"^#+\s*Kill\s+rationale\s*$", re.IGNORECASE | re.MULTILINE
    )
    m = heading_re.search(text)
    if not m:
        return None
    rest = text[m.end():]
    # Stop at the next heading.
    next_heading = re.search(r"^#+\s+\S", rest, re.MULTILINE)
    body = rest[: next_heading.start()] if next_heading else rest
    body = body.strip()
    return body or None


def _parse_memo_critical_flags(text: str) -> List[CriticalFlag]:
    """Extract critical flags from verdict.md.

    The memo verdict.md format lists each flag as a markdown bullet under a
    ``## Critical flags`` heading (or similar). We extract any non-empty
    bullet under such a section as a CriticalFlag with type=tag,
    justification=full bullet text.

    A bullet whose disposition — the text after its ``label:`` colon —
    opens with the explicit phrase ``not raised`` records a flag type the
    reviewer checked and did not raise (issue #1650); it yields no flag.
    """
    flags: List[CriticalFlag] = []
    # Find a critical-flags section heading.
    lines = text.splitlines()
    in_section = False
    for line in lines:
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith("#"):
            in_section = bool(re.search(r"critical\s+flags?", stripped, re.I))
            continue
        if not in_section:
            continue
        # Bullet under critical-flags section.
        if stripped.startswith(("- ", "* ")):
            body = stripped[2:].strip()
            if _MEMO_FLAG_NOT_RAISED.match(_flag_disposition(body)):
                continue
            # Try to extract a leading "**type**:" or "type:" prefix.
            tag_match = re.match(
                r"\*?\*?(?P<tag>[\w\- ]+?)\*?\*?\s*[:\-]\s*(?P<body>.+)$",
                body,
            )
            if tag_match:
                tag = tag_match.group("tag").strip().lower().replace(" ", "_")
                justification = tag_match.group("body").strip()
            else:
                tag = "unspecified"
                justification = body
            flags.append(
                CriticalFlag(type=tag, justification=justification)
            )
    return flags


def _flag_disposition(body: str) -> str:
    """Return the disposition text of a critical-flag bullet (issue #1650).

    The disposition follows the bullet's ``label:`` colon; a bullet with
    no colon is all disposition.
    """
    _, sep, disposition = body.partition(":")
    return disposition.strip() if sep else body


def _strip_emphasis(cell: str) -> str:
    """Strip surrounding markdown emphasis markers from a table cell.

    Handles ``**5**``, ``*5*``, and ``__5__`` (issue #912) — a reviewer
    bolding the Weight/Score column for visual emphasis is natural
    markdown and must not prevent the numeric value underneath from
    being parsed. ``str.strip`` removes any run of ``*``/``_`` from
    either end, which is safe here because the capturing regex already
    constrains the cell to at most a handful of leading/trailing
    emphasis characters around a digit run or keyword.
    """
    return cell.strip().strip("*_")


def parse_memo_scoring_table(text: str) -> List[Score]:
    """Parse the memo ``scoring.md`` markdown table into ``Score`` rows.

    Recognizes the ``| # | Dimension | Weight | Score | Justification |``
    row shape, tolerating markdown emphasis around the Weight/Score cells
    (``**5**``, ``*5*``, ``__5__`` — issue #912) so a reviewer's natural
    emphasis on the score column does not silently drop the row. Raises
    ``pydantic.ValidationError`` when a parsed row violates the ``Score``
    bounds contract (score > weight, negative score). Public per issue
    #392 — consumed by ``anvil/lib/scorecard_check.py`` in addition to
    the legacy adapter.
    """
    scores: List[Score] = []
    for line in text.splitlines():
        m = _MEMO_SCORE_ROW.match(line)
        if not m:
            continue
        dim = m.group("dim").strip()
        # Skip the table header (where the "score" cell would be the word
        # "Score") and the separator row (which the regex won't match
        # because the cells are `---`, not digits/null).
        if dim.lower() == "dimension":
            continue
        weight = int(_strip_emphasis(m.group("weight")))
        raw_score = _strip_emphasis(m.group("score")).lower()
        if raw_score in {"null", "n/a", "-"}:
            score_val: Optional[int] = None
        else:
            score_val = int(raw_score)
        justification = m.group("just").strip() or None
        scores.append(
            Score(
                dimension=dim,
                score=score_val,
                max=weight,
                critical=False,
                justification=justification,
            )
        )
    return scores


def _parse_memo_comments(text: str) -> List[Finding]:
    """Extract findings from comments.md.

    Memo comments.md groups comments by severity within sub-sections. We
    extract any bullet that starts with a ``**<severity>**:`` prefix and
    use the rest as the rationale; suggested_fix defaults to the rationale
    when no separate fix is given.
    """
    findings: List[Finding] = []
    severity_re = re.compile(
        r"^\s*[-*]\s*\*\*(?P<sev>blocker|major|minor|nit)\*\*\s*:\s*(?P<body>.+)$",
        re.IGNORECASE,
    )
    current_dim: Optional[str] = None
    for line in text.splitlines():
        heading = re.match(r"^##+\s+(.+)$", line)
        if heading:
            current_dim = heading.group(1).strip() or None
            continue
        m = severity_re.match(line)
        if not m:
            continue
        sev = m.group("sev").lower()
        body = m.group("body").strip()
        findings.append(
            Finding(
                severity=sev,  # type: ignore[arg-type]
                dimension=current_dim,
                rationale=body,
                suggested_fix=body,
            )
        )
    return findings


# Backwards-compat aliases for the pre-#392 private names. New consumers
# should import the public names above.
_parse_memo_verdict_total = parse_memo_verdict_total
_parse_memo_verdict_decision = parse_memo_verdict_decision
_parse_memo_scoring_table = parse_memo_scoring_table


# --- ip-uspto legacy adapter ------------------------------------------------

# Older provisional scorecards use a bare JSON null for unowned dimensions.
# The versioned rubric still assigns each of those dimensions a maximum.
_PROVISIONAL_V1_WEIGHTS = {
    "1": 8, "2": 6, "3": 5, "4": 5, "5": 4,
    "6": 5, "7": 3, "8": 3, "9": 6,
}


_TABLE_DELIMITER = re.compile(
    r"[ ]{0,3}\|?(?:[ \t]*:?-+:?[ \t]*\|)+[ \t]*:?-+:?[ \t]*\|?[ \t]*"
)


def _summary_parts(text: str) -> tuple[Iterator[dict], str]:
    """Read JSON fences and table-bearing paragraphs in document order.

    CommonMark resolves list indentation and fence boundaries. Keep raw
    paragraph text for the legacy scorecard reader, which also accepts
    consecutive tables without intervening blank lines.
    """
    try:
        from markdown_it import MarkdownIt
    except ModuleNotFoundError as exc:
        if exc.name != "markdown_it":
            raise
        raise ModuleNotFoundError(
            "Legacy critic summaries require markdown-it-py. For a copy install, "
            "run 'uv sync --project .anvil' from the consumer root.",
            name=exc.name,
        ) from exc

    tokens = MarkdownIt("commonmark").disable("inline").parse(text)
    objects = []
    paragraphs = []
    quote_depth = 0
    for i, token in enumerate(tokens):
        if token.type in {"blockquote_open", "blockquote_close"}:
            quote_depth += token.nesting
        elif not quote_depth:
            if token.type == "fence" and token.info.split()[:1] == ["json"]:
                body = token.content.strip()
                if body.startswith("{") and body.endswith("}"):
                    objects.append(body)
            elif token.type == "inline" and tokens[i - 1].type == "paragraph_open":
                paragraphs.append(token.content)
    return (json.loads(body) for body in objects), "\n\n".join(paragraphs)


def _parse_summary_scorecard(text: str) -> List[Score]:
    """Read rows under a rubric-table header in a mixed-content summary."""
    rows = []
    in_scorecard = False
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if i and _TABLE_DELIMITER.fullmatch(line):
            header = lines[i - 1].strip().strip("|").split("|")
            columns = [_strip_emphasis(cell).lower() for cell in header]
            in_scorecard = len(columns) == 5 and columns[1:4] == ["dimension", "weight", "score"]
        elif not line.lstrip().startswith("|"):
            in_scorecard = False
        elif in_scorecard:
            rows.append(line)
    return parse_memo_scoring_table("\n".join(rows))


def _adapt_ip_uspto_legacy(critic_dir: Path) -> Review:
    """Bridge: read _summary.md + findings.md + _meta.json into a Review."""
    summary_md = (critic_dir / "_summary.md").read_text()
    findings_md = (critic_dir / "findings.md").read_text()
    meta = json.loads((critic_dir / "_meta.json").read_text())

    # _summary.md typically contains a JSON-in-markdown block with a
    # "dimensions" map; we extract that block and treat each key as a
    # dimension.
    json_blocks, paragraphs = _summary_parts(summary_md)
    summary_data = next(json_blocks, {})

    scores = _parse_ip_uspto_dimensions(summary_data, meta.get("rubric_id"))
    if not scores:
        # Table-shaped machine-summary (the ip-uspto-provisional shape:
        # one ```json rubric block whose "dimensions" is a COUNT, plus a
        # 5-column scorecard table) — reuse the memo table parser
        # (issue #1498).
        scores = _parse_summary_scorecard(paragraphs)

    # ip-uspto's _summary.md typically does not carry total/threshold; the
    # aggregator computes total downstream. We do not invent values. When
    # the rubric block or _meta.json DECLARES an advance_threshold
    # (per-review version stamping, issue #346), echo it so the aggregate
    # report can print the real gate.
    threshold = summary_data.get("advance_threshold")
    if threshold is None:
        threshold = meta.get("advance_threshold")

    if not scores:
        # No scorecard at all: an audit sibling records a verdict, not
        # rubric dimensions (issue #1677). Bridge the verdict instead of
        # emitting an invalid empty scorecard.
        audit_clean = _read_audit_clean(critic_dir, chain([summary_data], json_blocks))
        if audit_clean is not None:
            return _adapt_unscored_audit(
                critic_dir, meta, findings_md, threshold, audit_clean
            )

    critical_flags = _parse_ip_uspto_critical_flags(summary_data)
    findings = _parse_ip_uspto_findings(findings_md)

    return Review(
        schema_version="1",
        kind=Kind.JUDGMENT,
        version_dir=_infer_version_dir(critic_dir),
        critic_id=meta.get("critic", _infer_critic_id(critic_dir)),
        model=meta.get("model"),
        scores=scores,
        findings=findings,
        critical_flags=critical_flags,
        threshold=threshold,
    )


# Match a whole rendered field line after Markdown resolves its container
# and inline formatting, including the audit commands' bold and code spellings.
_AUDIT_CLEAN_LINE = re.compile(
    r"^[ \t]*audit_clean[ \t]*:[ \t]*(true|false)\.?[ \t]*$",
    re.IGNORECASE | re.MULTILINE,
)
_AUDIT_COUNT_LINE = re.compile(
    r"[ \t]*(?:critical[ \t]+flags|major[ \t]+findings)[ \t]*:[ \t]*(?:[0-9]+|none)\.?[ \t]*",
    re.IGNORECASE,
)
_VERDICT_FIELD_LABEL = re.compile(r"[ \t]*[\w-]+(?:[ \t]+[\w-]+)*[ \t]*:")
_VERDICT_HEADING = re.compile(r"(?:(current)[ \t]+)?verdict[ \t]*:?", re.IGNORECASE)
_AUDIT_NOTES_HEADING = re.compile(r"notes?\b", re.IGNORECASE)
_AUDIT_HISTORY_HEADING = re.compile(
    r"(?:history|historical|previous|prior|earlier|(?:audit|verdict)[ \t]+history)\b",
    re.IGNORECASE,
)

# CriticalFlag type the adapter raises for ``audit_clean: false``. The
# prose records only that at least one audit flag fired, not which, so
# the flag points at the sibling's verdict.md for the list.
AUDIT_NOT_CLEAN_FLAG_TYPE = "audit_not_clean"


def _verdict_fence(state: StateBlock, start: int, end: int, silent: bool) -> bool:
    """Skip a fenced example. A stray opener in a legacy verdict hides only itself."""
    from markdown_it.rules_block import fence

    if not fence(state, start, end, silent):
        return False
    if not silent:
        token = state.tokens[-1]
        # CommonMark includes the opener and any closer in the source map,
        # but only the intervening lines in content (input is newline-terminated).
        if state.line - start == 1 + token.content.count("\n"):
            state.line = start + 1
            token.map = [start, state.line]
            token.content = ""
    return True


def _verdict_text(inline: SyntaxTreeNode) -> str:
    """Read the paragraph or heading's field text, including explicit inline code."""
    parts = []
    for child in inline.children:
        if child.type in {"text", "code_inline"}:
            parts.append(child.content)
        elif child.type in {"em", "strong"}:
            parts.append(_verdict_text(child))
        elif child.type == "softbreak":
            # CommonMark normalizes source newlines. Keep soft breaks distinct
            # until we know whether they wrap text or separate verdict fields.
            parts.append("\r")
        elif child.type == "hardbreak":
            parts.append("\n")
        elif child.type == "html_inline" and child.content.startswith("<!--"):
            continue
        else:
            # Links, images and other markup aren't field declarations.
            parts.append(f"<{child.tag}>")
    return "".join(parts)


def _verdict_paragraph_lines(inline: SyntaxTreeNode) -> Iterator[str]:
    """Preserve a soft break between a complete verdict field and the next label."""
    for line in _verdict_text(inline).split("\n"):
        field, *continuations = line.split("\r")
        for continuation in continuations:
            if _VERDICT_FIELD_LABEL.match(continuation) and (
                _AUDIT_CLEAN_LINE.fullmatch(field) or _AUDIT_COUNT_LINE.fullmatch(field)
            ):
                yield field
                field = continuation
            else:
                field += " " + continuation
        yield field


def _ranked_audit_sections(verdict_md: str) -> Iterator[tuple[int, str]]:
    """Yield nonhistorical sections with their inherited verdict priority."""
    from markdown_it import MarkdownIt
    from markdown_it.tree import SyntaxTreeNode

    parser = MarkdownIt("commonmark")
    parser.block.ruler.at(
        "fence", _verdict_fence, {"alt": ["paragraph", "reference", "blockquote", "list"]}
    )
    document = SyntaxTreeNode(parser.parse(verdict_md + "\n"))
    historical, auxiliary, ordinary, verdict, current_verdict = range(5)
    preamble: list[str] = []
    sections = [(ordinary, preamble)]

    def collect(container: SyntaxTreeNode, priority: int, lines: list[str]) -> None:
        # List items inherit their enclosing section. A heading inside one
        # item applies only within it, even when another item follows.
        parents = [(0, priority)]
        for block in container.children:
            if block.type in {"ordered_list", "bullet_list"}:
                for item in block.children:
                    collect(item, priority, lines)
            elif block.type == "paragraph":
                lines.extend(_verdict_paragraph_lines(block.children[0]))
            elif block.type == "heading":
                level = int(block.tag[1:])
                content = _verdict_text(block.children[0]).replace("\r", " ")
                title = " ".join(content.split())
                is_title = (
                    container is document and level == 1
                    and len(sections) == 1 and not any(lines)
                )
                while parents[-1][0] >= level:
                    parents.pop()
                priority = parents[-1][1]
                verdict_heading = _VERDICT_HEADING.fullmatch(title)
                if _AUDIT_HISTORY_HEADING.match(title):
                    priority = historical
                elif priority not in (historical, auxiliary):
                    if verdict_heading and verdict_heading.group(1):
                        priority = current_verdict
                    elif verdict_heading and not is_title:
                        priority = max(priority, verdict)
                    elif not is_title and _AUDIT_NOTES_HEADING.match(title):
                        priority = auxiliary

                parents.append((level, priority))
                lines = [content]  # A field can itself be a heading.
                sections.append((priority, lines))

    collect(document, ordinary, preamble)
    for priority, lines in sections:
        if priority != historical:
            yield priority, "\n".join(lines)


def _read_audit_clean(critic_dir: Path, summary_blocks: Iterable[dict]) -> Optional[bool]:
    """Return the sibling's recorded ``audit_clean``, or ``None`` if none.

    A ``_summary.md`` JSON block carrying the field is the
    machine-readable record and wins (the first block that has it); the
    ``verdict.md`` line is read only when no block does — the memoir
    ``corpus-audit`` sibling records it there alone. A non-bool value in
    a block falls through the same way. In ``verdict.md``, prefer a
    ``Current verdict`` section, then a ``Verdict`` section, outside notes.
    Skip historical sections and their descendants. Neutral headings pass
    their enclosing priority through to their children. A leading level-one
    title outside history is treated as the preamble unless it explicitly
    names the current verdict.
    Otherwise use the first ordinary declaration, falling back to notes
    only if necessary. Quoted and code excerpts are skipped. If the
    chosen section declares the field more than once, any ``false`` wins.
    """
    for block in summary_blocks:
        if isinstance(block.get("audit_clean"), bool):
            return block["audit_clean"]
    verdict_path = critic_dir / "verdict.md"
    if not verdict_path.exists():
        return None
    best_value = None
    best_priority = -1
    for priority, section in _ranked_audit_sections(verdict_path.read_text()):
        values = _AUDIT_CLEAN_LINE.findall(section)
        if values and priority > best_priority:
            best_value = all(value.lower() == "true" for value in values)
            best_priority = priority
    return best_value


def _adapt_unscored_audit(
    critic_dir: Path,
    meta: dict,
    findings_md: str,
    threshold: Optional[int],
    audit_clean: bool,
) -> Review:
    """Bridge an audit sibling's ``audit_clean`` verdict into a Review.

    The audit owns no rubric dimension, so the review carries ``scores=[]
    `` with ``unscored=True`` (the schema's existing state for a review
    that honestly owns none) rather than a placeholder row that would
    land in the aggregate. A clean audit raises no critical flag; an
    unclean one raises a single blocking flag that points at the file
    naming the flag(s) it raised. Findings are parsed from ``findings.md``
    exactly as for a scored sibling.
    """
    target = "verdict.md"
    if not (critic_dir / target).exists():
        target = "_summary.md"
    pointer = f"{critic_dir.name}/{target}"
    critical_flags: List[CriticalFlag] = []
    if not audit_clean:
        critical_flags.append(
            CriticalFlag(
                type=AUDIT_NOT_CLEAN_FLAG_TYPE,
                justification=(
                    "audit_clean: false — this audit recorded at least one "
                    f"unresolved critical flag; see {pointer} for the "
                    "flag(s) raised."
                ),
                evidence_span=pointer,
            )
        )
    return Review(
        schema_version="1",
        kind=Kind.JUDGMENT,
        version_dir=_infer_version_dir(critic_dir),
        critic_id=meta.get("critic", _infer_critic_id(critic_dir)),
        model=meta.get("model"),
        scores=[],
        findings=_parse_ip_uspto_findings(findings_md),
        critical_flags=critical_flags,
        threshold=threshold,
        unscored=True,
    )


def _parse_ip_uspto_dimensions(
    data: dict, rubric_id: Optional[str] = None
) -> List[Score]:
    dims = data.get("dimensions", {})
    if not isinstance(dims, dict):
        # The rubric block's "dimensions" is a COUNT (e.g. 9), not a
        # scorecard map — not an error; the table fallback in
        # _adapt_ip_uspto_legacy covers that shape (issue #1498).
        return []
    rubric = data.get("rubric")
    if isinstance(rubric, dict):
        rubric_id = rubric.get("id", rubric_id)
    weights = _PROVISIONAL_V1_WEIGHTS if rubric_id == "anvil-ip-provisional-v1" else {}
    scores: List[Score] = []
    for name, entry in dims.items():
        if entry is None:
            # Unowned by this critic; emit a null-scored row so the
            # aggregator can still see the dimension if every critic
            # leaves it null.
            scores.append(Score(dimension=name, score=None, max=weights.get(name, 5)))
            continue
        score_val = entry.get("score")
        weight = entry.get("weight", weights.get(name, 5))
        scores.append(
            Score(
                dimension=name,
                score=score_val,
                max=weight,
                critical=False,
                justification=entry.get("justification"),
            )
        )
    return scores


def _parse_ip_uspto_critical_flags(data: dict) -> List[CriticalFlag]:
    if not data.get("critical_flag"):
        return []
    notes = data.get("critical_flag_notes", [])
    flags: List[CriticalFlag] = []
    for note in notes:
        flags.append(
            CriticalFlag(
                type=note.get("type", "unspecified"),
                justification=note.get("justification", ""),
                evidence_span=note.get("slide_ref") or note.get("evidence_span"),
            )
        )
    if not flags:
        # critical_flag was True but no notes — synthesize a placeholder.
        flags.append(
            CriticalFlag(
                type="unspecified",
                justification="critical_flag set in _summary.md without notes",
            )
        )
    return flags


def _parse_ip_uspto_findings(text: str) -> List[Finding]:
    """Extract findings from a numbered or bulleted list in findings.md."""
    findings: List[Finding] = []
    severity_re = re.compile(
        r"^\s*(?:\d+\.|[-*])\s*\*?\*?\[?(?P<sev>blocker|major|minor|nit)\]?\*?\*?"
        r"\s*(?P<body>.+)$",
        re.IGNORECASE,
    )
    for line in text.splitlines():
        m = severity_re.match(line)
        if not m:
            continue
        sev = m.group("sev").lower()
        body = m.group("body").strip()
        # Try to split into rationale + fix if there's a "Suggested fix:" tail.
        fix_match = re.search(
            r"(?:Suggested fix|Fix):\s*(?P<fix>.+)$", body, re.IGNORECASE
        )
        if fix_match:
            fix = fix_match.group("fix").strip()
            rationale = body[: fix_match.start()].rstrip(" .:")
        else:
            rationale = body
            fix = body
        findings.append(
            Finding(
                severity=sev,  # type: ignore[arg-type]
                rationale=rationale,
                suggested_fix=fix,
            )
        )
    return findings


# --- Common helpers ---------------------------------------------------------


def _infer_version_dir(critic_dir: Path) -> str:
    """Given .../foo.3.review/, return 'foo.3'."""
    name = critic_dir.name
    # Strip the last ".<tag>" segment.
    if "." in name:
        head, _, _tag = name.rpartition(".")
        if head:
            return head
    return name


def _infer_critic_id(critic_dir: Path) -> str:
    """Given .../foo.3.review/, return 'review' (the trailing tag)."""
    name = critic_dir.name
    if "." in name:
        return name.rpartition(".")[2] or name
    return name


# ---------------------------------------------------------------------------
# Aggregation
# ---------------------------------------------------------------------------


def aggregate(reviews: List[Review]) -> AggregatedReview:
    """Merge N per-critic Reviews into one AggregatedReview.

    Pure function: no filesystem access. Aggregation rules are documented at
    the top of this module.

    Raises ``ValueError`` if:
    - ``reviews`` is empty.
    - Reviews disagree on ``version_dir``.
    - Two critics enumerate the same dimension with different ``max``.
    """
    if not reviews:
        raise ValueError("aggregate requires at least one Review")

    version_dirs = {r.version_dir for r in reviews}
    if len(version_dirs) > 1:
        raise ValueError(
            f"aggregate: reviews target different version_dir values: "
            f"{sorted(version_dirs)}"
        )
    version_dir = next(iter(version_dirs))

    # Build per-dimension buckets, in first-seen order across reviews.
    dim_order: List[str] = []
    buckets: dict = {}
    for r in reviews:
        for s in r.scores:
            if s.dimension not in buckets:
                dim_order.append(s.dimension)
                buckets[s.dimension] = {
                    "max": s.max,
                    "scores": [],  # non-null int scores
                    "critical": False,
                    "fixes": [],  # ordered, deduped
                    "evidence_span": None,
                    "justification": None,
                }
            b = buckets[s.dimension]
            if b["max"] != s.max:
                raise ValueError(
                    f"aggregate: dimension {s.dimension!r} has inconsistent "
                    f"max ({b['max']} vs {s.max}) across critics"
                )
            if s.score is not None:
                b["scores"].append(s.score)
            if s.critical:
                b["critical"] = True
            if s.fix and s.fix not in b["fixes"]:
                b["fixes"].append(s.fix)
            if s.evidence_span and b["evidence_span"] is None:
                b["evidence_span"] = s.evidence_span
            if s.justification and b["justification"] is None:
                b["justification"] = s.justification

    aggregated_scores: List[Score] = []
    score_means: dict = {}
    total = 0
    for dim in dim_order:
        b = buckets[dim]
        if b["scores"]:
            mean = sum(b["scores"]) / len(b["scores"])
            rounded = int(round(mean))
            score_means[dim] = mean
        else:
            mean = None
            rounded = None
            score_means[dim] = None
        if rounded is not None:
            total += rounded
        fix_joined = "; ".join(b["fixes"]) if b["fixes"] else None
        aggregated_scores.append(
            Score(
                dimension=dim,
                score=rounded,
                max=b["max"],
                critical=b["critical"],
                fix=fix_joined,
                evidence_span=b["evidence_span"],
                justification=b["justification"],
            )
        )

    findings = _dedupe_findings(r.findings for r in reviews)
    critical_flags = _dedupe_critical_flags(r.critical_flags for r in reviews)

    # Take the first non-null threshold among the scoring reviews. An
    # unscored sibling owns no rubric dimension, so its position in the
    # list must not move the bar: its threshold is used only when no
    # scoring review has one (issue #1726). Without either, a scorecard
    # must reach its full possible score to advance.
    threshold: Optional[int] = next(
        (
            r.threshold
            for unscored in (False, True)
            for r in reviews
            if r.unscored == unscored and r.threshold is not None
        ),
        None,
    )
    if threshold is None:
        threshold = sum(s.max for s in aggregated_scores)

    # ``pending_dependency`` flags (issue #842) are visible in
    # ``critical_flags`` for the terminal-state gate but must NOT force
    # ``Verdict.BLOCK`` — exclude them from the generic-critical trigger.
    from anvil.lib.convergence import blocking_critical_flags

    verdict = _compute_verdict_impl(
        total=total if aggregated_scores else None,
        threshold=threshold,
        any_critical=bool(blocking_critical_flags(critical_flags))
        or any(s.critical for s in aggregated_scores),
        critical_flags=critical_flags,
    )

    return AggregatedReview(
        schema_version="1",
        version_dir=version_dir,
        critic_ids=[r.critic_id for r in reviews],
        scores=aggregated_scores,
        score_means=score_means,
        findings=findings,
        critical_flags=critical_flags,
        total=total,
        threshold=threshold,
        verdict=verdict,
    )


def _dedupe_findings(iter_lists: Iterable[List[Finding]]) -> List[Finding]:
    seen: set = set()
    out: List[Finding] = []
    for findings in iter_lists:
        for f in findings:
            key = (f.severity, f.dimension, f.rationale, f.suggested_fix)
            if key in seen:
                continue
            seen.add(key)
            out.append(f)
    return out


def _dedupe_critical_flags(
    iter_lists: Iterable[List[CriticalFlag]],
) -> List[CriticalFlag]:
    seen: set = set()
    out: List[CriticalFlag] = []
    for flags in iter_lists:
        for cf in flags:
            key = (cf.type, cf.justification)
            if key in seen:
                continue
            seen.add(key)
            out.append(cf)
    return out


# ---------------------------------------------------------------------------
# Verdict
# ---------------------------------------------------------------------------


def compute_verdict(
    agg: AggregatedReview,
    threshold: Optional[int] = None,
    *,
    history: Optional[List[Optional[int]]] = None,
    iteration: Optional[int] = None,
    max_iterations: Optional[int] = None,
    window: int = 1,
    lookback: int = 2,
) -> Verdict:
    """Pure function: decide ADVANCE / REVISE / BLOCK / NO-GO / STALLED.

    Single-iteration semantics (when ``history`` is ``None``):

    - NO-GO if a ``no_go`` flag is present.
    - Else BLOCK if a blocking flag or critical dimension is present.
    - Else ADVANCE if a scorecard exists and total >= threshold.
    - Else REVISE.

    Multi-iteration semantics (when ``history`` is provided): delegates to
    ``anvil.lib.convergence.decide_termination``. In addition to the
    verdicts above, this can return STALLED when the last ``lookback``
    aggregated totals (most recent first appended last in ``history``) are
    all within ``± window`` and below threshold. Hitting ``max_iterations``
    keeps the verdict at REVISE (with termination_reason MAX_ITERATIONS at
    the convergence layer); STALLED is reserved for a demonstrated plateau.

    Parameters
    ----------
    agg:
        The aggregated review.
    threshold:
        Optional override. Defaults to ``agg.threshold``.
    history:
        Optional per-iteration aggregated totals in iteration order. When
        provided, the function delegates to
        ``convergence.decide_termination`` and can return ``STALLED``. When
        ``None`` (default), the function uses single-iteration semantics
        and never returns ``STALLED``.
    iteration:
        Current iteration number (1-indexed). Required when ``history`` is
        provided.
    max_iterations:
        Iteration cap. Required when ``history`` is provided.
    window:
        Stability window (default ``1``). Only used when ``history`` is
        provided.
    lookback:
        Stability lookback (default ``2``). Only used when ``history`` is
        provided.
    """
    eff_threshold = threshold if threshold is not None else agg.threshold
    # ``pending_dependency`` flags (issue #842) stay visible in
    # ``agg.critical_flags`` but never contribute to the BLOCK trigger.
    from anvil.lib.convergence import blocking_critical_flags

    any_critical = bool(blocking_critical_flags(agg.critical_flags)) or any(
        s.critical for s in agg.scores
    )

    if history is None:
        return _compute_verdict_impl(
            agg.total if agg.scores else None,
            eff_threshold,
            any_critical,
            critical_flags=agg.critical_flags,
        )

    if iteration is None or max_iterations is None:
        raise ValueError(
            "compute_verdict: when 'history' is provided, both 'iteration' "
            "and 'max_iterations' must also be provided."
        )

    # Imported lazily to avoid a hard module-load dependency cycle when only
    # the single-iteration path is used.
    from anvil.lib.convergence import decide_termination

    verdict, _reason = decide_termination(
        history=history if agg.scores else [],
        threshold=eff_threshold,
        any_critical=any_critical,
        iteration=iteration,
        max_iterations=max_iterations,
        window=window,
        lookback=lookback,
        critical_flags=list(agg.critical_flags),
    )
    return verdict


def _compute_verdict_impl(
    total: Optional[int],
    threshold: int,
    any_critical: bool,
    critical_flags: Optional[List[CriticalFlag]] = None,
) -> Verdict:
    # NO-GO short-circuits everything else (issue #559) when a no_go-typed
    # critical flag is present. The typed list is the canonical input; the
    # any_critical bool stays for byte-identical backwards-compat with
    # pre-#559 callers (which never pass a no_go flag).
    if critical_flags:
        # Lazy import — avoid hard dep when the typed list isn't passed.
        from anvil.lib.convergence import _has_no_go_flag

        if _has_no_go_flag(critical_flags):
            return Verdict.NO_GO
    if any_critical:
        return Verdict.BLOCK
    if total is not None and total >= threshold:
        return Verdict.ADVANCE
    return Verdict.REVISE


# ---------------------------------------------------------------------------
# CLI entry-point
# ---------------------------------------------------------------------------


def _format_mean(value: Optional[float]) -> str:
    """Format a dimension mean without trailing zeros (``5.5``, ``4``, ``4.67``).

    ``None`` (no non-null critic score for the dimension) formats as
    ``missing`` — never ``0`` — per the #1498 contract.
    """
    if value is None:
        return "missing"
    return f"{value:.2f}".rstrip("0").rstrip(".")


def _build_cli_parser():
    import argparse

    p = argparse.ArgumentParser(
        prog="python -m anvil.lib.critics",
        description=(
            "Print the aggregated review for a version directory: the "
            "critics found, the per-dimension mean of non-null critic "
            "scores, the total out of the rubric total, and the advance "
            "threshold. This is the rubric.md aggregation rule — NOT the "
            "sum of critic _summary.md subtotals, which double-counts "
            "dimensions owned jointly by two critics."
        ),
    )
    p.add_argument(
        "version_dir",
        help="Path to <thread>.{N}/ whose sibling critics to aggregate.",
    )
    p.add_argument(
        "--expect",
        metavar="TAGS",
        default=None,
        help=(
            "Comma-separated critic tags expected to have sibling dirs "
            "(e.g. review,s112,priorart). Any expected tag without a "
            "sibling dir is reported as missing. Per-skill; not "
            "hardcoded."
        ),
    )
    return p


def main(argv: Optional[List[str]] = None) -> int:
    """CLI entry point. Returns the process exit code.

    Exit codes:
    - ``0``: aggregate printed.
    - ``1``: no usable critic siblings found.
    - ``2``: missing version directory or runtime dependency, or aggregation
      rejected the reviews.
    """
    parser = _build_cli_parser()
    args = parser.parse_args(argv)

    version_dir = Path(args.version_dir)
    if not version_dir.is_dir():
        print(
            f"error: version_dir {version_dir} does not exist or is not "
            f"a directory.",
            file=sys.stderr,
        )
        return 2

    critic_dirs = discover_critics(version_dir)
    if not critic_dirs:
        print(
            f"error: no critic sibling directories found for "
            f"{version_dir.name} (looked for {version_dir.name}.<tag>/ "
            f"dirs containing a recognizable review: _review.json or a "
            f"legacy file triple).",
            file=sys.stderr,
        )
        return 1

    # Display-consumer degradation (the load_review docstring contract):
    # one unparsable sibling is reported and skipped, not fatal.
    discovered_tags = [_infer_critic_id(d) for d in critic_dirs]
    reviews: List[Review] = []
    for critic_dir in critic_dirs:
        try:
            reviews.append(load_review(critic_dir))
        except ModuleNotFoundError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 2
        except (CriticDiscoveryError, ValueError) as exc:
            print(
                f"error: skipping unparsable critic dir "
                f"{critic_dir.name}: {exc}",
                file=sys.stderr,
            )
    if not reviews:
        print(
            "error: found critic sibling directories but none parsed as "
            "a recognizable review (see errors above).",
            file=sys.stderr,
        )
        return 1

    try:
        agg = aggregate(reviews)
    except ValueError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    rubric_total = sum(s.max for s in agg.scores)
    sum_of_means = sum(
        m for m in agg.score_means.values() if m is not None
    )
    missing_dims = [
        dim for dim, mean in agg.score_means.items() if mean is None
    ]

    print(f"version_dir: {version_dir.name}")
    print(f"critics found: {', '.join(discovered_tags)}")
    print("per-dimension aggregate (mean of non-null critic scores):")
    for s in agg.scores:
        print(f"  {s.dimension}: {_format_mean(agg.score_means[s.dimension])} / {s.max}")
    print(
        f"total (sum of per-dimension means, the rubric.md rule): "
        f"{_format_mean(sum_of_means)} / {rubric_total}"
    )
    if agg.total != sum_of_means:
        print(
            f"aggregate() total (each dimension mean rounded to int; the "
            f"figure its verdict gates on): {agg.total} / {rubric_total}"
        )
    print(f"advance threshold: {agg.threshold}")
    print(f"verdict (aggregate()): {agg.verdict.value}")
    if not agg.scores:
        print("partial: no critic provided a scorecard")
    elif missing_dims:
        print(
            f"partial: {len(missing_dims)} dimension(s) have no non-null "
            f"critic score (printed as 'missing' above) — the total is "
            f"NOT comparable to the threshold"
        )
    if args.expect:
        expected = [
            tag.strip()
            for tag in args.expect.split(",")
            if tag.strip()
        ]
        missing_critics = [t for t in expected if t not in discovered_tags]
        if missing_critics:
            print(
                f"missing critics (expected via --expect, no sibling dir "
                f"found): {', '.join(missing_critics)}"
            )
    return 0


__all__ = [
    "CANONICAL_REVIEW_FILENAME",
    "LEGACY_MEMO_FILES",
    "LEGACY_IP_USPTO_FILES",
    "AUDIT_NOT_CLEAN_FLAG_TYPE",
    "CriticDiscoveryError",
    "discover_critics",
    "load_review",
    "parse_memo_scoring_table",
    "parse_memo_verdict_total",
    "parse_memo_verdict_decision",
    "parse_memo_verdict_threshold",
    "parse_memo_verdict_no_go",
    "parse_memo_verdict_kill_rationale",
    "aggregate",
    "compute_verdict",
    "main",
]


if __name__ == "__main__":
    raise SystemExit(main())
