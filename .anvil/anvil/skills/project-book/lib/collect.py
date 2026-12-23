"""Per-thread state collection for `anvil:project-book` (issue #596).

For each chapter slug, resolve the thread's current version dir via the
canonical ``.latest`` resolver
(``anvil/lib/latest_resolution.py::resolve_latest``), derive its
lifecycle state, read the review score and audit state from **that
version's own** ``.review`` / ``.audit`` critic siblings, and compute the
recommended next command. The result feeds both the staging step (which
files to copy / placeholder) and the build report.

**Critic evidence is tied to the staged version (#1629).** A critic
sibling records the result for exactly one version — the one whose
directory name it extends (``anvil/lib/snippets/version_layout.md``). So
only ``<staged version>.review/`` and ``<staged version>.audit/`` feed the
staged chapter's score, audit state, AUDITED promotion, quality warnings
and next command. The thread's highest-N review / audit is still read
when it describes some *other* version — a chapter revised after its
audit, or a ``.latest`` pin at an older version than the one last
reviewed — but it is carried separately as
:attr:`ThreadInfo.other_review` / :attr:`ThreadInfo.other_audit`, tagged
with the version it describes, and never counted toward the staged
chapter. Before #1629 the highest-N sibling was applied to whichever
version was staged, so a clean audit of ``<slug>.1`` reported a revised,
unread ``<slug>.2`` as AUDITED.

**The state comes from those siblings, not from the version directory's
progress (#1680).** A draft or revise command records only its own phase
(``draft``, ``revise``, ``figures``) in ``<slug>.N>/_progress.json``; the
review and audit commands record theirs in the sibling's own
``_progress.json`` (``anvil/lib/snippets/progress.md``). Reading a review
phase from the version directory therefore never showed one, and a chapter
that was reviewed and audited was reported DRAFTED — and sent back to
review. :func:`_derive_state` now reads the staged version's own critics:
no review sibling keeps the progress-derived state; a review that does not
advance is REVIEWED; a review that advances is READY until its audit is
clean, and AUDITED then (and, when a ``.corpus-audit`` sibling exists, only
when that is clean too). A review **advances** when its score is at or
above the threshold stamped in its ``_meta.json`` and it carries no
critical flag.

The configured ``chapter_filename`` is a **per-thread template** (#864):
the literal token ``{slug}`` is replaced with the thread's own slug via
:func:`resolve_chapter_filename` before the chapter file is located, so
one project-wide setting can express a slug-echo filename convention
(``{slug}.tex`` — memoir's contract per #295). A template with no token
(the ``chapter.tex`` default) resolves to itself for every thread.

State-aware **but warn-never-block**: a thread that has no version dirs
(EMPTY), or whose resolved version dir lacks the configured chapter
file, is not an error — it is recorded on the returned
:class:`ThreadInfo` (``needs_placeholder=True``) so the staging step can
emit a placeholder chapter and the report can flag it. The compile never
hard-fails on a missing thread.

Score reading composes the framework critic primitives: a review sibling
is loaded via
``anvil/lib/critics.py::load_review`` + ``aggregate`` for the numerator,
and its ``_meta.json`` supplies ``rubric_total`` (the denominator) and
``advance_threshold`` (the below-threshold warning boundary). Every read
is failure-tolerant — a malformed or unreadable critic dir degrades the
score to ``None`` (shown as ``—``) rather than raising.
"""

from __future__ import annotations

import json
import re
import stat
from dataclasses import dataclass, field
from pathlib import Path
from typing import List, Optional

from anvil.lib.harness import format_skill_cmd
from anvil.lib.latest_resolution import resolve_latest

# Lifecycle state labels. Ordered by lifecycle rank (low → high); the
# ranking drives both the "furthest stage reached" derivation and the
# READY/AUDITED "quality-clear" boundary.
STATE_EMPTY = "EMPTY"
STATE_DRAFTED = "DRAFTED"
STATE_REVIEWED = "REVIEWED"
STATE_REVISED = "REVISED"
STATE_READY = "READY"
STATE_AUDITED = "AUDITED"
STATE_UNKNOWN = "UNKNOWN"

