"""Input-mode resolution for `anvil:diff` (issue #925).

Resolves the inputs to the three documented diff modes.

1. **Version dirs** — ``resolve_version_pair`` resolves ``{thread}.{N}``
   vs ``{thread}.{N+1}`` through ``anvil.lib.latest_resolution
   .resolve_latest`` (so an operator's ``.latest`` pin is honored), then
   ``resolve_version_dir`` follows each selected symlink so
   ``resolve_body_file`` and critic discovery use the same version dir.
2. **A deslop run** — ``resolve_deslop_pair`` diffs an origin file against
   the ``emit/cleaned.txt`` a deslop thread wrote, surfacing
   ``emit/rationale.md`` when present.
3. **Two arbitrary files** — the escape hatch; the CLI just diffs two
   paths directly and checks the export destination here.

It also owns the **output guard** (issue #1628). The CLI's one write is
the operator-chosen ``--out`` HTML export, and an ``--out`` that named an
input used to be written anyway -- the compared draft became
``<!DOCTYPE html>`` and the run exited 0. Knowing which paths are inputs
is this module's job, so the guard lives here: ``version_dir_inputs`` /
``deslop_inputs`` name the protected paths for a mode and
``check_output_path`` refuses a destination that is one of them, or lies
inside one, before anything is written. Every version dir of the thread
is immutable whether or not the comparison reads it, so
``thread_version_inputs`` protects the unselected ones too (issue
#1694).

For a TeX thread the "file" of mode 1 is a tree: ``resolve_tex_tree``
walks the entry file's ``\\input``/``\\include`` children through
``anvil.lib.tex_includes`` and ``pair_tex_trees`` lines two versions up
file by file, so a revision made inside an included section is compared
instead of vanishing behind a byte-identical master (issue #1663). That
walk is the one place here that reads file content -- the masters' and
their children's, to find the next include -- and it reads nothing else.

Read-only, non-mutating: nothing is written, ever.
"""

from __future__ import annotations

import os
import re
import stat
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, List, Optional, Tuple

from anvil.lib.body_resolution import FIXED_BODY_NAMES
from anvil.lib.latest_resolution import resolve_latest
from anvil.lib.tex_includes import TexInclude, resolve_tex_inputs

__all__ = [
    "VersionPairError",
    "OutputConflictError",
    "OutputInspectionError",
    "ProtectedInput",
    "TexSource",
    "TexTree",
    "FilePair",
    "resolve_body_file",
    "enumerate_versions",
    "resolve_version_pair",
    "resolve_version_dir",
    "resolve_deslop_pair",
    "version_dir_inputs",
    "thread_version_inputs",
    "deslop_inputs",
    "check_output_path",
    "resolve_tex_tree",
    "pair_tex_trees",
]

_INPUT_WHY = "an input of this diff. anvil:diff never writes to an input path"
_IMMUTABLE_WHY = (
    "every version directory of the thread and its critic siblings is "
    "immutable once written, so anvil:diff never writes into one"
)
_UNSELECTED_ROLE = "unselected version directory"


class VersionPairError(ValueError):
    """Raised when a requested version-dir pair cannot be resolved.

    Always carries an operator-actionable message (which path is
    missing, or what flag to pass) -- this is a "clean error", not a
    crash; the CLI turns it into a one-line stderr message + exit 1.
    """


class OutputConflictError(ValueError):
    """Raised when an ``--out`` destination is, or lies inside, an input.

    Carries a message naming both the destination and the input it
    collides with. Like :class:`VersionPairError` it is a "clean error":
    the CLI prints it on stderr and exits 1 with nothing written.
    """


class OutputInspectionError(ValueError):
    """Raised when the export guard cannot inspect a protected path."""