# States that clear the "not READY/AUDITED" quality warning (AC 3).
_QUALITY_CLEAR_STATES = frozenset({STATE_READY, STATE_AUDITED})

# Version-dir ``_progress.json`` phase → lifecycle rank. Skill-agnostic:
# any skill's phase names that match these keys advance the derived
# state. Unknown phase names are ignored (they never lower the state).
# Consulted only when the version has no review sibling (#1680): draft and
# revise record ``draft`` / ``revise`` / ``figures`` here, while a review
# or audit records its phase in its own sibling's ``_progress.json``.
_PHASE_RANK = {
    "draft": 1,
    "review": 2,
    "revise": 3,
    "ready": 4,
    "final": 4,
    "finalize": 4,
    "audit": 5,
}
_RANK_STATE = {
    1: STATE_DRAFTED,
    2: STATE_REVIEWED,
    3: STATE_REVISED,
    4: STATE_READY,
    5: STATE_AUDITED,
}

# The one substitutable token in a ``chapter_filename`` template (#864).
CHAPTER_SLUG_TOKEN = "{slug}"


def resolve_chapter_filename(template: str, slug: str) -> str:
    """Substitute the ``{slug}`` token in a chapter-filename template.

    Deliberately a literal token replacement rather than
    ``str.format(slug=...)``: a filename that happens to carry some other
    brace-wrapped text (or an unbalanced brace) must not raise mid-build.
    A template with no ``{slug}`` token — the ``chapter.tex`` default —
    is returned unchanged, so this is a safe no-op on every pre-#864
    config.
    """
    return template.replace(CHAPTER_SLUG_TOKEN, slug)


@dataclass(frozen=True)
class ReviewEvidence:
    """A review sibling's result, tagged with the version it describes.

    ``version`` is the version-dir name the sibling extends
    (``00-introduction.4`` for ``00-introduction.4.review/``) — the same
    shape as :attr:`ThreadInfo.resolved_name`, so the two compare directly.
    """

    version: str
    score: Optional[int] = None
    rubric_total: Optional[int] = None
    advance_threshold: Optional[int] = None


@dataclass(frozen=True)
class AuditEvidence:
    """An audit sibling's result, tagged with the version it describes.

    ``state`` is ``"clean"`` / ``"flagged"`` / ``"present"`` (see
    :func:`_read_audit_state`); ``version`` is as on
    :class:`ReviewEvidence`.
    """

    version: str
    state: str