@dataclass(frozen=True)
class ProtectedInput:
    """One path an ``--out`` export must not land on (issue #1628).

    ``role`` is the operator-facing description printed beside the path
    in the refusal message ("left input file", "selected version
    directory", ...), and ``why`` is the clause after it that says why
    the path is protected.
    ``tree=False`` protects exactly ``path``; ``tree=True`` protects
    ``path`` and everything at or under it, so a *new* file inside an
    immutable version dir or critic sibling is refused too.
    ``case_probe`` is an existing sibling used to check filename case
    lookup when the protected file has yet to be created.
    """

    path: Path
    role: str
    tree: bool = False
    case_probe: Optional[Path] = None
    why: str = _INPUT_WHY


_VERSION_DIR_RE = re.compile(r"^(?P<slug>.+)\.(?P<n>\d+)$")


def _slug_from_version_dir(version_dir: Path) -> str:
    match = _VERSION_DIR_RE.match(version_dir.name)
    return match.group("slug") if match else version_dir.name


def resolve_body_file(
    version_dir: Path, slug: Optional[str] = None
) -> Optional[Path]:
    """Best-effort resolve the primary body file inside a version dir.

    Tries ``<slug>.md`` then ``<slug>.tex`` (the two body-file
    conventions documented in ``anvil/lib/snippets/version_layout.md``
    and CLAUDE.md), where ``slug`` defaults to the thread slug derived
    from the version dir's own name (``acme-seed.3`` -> ``acme-seed``)
    when not given explicitly. Then tries each per-skill fixed body
    name in ``anvil.lib.body_resolution.FIXED_BODY_NAMES`` order
    (``main.tex``, ``report.md``, ``deck.md``, ... -- the same chain
    ``anvil.lib.evidence_check`` resolves), so a deck revision's larger
    ``speaker-notes.md`` or a slides revision's larger ``changelog.md``
    never outranks the slide source beside it. Falls back to the
    single largest ``.md``/``.tex`` file directly inside the version
    dir when none of those exist (a skill using a non-standard body
    filename). Returns ``None`` when nothing plausible is found -- the
    caller surfaces a clean "could not find a body file" error rather
    than guessing wrong.
    """

    version_dir = Path(version_dir)
    if slug is None:
        slug = _slug_from_version_dir(version_dir)

    for suffix in (".md", ".tex"):
        candidate = version_dir / f"{slug}{suffix}"
        if candidate.is_file():
            return candidate

    for name in FIXED_BODY_NAMES:
        candidate = version_dir / name
        if candidate.is_file():
            return candidate

    if not version_dir.is_dir():
        return None
    try:
        candidates = [
            p
            for p in version_dir.iterdir()
            if p.is_file()
            and p.suffix in (".md", ".tex")
            and not p.name.startswith("_")
        ]
    except OSError:
        return None
    if not candidates:
        return None
    candidates.sort(key=lambda p: p.stat().st_size, reverse=True)
    return candidates[0]


def enumerate_versions(thread_dir: Path, slug: str) -> List[int]:
    """List every ``<slug>.<N>`` integer version present in ``thread_dir``.

    Non-throwing: a missing/unreadable ``thread_dir`` returns ``[]``.
    """

    thread_dir = Path(thread_dir)
    out: List[int] = []
    try:
        if not thread_dir.is_dir():
            return out
        children = list(thread_dir.iterdir())
    except OSError:
        return out

    version_re = re.compile(rf"^{re.escape(slug)}\.(\d+)$")
    for child in children:
        try:
            if not child.is_dir():
                continue
        except OSError:
            continue
        match = version_re.match(child.name)
        if match:
            out.append(int(match.group(1)))
    return sorted(out)


def resolve_version_pair(
    thread_dir: Path,
    slug: str,
    *,
    from_n: Optional[int] = None,
    to_n: Optional[int] = None,
) -> Tuple[Path, Path]:
    """Resolve the ``(old_version_dir, new_version_dir)`` pair to diff.

    ``to_n`` defaults to the ``.latest``-resolved version (via
    :func:`anvil.lib.latest_resolution.resolve_latest`, so an operator
    pin to a non-highest version is honored, matching every other
    ``.latest`` consumer in the framework). ``from_n`` defaults to the
    version immediately preceding the resolved ``to`` version.

    The right-hand directory is resolved first and the left-hand one is
    validated second, so a missing ``to_n`` is reported before a missing
    ``from_n``. Predecessor enumeration under ``thread_dir`` runs only
    when ``from_n`` is omitted: an explicit ``--from`` names its own
    directory and needs no predecessor (issue #1671).

    Raises :class:`VersionPairError` -- never crashes with a bare
    filesystem exception -- when:

    - no version directories exist for ``slug`` under ``thread_dir``;
    - an explicitly-requested ``--from``/``--to`` version does not exist;
    - only one version exists and ``from_n`` was not given explicitly
      (the documented single-version-thread degrade-gracefully case --
      there is nothing to diff it against yet, so this asks the operator
      to be explicit once a second version exists rather than guessing).
    """

    thread_dir = Path(thread_dir)

    if to_n is not None:
        to_path = thread_dir / f"{slug}.{to_n}"
        if not to_path.is_dir():
            raise VersionPairError(f"version directory not found: {to_path}")
    else:
        latest = resolve_latest(thread_dir, slug)
        if latest is None:
            raise VersionPairError(
                f"no version directories found for slug {slug!r} under "
                f"{thread_dir} (expected {slug}.1, {slug}.2, ...)"
            )
        to_path = latest

    if from_n is not None:
        from_path = thread_dir / f"{slug}.{from_n}"
        if not from_path.is_dir():
            raise VersionPairError(f"version directory not found: {from_path}")
        return from_path, to_path

    versions = enumerate_versions(thread_dir, slug)
    to_resolved_n: Optional[int] = to_n
    if to_resolved_n is None:
        resolved_target = to_path.resolve() if to_path.is_symlink() else to_path
        match = _VERSION_DIR_RE.match(resolved_target.name)
        if match:
            to_resolved_n = int(match.group("n"))
        elif versions:
            to_resolved_n = versions[-1]
    earlier = [v for v in versions if to_resolved_n is not None and v < to_resolved_n]
    if not earlier:
        raise VersionPairError(
            f"only one version directory exists for slug {slug!r} "
            f"({to_path}); nothing to diff it against yet. Pass "
            "--from explicitly once a second version exists."
        )
    from_path = thread_dir / f"{slug}.{earlier[-1]}"
    return from_path, to_path


def resolve_version_dir(version_dir: Path) -> Path:
    """Follow a selected version symlink to its directory target (#1645).

    Use the returned directory for both the body and critic discovery.
    Critic siblings are named after the directory, and a version symlink
    can advance between reads. The selected path is returned as-is for
    real directories (including a real ``<slug>.latest`` directory) and
    when the target cannot be resolved or verified as a directory.
    """

    version_dir = Path(version_dir)
    try:
        if not version_dir.is_symlink():
            return version_dir
        target = version_dir.resolve()
        if target.is_dir():
            return target
    except (OSError, RuntimeError):
        return version_dir
    return version_dir


def _deslop_cleaned(thread_dir: Path) -> Path:
    return Path(thread_dir) / "emit" / "cleaned.txt"


def _deslop_rationale(thread_dir: Path) -> Path:
    return Path(thread_dir) / "emit" / "rationale.md"


def resolve_deslop_pair(
    thread_dir: Path, origin: Path
) -> Tuple[Path, Path, Optional[Path]]:
    """Resolve ``(origin_file, cleaned_file, rationale_file_or_None)``.

    ``thread_dir`` is a deslop scratch thread directory -- the one
    ``anvil/skills/deslop/lib/orchestrate.py::emit()`` wrote
    ``emit/cleaned.txt`` (+ ``emit/rationale.md``, + ``emit/changes.diff``
    for file-origin inputs) under. ``origin`` is the source file path
    (deslop's ``emit()`` never persists the origin path to disk -- it is
    the operator's own input to the deslop run -- so it must be supplied
    here explicitly rather than inferred).

    Raises :class:`VersionPairError` when ``emit/cleaned.txt`` or
    ``origin`` does not exist.
    """

    thread_dir = Path(thread_dir)
    origin = Path(origin)

    cleaned = _deslop_cleaned(thread_dir)
    if not cleaned.is_file():
        raise VersionPairError(
            f"{cleaned} does not exist -- run the deslop `emit` step first"
        )
    if not origin.is_file():
        raise VersionPairError(f"origin file not found: {origin}")

    rationale = _deslop_rationale(thread_dir)
    return origin, cleaned, (rationale if rationale.is_file() else None)