@dataclass
class ThreadInfo:
    """Collected state for one chapter slug.

    ``score`` / ``rubric_total`` / ``advance_threshold`` / ``audit_state``
    describe the **staged version only** (``resolved_name``); results for
    any other version live in ``other_review`` / ``other_audit`` (#1629).
    ``review_blocked`` and ``corpus_audit_state`` were added by #1680
    after the original positional fields; pass them by keyword.

    Attributes
    ----------
    slug
        The chapter/thread slug.
    thread_dir
        ``<project>/<slug>/`` (may not exist for unstarted threads).
    resolved_dir
        The **dereferenced** concrete version directory, or ``None``
        when the thread is EMPTY (no version dirs).
    resolved_name
        The concrete version-dir name (``00-introduction.5``) or
        ``None`` when EMPTY.
    chapter_source
        Absolute path to the slug-resolved ``chapter_filename`` inside
        the resolved version dir when it exists; ``None`` otherwise.
    state
        Lifecycle state label (one of the ``STATE_*`` constants), derived
        from the staged version's own critic siblings (#1680); see
        :func:`_derive_state`.
    score
        Aggregated review numerator (e.g. ``41``) from the staged
        version's own ``.review`` sibling, or ``None`` when that version
        has no readable review.
    rubric_total
        Review denominator from that review sibling's ``_meta.json``
        (e.g. ``44``), or ``None``.
    advance_threshold
        The below-threshold warning boundary from ``_meta.json``, or
        ``None``.
    review_blocked
        True when the staged version's own review carries a critical flag
        (a ``pending_dependency`` marker included) or marks a rubric
        dimension critical, so it does not advance whatever its score.
        ``False`` when there is no review or it cannot be read.
    audit_state
        ``"clean"`` / ``"flagged"`` / ``"present"`` when the staged
        version has its own ``.audit`` sibling, else ``None`` (rendered
        as ``—``).
    corpus_audit_state
        The same, for the staged version's own ``.corpus-audit`` sibling
        (memoir's corpus tier). ``None`` when it has none; a chapter is
        AUDITED only when it is absent or ``"clean"``.
    next_command
        Recommended next lifecycle command string, or ``None`` when the
        thread is quality-clear (rendered as ``—``).
    needs_placeholder
        True when the staging step must generate a placeholder chapter
        (EMPTY thread OR resolved version dir lacks the chapter file).
    warnings
        Build warnings recorded for the report (never block the compile).
    other_review
        The thread's highest-N review when it describes a version other
        than the staged one (and has a readable score), else ``None``.
        Reference only: never feeds ``state``, ``warnings`` or
        ``next_command``.
    other_audit
        The thread's highest-N audit when it describes a version other
        than the staged one, else ``None``. Reference only, as above.
    """

    slug: str
    thread_dir: Path
    resolved_dir: Optional[Path] = None
    resolved_name: Optional[str] = None
    chapter_source: Optional[Path] = None
    state: str = STATE_EMPTY
    score: Optional[int] = None
    rubric_total: Optional[int] = None
    advance_threshold: Optional[int] = None
    audit_state: Optional[str] = None
    next_command: Optional[str] = None
    needs_placeholder: bool = True
    warnings: List[str] = field(default_factory=list)
    other_review: Optional[ReviewEvidence] = None
    other_audit: Optional[AuditEvidence] = None
    review_blocked: bool = False
    corpus_audit_state: Optional[str] = None


def _is_critic_dir(path: Path) -> bool:
    """Check for a directory without following a critic alias."""
    try:
        return stat.S_ISDIR(path.lstat().st_mode)
    except OSError:
        return False


def _highest_sibling(thread_dir: Path, slug: str, tag: str) -> Optional[Path]:
    """Return the highest-N ``<slug>.<N>.<tag>/`` sibling dir, or ``None``.

    Walk-to-highest, mirroring ``resolve_latest``'s step 3. Non-throwing:
    a missing/unreadable ``thread_dir`` yields ``None``.
    """
    pattern = re.compile(rf"^{re.escape(slug)}\.(\d+)\.{re.escape(tag)}$")
    best_n = -1
    best: Optional[Path] = None
    try:
        children = list(thread_dir.iterdir())
    except OSError:
        return None
    for child in children:
        m = pattern.match(child.name)
        if m is None or not _is_critic_dir(child):
            continue
        n = int(m.group(1))
        if n > best_n:
            best_n = n
            best = child
    return best


def _own_sibling(version_dir: Path, tag: str) -> Optional[Path]:
    """Return ``version_dir``'s own ``<version>.<tag>/`` sibling, or ``None``.

    The sibling that describes a version is the one whose name extends
    that version dir's name. ``version_dir`` must already be dereferenced
    (a pinned ``<slug>.latest -> <slug>.3`` looks up ``<slug>.3.<tag>/``).

    Only a real critic directory provides evidence under its own name.
    """
    candidate = version_dir.parent / f"{version_dir.name}.{tag}"
    return candidate if _is_critic_dir(candidate) else None


def _other_version_sibling(
    thread_dir: Path, slug: str, tag: str, own: Optional[Path]
) -> Optional[tuple[Path, str]]:
    """Return the thread's highest-N ``<tag>`` sibling if it is not ``own``.

    ``own`` is the staged version's sibling from :func:`_own_sibling` (or
    ``None``). Returns ``(sibling_dir, described_version_name)`` — e.g.
    ``(<thread>/a.1.audit, "a.1")`` — or ``None`` when the thread has no
    such sibling or its highest one *is* the staged version's.
    """
    latest = _highest_sibling(thread_dir, slug, tag)
    if latest is None:
        return None
    if own is not None:
        try:
            if latest.resolve() == own.resolve():
                return None
        except (OSError, RuntimeError):
            return None
    return latest, latest.name[: -(len(tag) + 1)]