# ---------------------------------------------------------------------------
# Output guard (issue #1628)
# ---------------------------------------------------------------------------


def _directory_entries(parent: Path) -> dict[str, Path]:
    try:
        return {child.name: child for child in sorted(parent.iterdir())}
    except OSError as exc:
        raise OutputInspectionError(
            f"cannot list directory {parent}: {exc.strerror or exc}"
        ) from exc


def _same_entry(parent: Path, first: str, second: str, entries: dict[str, Path]) -> bool:
    """Whether the filesystem treats two names as spellings of one entry."""

    if first == second:
        return True
    if first in entries:
        if second in entries:
            return False
        first, second = second, first
    # Probe the unlisted spelling first. Compare the entries themselves:
    # distinct symlinks may lead to the same directory.
    first_stat = _stat_if_present(parent / first, follow_symlinks=False)
    if first_stat is None:
        return False
    second_stat = _stat_if_present(parent / second, follow_symlinks=False)
    return second_stat is not None and os.path.samestat(first_stat, second_stat)


def _sibling_dirs(version_dir: Path, entries: dict[str, Path]) -> List[Path]:
    """Every existing ``<version_dir>.<tag>/`` directory next to it.

    Same shape rule as ``anvil.lib.critics.discover_critics`` (one tag
    segment, so ``acme.2.1`` and ``acme.20`` are not siblings of
    ``acme.2``) but WITHOUT its "holds a recognizable review" filter:
    ``anvil/lib/snippets/version_layout.md`` makes every
    ``<thread>.{N}.<tag>/`` sibling immutable once written -- critic,
    pre-draft and terminal alike -- so a payload-less or malformed one is
    protected as well. An inspection error leaves the export unsafe.
    """

    found: List[Path] = []
    for child in entries.values():
        stem, _, tag = child.name.rpartition(".")
        if stem in ("", ".", "..") or not tag:
            continue
        if not _same_entry(version_dir.parent, version_dir.name, stem, entries):
            continue
        try:
            if stat.S_ISDIR(child.stat().st_mode):
                found.append(child)
        except (FileNotFoundError, NotADirectoryError):
            continue
        except OSError as exc:
            raise OutputInspectionError(
                f"cannot inspect {child}: {exc.strerror or exc}"
            ) from exc
    return found


def version_dir_inputs(
    version_dir: Path,
    *,
    resolved_dir: Optional[Path] = None,
    role: str = "selected version directory",
    why: str = _INPUT_WHY,
    entries: Optional[dict[str, Path]] = None,
) -> List[ProtectedInput]:
    """The protected trees for one version dir.

    The version dir itself and each of its ``<version_dir>.<tag>/``
    siblings. When ``version_dir`` is a ``.latest`` pin (a symlink --
    ``resolve_version_pair`` returns the pin, not its target) the
    directory it resolves to and *that* directory's siblings are listed
    too: ``acme.latest`` -> ``acme.2`` makes ``acme.2.review`` an input
    even when no ``acme.latest.review`` link exists. Pass the directory
    already resolved for the body and review as ``resolved_dir`` so those
    inputs stay protected even if the pin advances during the run.

    Siblings are protected whether or not this run reads them (i.e. also
    under ``--no-review-overlay``): the flag chooses what is rendered, not
    which directories the framework treats as immutable. ``role`` names
    the version dir and ``why`` the version dir and its siblings in a
    refusal. A caller enumerating versions can reuse the entries it just
    listed in ``version_dir.parent``.
    """

    version_dir = Path(version_dir)
    inputs: List[ProtectedInput] = []
    candidates = [version_dir]
    resolved = (
        Path(resolved_dir) if resolved_dir is not None
        else Path(os.path.realpath(version_dir))
    )
    if resolved.absolute() != version_dir.absolute():
        candidates.append(resolved)
    for candidate in candidates:
        inputs.append(ProtectedInput(candidate, role, tree=True, why=why))
        siblings_in = entries
        if siblings_in is None or candidate.parent != version_dir.parent:
            siblings_in = _directory_entries(candidate.parent)
        for sibling in _sibling_dirs(candidate, siblings_in):
            inputs.append(
                ProtectedInput(
                    sibling,
                    f"sibling directory of {candidate.name}",
                    tree=True,
                    why=why,
                )
            )
    return inputs