def _read_progress_state(version_dir: Path) -> str:
    """Derive a lifecycle state from a version dir's ``_progress.json``.

    A top-level ``state`` string wins when present and recognized.
    Otherwise the furthest completed phase (``state == "done"``) is
    mapped via :data:`_PHASE_RANK`. A version dir with no readable
    progress file is treated as :data:`STATE_DRAFTED` (it has content on
    disk), degrading to :data:`STATE_UNKNOWN` only when the directory
    itself cannot be read.
    """
    progress = version_dir / "_progress.json"
    if not progress.is_file():
        return STATE_DRAFTED
    try:
        data = json.loads(progress.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return STATE_UNKNOWN
    if not isinstance(data, dict):
        return STATE_UNKNOWN

    top = data.get("state")
    if isinstance(top, str) and top.strip().upper() in _RANK_STATE.values():
        return top.strip().upper()

    phases = data.get("phases")
    best_rank = 0
    if isinstance(phases, dict):
        for name, block in phases.items():
            if not isinstance(block, dict):
                continue
            if block.get("state") != "done":
                continue
            rank = _PHASE_RANK.get(str(name).strip().lower())
            if rank is not None and rank > best_rank:
                best_rank = rank
    if best_rank == 0:
        return STATE_DRAFTED
    return _RANK_STATE[best_rank]


def _read_review(
    review_dir: Path,
) -> tuple[Optional[int], Optional[int], Optional[int], bool]:
    """Return ``(score, rubric_total, advance_threshold, blocked)`` for a review dir.

    The numerator comes from ``critics.load_review`` + ``aggregate`` (so
    both the canonical ``_review.json`` and the legacy prose triple are
    read via one primitive); the denominator + threshold come from the
    sibling ``_meta.json`` version stamp (v0.4.0). ``blocked`` is True when
    the review does not advance whatever its score: it carries any
    critical flag — a ``pending_dependency`` marker included, which the
    terminal-state gate treats the same way
    (``anvil/lib/convergence.py::has_pending_dependency_flag``) — or it
    marks a rubric dimension critical, the other condition behind
    ``Verdict.BLOCK`` in ``aggregate``. Every read is failure-tolerant —
    any error degrades the score, denominator and threshold to ``None``
    and ``blocked`` to ``False``.
    """
    score: Optional[int] = None
    rubric_total: Optional[int] = None
    advance_threshold: Optional[int] = None
    blocked = False

    meta = review_dir / "_meta.json"
    if meta.is_file():
        try:
            meta_data = json.loads(meta.read_text(encoding="utf-8"))
            if isinstance(meta_data, dict):
                rt = meta_data.get("rubric_total")
                at = meta_data.get("advance_threshold")
                if isinstance(rt, int):
                    rubric_total = rt
                if isinstance(at, int):
                    advance_threshold = at
        except (OSError, ValueError):
            pass

    try:
        # Imported lazily so a critics-side import problem can never break
        # the whole collect pass; the numerator just degrades to None.
        from anvil.lib.critics import aggregate, load_review
        from anvil.lib.review_schema import Verdict

        review = load_review(review_dir)
        agg = aggregate([review])
        if agg.total is not None:
            score = agg.total
        blocked = bool(agg.critical_flags) or agg.verdict in (
            Verdict.BLOCK,
            Verdict.NO_GO,
        )
    except Exception:
        score = None
        blocked = False

    return score, rubric_total, advance_threshold, blocked


def _review_advances(
    score: Optional[int], advance_threshold: Optional[int], blocked: bool
) -> bool:
    """True when a review's score meets its stamped threshold, unblocked.

    A review with no readable score, or whose ``_meta.json`` stamps no
    threshold (a pre-v0.4.0 review), cannot be shown to advance and
    does not.
    """
    return (
        not blocked
        and score is not None
        and advance_threshold is not None
        and score >= advance_threshold
    )


def _derive_state(
    progress_state: str,
    reviewed: bool,
    advances: bool,
    audit_state: Optional[str],
    corpus_audit_state: Optional[str],
) -> str:
    """Lifecycle state of the staged version from its own critic siblings.

    Without a review sibling the version-directory progress decides, as
    it always did — in practice DRAFTED or REVISED, since that is all
    draft and revise record there. A review that does not advance makes
    the chapter REVIEWED. One that advances is READY until an audit is
    clean, and AUDITED then — provided a ``.corpus-audit`` sibling, when
    the version has one, is clean as well (#1680).
    """
    if not reviewed:
        return progress_state
    if not advances:
        return STATE_REVIEWED
    if audit_state == "clean" and corpus_audit_state in (None, "clean"):
        return STATE_AUDITED
    return STATE_READY


def _read_audit_state(audit_dir: Path) -> str:
    """Return ``"clean"`` / ``"flagged"`` / ``"present"`` for an audit dir.

    ``clean`` when the audit review loads and carries no critical flags;
    ``flagged`` when it carries at least one; ``present`` when the dir
    exists but cannot be parsed (still surfaced so the report shows an
    audit ran).
    """
    try:
        from anvil.lib.critics import load_review

        review = load_review(audit_dir)
        return "flagged" if review.critical_flags else "clean"
    except Exception:
        return "present"


def _next_command(state: str, artifact_type: Optional[str]) -> Optional[str]:
    """Recommended next lifecycle command for a thread state.

    Uses the BRIEF ``artifact_type`` to name the skill (e.g.
    ``/anvil:memo-revise`` or ``/anvil-memo revise``). ``None`` (rendered
    ``—``) when the thread is quality-clear (READY / AUDITED).
    """
    skill = artifact_type or "<skill>"
    if state == STATE_EMPTY:
        return format_skill_cmd(skill, phase="draft")
    if state in (STATE_DRAFTED, STATE_UNKNOWN):
        return format_skill_cmd(skill, phase="review")
    if state == STATE_REVIEWED:
        return format_skill_cmd(skill, phase="revise")
    if state == STATE_REVISED:
        return format_skill_cmd(skill, phase="review")
    if state == STATE_READY:
        return format_skill_cmd(skill, phase="audit")
    # AUDITED — quality-clear, nothing recommended.
    return None


def collect_thread(
    project_dir: Path,
    slug: str,
    *,
    chapter_filename: str,
    artifact_type: Optional[str] = None,
) -> ThreadInfo:
    """Collect one chapter thread's state. Never raises on per-thread issues.

    ``chapter_filename`` is a template: any ``{slug}`` token is replaced
    with ``slug`` before the chapter file is located (see
    :func:`resolve_chapter_filename`).
    """
    project_dir = Path(project_dir)
    thread_dir = project_dir / slug
    info = ThreadInfo(slug=slug, thread_dir=thread_dir)

    resolved = None
    if thread_dir.is_dir():
        raw = resolve_latest(thread_dir, slug)
        if raw is not None:
            deref = raw.resolve()
            if deref.is_dir():
                resolved = deref

    if resolved is None:
        # EMPTY thread — no version dirs (or a dangling .latest with no
        # fallback). Placeholder chapter; warn but never block.
        info.state = STATE_EMPTY
        info.needs_placeholder = True
        info.next_command = _next_command(STATE_EMPTY, artifact_type)
        info.warnings.append(
            f"`{slug}`: no version directory found (EMPTY) — a placeholder "
            f"chapter was staged so the book still compiles."
        )
        return info

    info.resolved_dir = resolved
    info.resolved_name = resolved.name
    info.state = _read_progress_state(resolved)

    # Chapter source file inside the resolved version dir. The configured
    # filename is a template — `{slug}` resolves to this thread's slug
    # (#864), so a slug-echo skill like `anvil:memoir` needs no per-thread
    # config.
    resolved_filename = resolve_chapter_filename(chapter_filename, slug)
    chapter_source = resolved / resolved_filename
    if chapter_source.is_file():
        info.chapter_source = chapter_source
        info.needs_placeholder = False
    else:
        info.needs_placeholder = True
        info.warnings.append(
            f"`{slug}`: resolved version `{resolved.name}` has no "
            f"`{resolved_filename}` — a placeholder chapter was staged."
        )

    # Score from the staged version's own review sibling (#1629): a
    # review of any other version scored different text.
    review_dir = _own_sibling(resolved, "review")
    advances = False
    if review_dir is not None:
        score, rubric_total, advance_threshold, blocked = _read_review(review_dir)
        info.score = score
        info.rubric_total = rubric_total
        info.advance_threshold = advance_threshold
        info.review_blocked = blocked
        advances = _review_advances(score, advance_threshold, blocked)

    # Audit state from the staged version's own audit sibling (#1629), and
    # from its corpus audit when the skill has a corpus tier (memoir).
    audit_dir = _own_sibling(resolved, "audit")
    if audit_dir is not None:
        info.audit_state = _read_audit_state(audit_dir)
    corpus_audit_dir = _own_sibling(resolved, "corpus-audit")
    if corpus_audit_dir is not None:
        info.corpus_audit_state = _read_audit_state(corpus_audit_dir)

    info.state = _derive_state(
        info.state,
        review_dir is not None,
        advances,
        info.audit_state,
        info.corpus_audit_state,
    )

    # The thread's latest critic results, when they describe some other
    # version, are kept for reference tagged with that version. They are
    # read after — and never feed — the state / warnings / next command.
    other = _other_version_sibling(thread_dir, slug, "review", review_dir)
    if other is not None:
        other_dir, other_version = other
        score, rubric_total, advance_threshold, _ = _read_review(other_dir)
        if score is not None:
            info.other_review = ReviewEvidence(
                version=other_version,
                score=score,
                rubric_total=rubric_total,
                advance_threshold=advance_threshold,
            )
    other = _other_version_sibling(thread_dir, slug, "audit", audit_dir)
    if other is not None:
        other_dir, other_version = other
        info.other_audit = AuditEvidence(
            version=other_version, state=_read_audit_state(other_dir)
        )

    # Quality warnings (recorded, never blocking).
    if info.state not in _QUALITY_CLEAR_STATES:
        info.warnings.append(
            f"`{slug}`: state is {info.state} (not READY/AUDITED) — chapter "
            f"included but has not converged."
        )
    if (
        info.score is not None
        and info.advance_threshold is not None
        and info.score < info.advance_threshold
    ):
        info.warnings.append(
            f"`{slug}`: review score {info.score}/"
            f"{info.rubric_total or '?'} is below the advance threshold "
            f"{info.advance_threshold}."
        )
    if info.review_blocked:
        info.warnings.append(
            f"`{slug}`: the review of `{resolved.name}` carries a critical "
            f"flag — the chapter does not advance."
        )
    for label, critic_state in (
        ("audit", info.audit_state),
        ("corpus audit", info.corpus_audit_state),
    ):
        if critic_state == "flagged":
            detail = "is flagged"
        elif critic_state == "present":
            detail = "could not be read"
        else:
            continue
        info.warnings.append(
            f"`{slug}`: the {label} of `{resolved.name}` {detail} — the "
            f"chapter is not AUDITED."
        )

    info.next_command = _next_command(info.state, artifact_type)
    return info


__all__ = [
    "AuditEvidence",
    "CHAPTER_SLUG_TOKEN",
    "ReviewEvidence",
    "STATE_AUDITED",
    "STATE_DRAFTED",
    "STATE_EMPTY",
    "STATE_READY",
    "STATE_REVIEWED",
    "STATE_REVISED",
    "STATE_UNKNOWN",
    "ThreadInfo",
    "collect_thread",
    "resolve_chapter_filename",
]