def thread_version_inputs(thread_dir: Path, slug: str) -> List[ProtectedInput]:
    """The protected trees for every ``<slug>.<N>`` dir under ``thread_dir``.

    Each version dir of the thread and each of its ``<version_dir>.<tag>``
    siblings, whether or not the comparison selected it (issue #1694): a
    version dir is immutable once written whichever version is displayed,
    so an export into one this diff never opens is refused like one into
    a selected version. A selected dir is listed too, under the same
    ``role``; a caller that adds the selected inputs first keeps their
    message.

    Unlike :func:`enumerate_versions` this is the export guard, so it
    fails closed and asks the filesystem which directories belong to
    ``slug``: :class:`OutputInspectionError` is raised when the thread
    dir cannot be listed or a matching child cannot be inspected, and on a
    case-folding filesystem ``acme.3`` is the directory ``ACME.3`` names,
    which is where ``--out`` would land.
    """

    thread_dir = Path(thread_dir)
    entries = _directory_entries(thread_dir)
    inputs: List[ProtectedInput] = []
    for child in entries.values():
        _, dot, ordinal = child.name.rpartition(".")
        if not dot or not ordinal.isdecimal():
            continue
        requested = f"{slug}.{ordinal}"
        if not _same_entry(thread_dir, requested, child.name, entries):
            continue
        info = _stat_if_present(child)
        if info is not None and stat.S_ISDIR(info.st_mode):
            inputs += version_dir_inputs(
                child, role=_UNSELECTED_ROLE, why=_IMMUTABLE_WHY, entries=entries
            )
    return inputs


def deslop_inputs(thread_dir: Path, origin: Path) -> List[ProtectedInput]:
    """The protected files for a deslop run: origin, cleaned, rationale.

    ``emit/rationale.md`` is listed whether or not it exists. It is the
    slot this viewer reads rationale from, so HTML exported there would be
    parsed as rationale bullets by the next run (and overwritten by the
    next deslop ``emit``). The rest of the scratch thread is not an input:
    an export beside ``emit/`` stays available. The two ``emit/`` paths
    come from the same helpers ``resolve_deslop_pair`` reads through, so
    what is protected cannot drift from what is read.
    """

    cleaned = _deslop_cleaned(thread_dir)
    return [
        ProtectedInput(Path(origin), "deslop origin file"),
        ProtectedInput(cleaned, "deslop cleaned file"),
        ProtectedInput(
            _deslop_rationale(thread_dir), "deslop rationale file", case_probe=cleaned
        ),
    ]


def _stat_if_present(
    path: Path,
    *,
    follow_symlinks: bool = True,
    absent_errors: tuple[type[OSError], ...] = (FileNotFoundError,),
) -> Optional[os.stat_result]:
    try:
        return path.stat(follow_symlinks=follow_symlinks)
    except absent_errors:
        return None
    except OSError as exc:
        raise OutputInspectionError(
            f"cannot inspect {path}: {exc.strerror or exc}"
        ) from exc


def _same_path(a: Path, b: Path, *, case_probe: Optional[Path] = None) -> bool:
    """Compare file identities, falling back to names for missing paths."""

    # Inspect both paths so a missing export cannot mask an unreadable input.
    a_stat = _stat_if_present(a)
    # An unresolved include below a regular file cannot identify an input.
    b_stat = _stat_if_present(b, absent_errors=(FileNotFoundError, NotADirectoryError))
    if a_stat is not None and b_stat is not None:
        return os.path.samestat(a_stat, b_stat)

    a_real = os.path.realpath(a)
    b_real = os.path.realpath(b)
    if a_real == b_real:
        return True
    if case_probe is None or a_stat is not None or b_stat is not None:
        return False

    a_parent, a_name = os.path.split(a_real)
    b_parent, b_name = os.path.split(b_real)
    return (
        a_name.casefold() == b_name.casefold()
        and _same_path(Path(a_parent), Path(b_parent))
        and _same_path(Path(b_parent), case_probe.parent)
        and _directory_folds_case(case_probe)
    )


def _directory_folds_case(probe: Path) -> bool:
    """Check how an existing filename is looked up in its own directory."""

    alternate = probe.with_name(probe.name.swapcase())
    if not _same_path(probe, alternate):
        return False

    # Two entries on a case-sensitive filesystem can share an inode.
    try:
        names = {entry.name for entry in probe.parent.iterdir()}
    except OSError as exc:
        raise OutputInspectionError(
            f"cannot list directory {probe.parent}: {exc.strerror or exc}"
        ) from exc
    return not {probe.name, alternate.name}.issubset(names)


def check_output_path(out: Path, protected: Iterable[ProtectedInput]) -> None:
    """Refuse an ``--out`` destination that would write to an input.

    Raises :class:`OutputConflictError` when ``out`` names a protected
    path or points into a protected tree, including linked directories.
    Resolve symlinks before applying any following ``..``. Compare the
    resolved destination and its parents to directories reachable from
    the protected tree, and compare files by identity to catch aliases
    such as a hard link in another directory.

    A destination outside every protected path returns ``None``; nothing
    is created, opened or written here either way.
    """

    out = Path(out)
    resolved = Path(os.path.realpath(out))
    ancestors = resolved.parents
    destination_ids = None
    visited = set()
    for item in protected:
        path, role = item.path, item.role
        if _same_path(resolved, path, case_probe=item.case_probe):
            relation = "it is"
        elif not item.tree:
            continue
        elif any(_same_path(ancestor, path) for ancestor in ancestors):
            relation = "it is inside"
        else:
            if destination_ids is None:
                destination_ids = set()
                for candidate in (resolved, *ancestors):
                    info = _stat_if_present(candidate)
                    if info is not None:
                        destination_ids.add((info.st_dev, info.st_ino))
            match = _matching_tree_path(resolved, path, destination_ids, visited)
            if match is None:
                continue
            alias, kind = match
            relation = "it is"
            if kind == "directory" and not _same_path(resolved, alias):
                relation = "it is inside"
            path, role = alias, f"{kind} inside {path}"
        raise OutputConflictError(
            f"refusing to write --out {out}: {relation} {path} "
            f"({role}), {item.why} -- pass a different --out location."
        )


def _matching_tree_path(
    out: Path,
    tree: Path,
    destination_ids: set[Tuple[int, int]],
    visited: set[Tuple[int, int]],
) -> Optional[Tuple[Path, str]]:
    """Find a protected file or directory that the export would write to or under.

    ``visited`` collects the identities of the directories inspected in
    this check, across every protected tree: one reached from several
    trees (a figures directory each version links) answers the same two
    questions for each, so it is inspected once.
    """

    def on_error(exc: OSError) -> None:
        raise OutputInspectionError(
            f"cannot list directory {exc.filename or tree}: {exc.strerror or exc}"
        ) from exc

    # Follow linked subdirectories so their files are protected under all
    # names. Prune directories already visited to break symlink cycles.
    for directory, subdirectories, filenames in os.walk(
        tree, topdown=True, onerror=on_error, followlinks=True
    ):
        directory_path = Path(directory)
        directory_stat = _stat_if_present(directory_path)
        if directory_stat is None:
            subdirectories.clear()
            continue
        identity = (directory_stat.st_dev, directory_stat.st_ino)
        if identity in visited:
            subdirectories.clear()
            continue
        visited.add(identity)
        for filename in filenames:
            path = directory_path / filename
            if _same_path(out, path):
                return path, "file"
        if identity in destination_ids:
            return directory_path, "directory"
    return None


# ---------------------------------------------------------------------------
# TeX include trees (issue #1663)
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class TexSource:
    """One file of a version's ``\\input``/``\\include`` tree.

    ``path`` is the file's location relative to its version dir, with
    ``/`` separators (``sections/results.tex``). ``file`` is where it is on
    disk. ``include_key`` retains the include relationship so a child whose
    path is ambiguous in either version can be paired by its includer.
    """

    path: str
    file: Path
    include_key: Tuple[str, ...] = ()


@dataclass(frozen=True)
class TexTree:
    """The TeX sources one version brings to a comparison.

    ``sources`` lists the entry file first, then each reached include
    relationship, in document order. Pairing groups relationships that
    refer to the same unambiguous section path. ``unresolved`` carries one
    operator-facing message per ``\\input``/``\\include`` with no file behind
    it: the paper is not fully known on this side, and whatever those
    includes held was not compared. ``unreached`` is those same includes,
    one per message and in the same order, under the path and include key
    their file would be paired by; ``file`` is where the source is
    expected, not one that was read.
    """

    sources: Tuple[TexSource, ...]
    unresolved: Tuple[str, ...]
    unreached: Tuple[TexSource, ...] = ()

    @property
    def entry(self) -> TexSource:
        return self.sources[0]

    @property
    def sections(self) -> Tuple[TexSource, ...]:
        return self.sources[1:]


@dataclass(frozen=True)
class FilePair:
    """Two files to diff against each other, and the name the page gives them.

    A ``None`` ``left`` or ``right`` means the file was not read on that
    side. ``left_unavailable`` / ``right_unavailable`` true say why: the
    version includes it, but its source could not be read, so the other
    side's copy is neither an addition nor a removal. A ``None`` ``path``
    is the single-file page, which names no file.
    """

    path: Optional[str]
    left: Optional[Path]
    right: Optional[Path]
    left_unavailable: bool = False
    right_unavailable: bool = False


def _version_relative(file: Path, version_dir: Path) -> str:
    # ``relative_to`` keeps a ``..`` that follows a symlinked directory;
    # ``relpath`` would collapse it and merge two different include names.
    try:
        return file.relative_to(version_dir).as_posix()
    except ValueError:
        return Path(os.path.relpath(file, version_dir)).as_posix()


def resolve_tex_tree(version_dir: Path, entry: Path) -> TexTree:
    """Resolve the ``\\input``/``\\include`` tree rooted at ``entry``.

    ``entry`` is the body file :func:`resolve_body_file` picked for
    ``version_dir`` (its master). The walk is
    ``anvil.lib.tex_includes.resolve_tex_inputs`` -- the resolver the
    paper review reads through -- with the same tree traversal rules:
    comment-aware, ``.tex``-defaulting, cycle-safe, and
    blind to any ``.tex`` file the master does not reach. Each source is
    named by the path it is included under, relative to ``version_dir``
    (a symlink keeps its own name, not its target's), which is how two
    versions are lined up.

    Invalid UTF-8 bytes are replaced, matching the diff CLI text reader.
    Raises :class:`VersionPairError` if the master cannot be read or the
    resolver raises an I/O error. Missing or unreadable children reported
    by the resolver appear in ``unresolved`` and, with the identity they
    would have been paired under, in ``unreached``.
    """

    version_dir = Path(version_dir).resolve()
    try:
        resolved = resolve_tex_inputs(entry, errors="replace")
    except OSError as exc:
        raise VersionPairError(
            f"could not resolve the TeX sources under {version_dir}: {exc}"
        ) from exc
    if not resolved.files:
        raise VersionPairError(f"could not read the TeX master: {entry}")

    def source(include: TexInclude) -> TexSource:
        return TexSource(
            path=_version_relative(include.name, version_dir),
            file=include.file,
            include_key=(
                _version_relative(include.key[0], version_dir),
                *(part.as_posix() for part in include.key[1:]),
            ),
        )

    # The resolver reports the including file by its real path; show the
    # (first) name the author included it under.
    names = {file: name for name, file in reversed(resolved.includes)}
    unresolved = tuple(
        f"{target} — included from "
        f"{_version_relative(names.get(Path(including), Path(including)), version_dir)} — "
        "unavailable on this side, not compared"
        for target, including in resolved.missing
    )
    return TexTree(
        sources=tuple(source(include) for include in resolved.include_sources),
        unresolved=unresolved,
        unreached=tuple(source(include) for include in resolved.unreached),
    )


def pair_tex_trees(left: TexTree, right: TexTree) -> List[FilePair]:
    """Line two versions' TeX trees up file by file.

    The entry files are paired whatever they are named -- they are the two
    versions' masters -- and every other source is paired by
    version-relative path. When a path names different backing files
    within either version, or the same relationship acquires a different
    path across versions, use the include relationship on both sides.
    A section only one version reaches is still listed,
    against ``None``, so the page can say it was added or removed. A
    section both versions include but one of them cannot read is paired
    like any other, with the side that could not read it marked
    unavailable. One that a version cannot read and the other does not
    include is not listed: the page's list of sources not compared
    already names it.
    The entry comes first, then the left version's sections in document
    order, then any section only the right version reaches.
    """

    pairs = [
        FilePair(
            path=_pair_label(left.entry.path, right.entry.path),
            left=left.entry.file,
            right=right.entry.file,
        )
    ]
    ambiguous = set()
    names_by_key = {}
    for tree in (left, right):
        files_named = {}
        for source in tree.sources:
            files_named.setdefault(source.path, set()).add(source.file)
            if source.include_key:
                names_by_key.setdefault(source.include_key, set()).add(source.path)
        ambiguous.update(path for path, files in files_named.items() if len(files) > 1)
    # The same include can acquire a different projected name when its
    # target changes (for example, a symlink changes the meaning of "..").
    # Pair those relationships by their include keys as well.
    for names in names_by_key.values():
        if len(names) > 1:
            ambiguous.update(names)

    def section_key(source: TexSource) -> Tuple[str, ...]:
        if source.path in ambiguous and source.include_key:
            return source.include_key
        return (source.path,)

    def sections_by_key(
        tree: TexTree,
    ) -> Tuple[dict[Tuple[str, ...], TexSource], dict[Tuple[str, ...], TexSource]]:
        """The tree's sections by pairing key: those it read, then those it
        includes but could not read."""
        entry_key = section_key(tree.entry)
        read: dict[Tuple[str, ...], TexSource] = {}
        unread: dict[Tuple[str, ...], TexSource] = {}
        for source in tree.sections:
            key = section_key(source)
            if key != entry_key:
                read.setdefault(key, source)
        for source in tree.unreached:
            key = section_key(source)
            if key != entry_key:
                unread.setdefault(key, source)
        return read, unread

    left_read, left_unread = sections_by_key(left)
    right_read, right_unread = sections_by_key(right)
    both_unread = (key for key in left_unread if key in right_unread)
    for key in dict.fromkeys((*left_read, *right_read, *both_unread)):
        before = left_read.get(key)
        after = right_read.get(key)
        pairs.append(
            FilePair(
                " > ".join(key),
                before.file if before else None,
                after.file if after else None,
                left_unavailable=before is None and key in left_unread,
                right_unavailable=after is None and key in right_unread,
            )
        )
    return pairs


def _pair_label(left: str, right: str) -> str:
    return left if left == right else f"{left} → {right}"
