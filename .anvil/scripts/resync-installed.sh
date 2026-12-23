#!/usr/bin/env bash
# resync-installed.sh - Refresh installed Anvil surfaces from the recorded source (#894 — C7).
#
# Anvil is a COPY installer: `scripts/install-anvil.sh` copies framework
# code, roles, skill bodies, and the Claude/agent registration shims from an
# Anvil source checkout into a consumer repo's `.anvil/` and `.claude/`
# trees. A fix merged to the source repo's `main` does NOT reach an
# already-installed consumer until the installer is re-run — the same class
# of drift Loom's `resync-installed.sh` (`.loom/scripts/resync-installed.sh`)
# and Repo Skills' resync command close for their own copy footprints.
#
# This script ships INTO a consumer repo at `.anvil/scripts/resync-installed.sh`
# (written by `scripts/install-anvil.sh`, mirroring this file). It is a thin,
# deliberately non-reimplementing delegator: it resolves the recorded Anvil
# source checkout, reads the currently-installed skill set from the tracked
# manifest, and re-invokes THAT source's own `scripts/install-anvil.sh`
# against the consumer repo with exactly that skill set and no `--force`.
#
# Why delegate instead of re-copying files itself (unlike Loom's resync,
# which walks defaults/ directly): `install-anvil.sh` already owns the full
# safety contract this needs —
#   * per-skill hash-tracked "consumer modified? preserve; else auto-upgrade"
#     decision (Stage 7) — reimplementing that here would either duplicate a
#     few hundred lines of tested logic or silently regress its precision;
#   * skip-if-exists writes for consumer-owned scaffolds (gitignore, themes,
#     voice docs);
#   * `--dry-run` that reports every planned write without touching disk;
#   * Stage 7.6's removed-skill prune, which by construction NEVER fires here
#     (see NEVER UNINSTALLS below).
# Re-running the installer with the SAME skill selection and no `--force` IS
# the non-destructive refresh — this script's whole job is resolving *which*
# installer to re-run and *which* skills to pass it.
#
# NEVER UNINSTALLS: the skill set passed to the re-invoked installer is read
# directly from the target's OWN `.anvil/install-metadata.json` `installed_skills`
# (the same list a bare re-run of the installer would reconcile against, per
# Stage 7.6's provenance-checked prune). Passing back exactly what was already
# installed means the prune's "previously installed, not in the current
# selection" removal condition can never be satisfied by this script.
#
# SOURCE RESOLUTION (sidecar-then-inline fallback, matching the
# `/repo:update-tools` contract documented in `.claude/commands/repo/update-tools.md`):
#   1. `.anvil/.install-local.json` (gitignored sidecar, issue #894) — `anvil_source`.
#   2. `.anvil/install-metadata.json`'s `anvil_source` field — legacy inline
#      installs that predate the #894 sidecar split still carry it there.
#   3. Neither resolves -> error (nothing to resync from; re-run the
#      installer manually from a source checkout instead).
#
# LINKED INSTALLS (issue #1563; INSTALLER-CONTRACT L7 / L6) have nothing to
# refresh. `install.sh --link` (issue #1562) points a consumer at an Anvil
# channel under a link root through directory symlinks -- `.anvil/scripts`
# among them, which is how this file is reached in that mode -- and the
# channel decides the Anvil version, so there is no source checkout to
# re-run and nothing to copy. The manifest's `mode` is read before anything
# below: for `"linked"` this script writes nothing (not under the consumer,
# never under the link root, which may be read-only) and only checks that
# the channel still satisfies the repo, against the two facts the manifest
# records: the `layout_version` it was linked at, and `min_version`, the
# oldest Anvil version the repo is known to work with.
#   * channel layout_version equal, channel VERSION >= min_version
#       -> exit 0, "linked: nothing to refresh".
#   * anything else (layout differs, VERSION below min_version, or the
#       channel is missing / dangling / unreadable) -> exit 2 naming the
#       exact difference and the `install.sh --link` / `install.sh --host`
#       command that resolves it.
#
# Usage:
#   ./.anvil/scripts/resync-installed.sh              # sync; report what changed
#   ./.anvil/scripts/resync-installed.sh --dry-run     # preview only; write nothing
#   ./.anvil/scripts/resync-installed.sh --quiet       # only report the summary + errors
#   ./.anvil/scripts/resync-installed.sh --help        # show this usage
#
# Exit codes:
#   0 - Success (or --dry-run with no error; or a linked install whose
#       channel still satisfies the repo).
#   1 - Error (no .anvil/ install found, no manifest, no resolvable source
#       checkout, or the re-invoked installer itself exited non-zero).
#   2 - A linked install whose channel no longer satisfies the repo (see
#       LINKED INSTALLS above). Nothing was written.
set -euo pipefail

if [[ -t 1 ]]; then
  RED=$'\033[0;31m'
  GREEN=$'\033[0;32m'
  BLUE=$'\033[0;34m'
  YELLOW=$'\033[1;33m'
  NC=$'\033[0m'
else
  RED=""; GREEN=""; BLUE=""; YELLOW=""; NC=""
fi

err()  { echo "${RED}error: $*${NC}" >&2; }
info() { echo "${BLUE}> $*${NC}"; }
ok()   { echo "${GREEN}  ok: $*${NC}"; }
warn() { echo "${YELLOW}  warn: $*${NC}"; }

usage() {
  awk 'NR==1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
  exit 0
}

DRY_RUN=false
QUIET=false
for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=true ;;
    --quiet|-q) QUIET=true ;;
    -h|--help) usage ;;
    *)
      err "unknown argument: $arg (try --help)"
      exit 1
      ;;
  esac
done

# ----- resolve the consumer repo root ---------------------------------------
# This script is always installed at a fixed relative location within a
# consumer install (<repo>/.anvil/scripts/resync-installed.sh -- a symlink
# into the channel, for a linked consumer), so the repo root is derived from
# the script's OWN path first -- deterministic regardless of the caller's cwd
# or git state, forge-optional (Anvil never requires git in the target), and
# immune to a stray git repo elsewhere on the invoker's cwd stack. Resolution
# order (INSTALLER-CONTRACT L4; uninstall-anvil.sh resolves the same way):
#   1. $CLAUDE_PROJECT_DIR, when set and it holds .anvil/ -- the directory an
#      agent session runs in, which beats every guess below.
#   2. The LOGICAL directory the script was invoked from (cd -L / pwd -L),
#      when that is <root>/.anvil/scripts. Logical on purpose: a linked
#      consumer's .anvil/scripts is a symlink into the channel, and its
#      physical path names the channel tree, not the consumer.
#   3. The git toplevel (for a checked-out copy of this file invoked
#      standalone, e.g. under test), when it holds .anvil/.
#   4. The current directory.
SCRIPT_DIR="$(cd -L "$(dirname "${BASH_SOURCE[0]}")" && pwd -L)"
REPO_ROOT=""
if [[ -n "${CLAUDE_PROJECT_DIR:-}" && -d "$CLAUDE_PROJECT_DIR/.anvil" ]]; then
  REPO_ROOT="$CLAUDE_PROJECT_DIR"
fi
if [[ -z "$REPO_ROOT" && "$(basename "$SCRIPT_DIR")" == "scripts" && "$(basename "$(dirname "$SCRIPT_DIR")")" == ".anvil" ]]; then
  REPO_ROOT="$(dirname "$(dirname "$SCRIPT_DIR")")"
fi
if [[ -z "$REPO_ROOT" || ! -d "$REPO_ROOT/.anvil" ]]; then
  if GIT_TOP="$(git rev-parse --show-toplevel 2>/dev/null)" && [[ -d "$GIT_TOP/.anvil" ]]; then
    REPO_ROOT="$GIT_TOP"
  fi
fi
[[ -n "$REPO_ROOT" ]] || REPO_ROOT="$(pwd)"

[[ -d "$REPO_ROOT/.anvil" ]] || { err "no .anvil/ found at $REPO_ROOT -- nothing to resync (run the installer first)"; exit 1; }

MANIFEST="$REPO_ROOT/.anvil/install-metadata.json"
[[ -f "$MANIFEST" ]] || { err "no .anvil/install-metadata.json found at $REPO_ROOT -- nothing to resync"; exit 1; }

SIDECAR="$REPO_ROOT/.anvil/.install-local.json"

# ----- resolve the Anvil source checkout (sidecar -> legacy inline) --------
read_json_string_field() {
  # $1 = file, $2 = field name. Pure-bash grep/sed (no jq dependency),
  # mirroring install-anvil.sh's own manifest-parsing helpers. Flattens
  # newlines first so the parse is independent of one-line vs. pretty-printed
  # JSON; `|| true` guards the no-match branch under `set -o pipefail`.
  local file="$1" field="$2"
  [[ -f "$file" ]] || { echo ""; return; }
  tr '\n' ' ' < "$file" \
    | grep -oE "\"$field\"[[:space:]]*:[[:space:]]*\"[^\"]*\"" \
    | head -n1 \
    | sed -E "s/.*\"$field\"[[:space:]]*:[[:space:]]*\"([^\"]*)\".*/\\1/" \
    || true
}

read_json_integer_field() {
  # $1 = file, $2 = field name. The unquoted-integer counterpart of
  # read_json_string_field (a linked manifest's layout_version is a JSON
  # integer). Empty when absent.
  local file="$1" field="$2"
  [[ -f "$file" ]] || { echo ""; return; }
  tr '\n' ' ' < "$file" \
    | grep -oE "\"$field\"[[:space:]]*:[[:space:]]*-?[0-9]+" \
    | head -n1 \
    | sed -E "s/.*\"$field\"[[:space:]]*:[[:space:]]*(-?[0-9]+).*/\\1/" \
    || true
}

# True when $1 >= $2 as X.Y.Z versions. `sort -V` orders them numerically per
# component (as scripts/check-surface-version-bump.sh compares VERSIONs); a
# plain string comparison would rank 0.11.9 above 0.11.10.
version_ge() {
  [[ "$1" == "$2" ]] && return 0
  [[ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | tail -n 1)" == "$1" ]]
}

# ----- linked install: nothing to refresh (header, LINKED INSTALLS) ----------
# Writes nothing anywhere and exits: 0 when the channel still satisfies the
# repo, 2 naming the exact difference when it does not. Every read of the
# channel goes through its directory path, so a dangling channel is a
# refusal, never a write attempt.
linked_resync() {
  local link_root channel layout min_version channel_dir channel_version channel_layout
  link_root="$(read_json_string_field "$MANIFEST" link_root)"
  channel="$(read_json_string_field "$MANIFEST" channel)"
  layout="$(read_json_integer_field "$MANIFEST" layout_version)"
  min_version="$(read_json_string_field "$MANIFEST" min_version)"
  if [[ -z "$link_root" || -z "$channel" || -z "$layout" || -z "$min_version" ]]; then
    err "linked manifest at $MANIFEST lacks link_root / channel / layout_version / min_version -- cannot tell whether the channel still satisfies this repo"
    err "re-link this repo to write a complete manifest: install.sh --link $REPO_ROOT"
    exit 2
  fi
  channel_dir="${link_root%/}/anvil/$channel"
  info "linked install: $REPO_ROOT -> channel '$channel' ($channel_dir)"
  if [[ ! -d "$channel_dir" ]]; then
    err "channel '$channel' is missing or dangling at $channel_dir -- nothing was refreshed"
    err "install and activate it: install.sh --host --root $link_root --channel $channel"
    err "or re-link this repo to a channel that is installed: install.sh --link=<channel> $REPO_ROOT"
    exit 2
  fi
  if [[ ! -r "$channel_dir/VERSION" || ! -r "$channel_dir/layout_version" ]]; then
    err "channel '$channel' at $channel_dir has no readable VERSION / layout_version file -- nothing was refreshed"
    err "re-install it: install.sh --host --root $link_root --channel $channel"
    err "or re-link this repo to a channel that is installed: install.sh --link=<channel> $REPO_ROOT"
    exit 2
  fi
  channel_version="$(tr -d '[:space:]' < "$channel_dir/VERSION")"
  channel_layout="$(tr -d '[:space:]' < "$channel_dir/layout_version")"
  if [[ ! "$channel_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$channel_layout" =~ ^[0-9]+$ ]]; then
    err "channel '$channel' at $channel_dir carries an invalid VERSION ('$channel_version') or layout_version ('$channel_layout') -- nothing was refreshed"
    err "re-install it: install.sh --host --root $link_root --channel $channel"
    err "or re-link this repo to a channel that is installed: install.sh --link=<channel> $REPO_ROOT"
    exit 2
  fi
  if [[ "$channel_layout" != "$layout" ]]; then
    err "layout_version differs: this repo was linked at $layout, channel '$channel' carries $channel_layout -- nothing was refreshed"
    err "re-install a current channel: install.sh --host --root $link_root --channel $channel"
    err "or re-link this repo to adopt the channel's layout: install.sh --link=$channel $REPO_ROOT"
    exit 2
  fi
  if ! version_ge "$channel_version" "$min_version"; then
    err "channel '$channel' is at v$channel_version, below this repo's min_version v$min_version -- nothing was refreshed"
    err "move the channel to v$min_version or later: install.sh --host --activate <version> --channel $channel"
    exit 2
  fi
  ok "linked: nothing to refresh (channel '$channel' at v$channel_version, layout_version $channel_layout, min_version v$min_version)"
  if $DRY_RUN; then
    ok "dry-run complete -- no files were written"
  fi
  exit 0
}

if [[ "$(read_json_string_field "$MANIFEST" mode)" == "linked" ]]; then
  linked_resync
fi

ANVIL_SOURCE=""
SOURCE_FROM=""
if [[ -f "$SIDECAR" ]]; then
  ANVIL_SOURCE="$(read_json_string_field "$SIDECAR" "anvil_source")"
  [[ -n "$ANVIL_SOURCE" ]] && SOURCE_FROM="sidecar ($SIDECAR)"
fi
if [[ -z "$ANVIL_SOURCE" ]]; then
  # Legacy inline fallback: pre-#894 installs wrote anvil_source directly
  # into the tracked manifest.
  ANVIL_SOURCE="$(read_json_string_field "$MANIFEST" "anvil_source")"
  [[ -n "$ANVIL_SOURCE" ]] && SOURCE_FROM="legacy inline field in $MANIFEST"
fi

if [[ -z "$ANVIL_SOURCE" ]]; then
  err "could not resolve the Anvil source checkout (checked $SIDECAR and $MANIFEST)"
  err "re-run scripts/install-anvil.sh manually from a source checkout instead"
  exit 1
fi
if [[ ! -d "$ANVIL_SOURCE" ]]; then
  err "recorded Anvil source ($ANVIL_SOURCE, from $SOURCE_FROM) does not exist on this machine"
  exit 1
fi
INSTALLER="$ANVIL_SOURCE/scripts/install-anvil.sh"
[[ -f "$INSTALLER" ]] || { err "recorded Anvil source ($ANVIL_SOURCE) has no scripts/install-anvil.sh"; exit 1; }

info "resolved Anvil source: $ANVIL_SOURCE (via $SOURCE_FROM)"

# ----- resolve the currently-installed skill set ----------------------------
INSTALLED_SKILLS_BLOCK="$(tr '\n' ' ' < "$MANIFEST" \
  | grep -oE '"installed_skills"[[:space:]]*:[[:space:]]*\[[^]]*\]' \
  | head -n1)" || true

if [[ -z "$INSTALLED_SKILLS_BLOCK" ]]; then
  err "manifest at $MANIFEST has no installed_skills -- nothing to resync"
  exit 1
fi

INSTALLED_SKILLS_CSV="$(printf '%s' "$INSTALLED_SKILLS_BLOCK" \
  | sed -E 's/.*\[([^]]*)\].*/\1/' \
  | tr ',' '\n' \
  | sed -E 's/^[[:space:]]*"//; s/"[[:space:]]*$//' \
  | sed '/^$/d' \
  | paste -sd, -)"

if [[ -z "$INSTALLED_SKILLS_CSV" ]]; then
  err "manifest's installed_skills is empty -- nothing to resync"
  exit 1
fi

info "installed skill set (from manifest, unchanged by this resync): $INSTALLED_SKILLS_CSV"

# ----- re-invoke the resolved installer, non-destructively -----------------
# Never --force (preserves consumer-modified skill bodies via the existing
# hash-tracked skip logic); always passes back exactly the recorded skill
# selection (never uninstalls, see header note).
INSTALLER_ARGS=(-y "--skills=$INSTALLED_SKILLS_CSV")
$DRY_RUN && INSTALLER_ARGS+=(--dry-run)

info "running: $INSTALLER ${INSTALLER_ARGS[*]} $REPO_ROOT"

set +e
if $QUIET; then
  RESYNC_OUTPUT="$(bash "$INSTALLER" "${INSTALLER_ARGS[@]}" "$REPO_ROOT" 2>&1)"
  RESYNC_STATUS=$?
  # Quiet mode: surface only the lines that matter -- errors, warnings, the
  # per-file dry-run preview, and the Stage 11 summary block.
  printf '%s\n' "$RESYNC_OUTPUT" | grep -E \
    'error:|warn:|\[dry-run\]|^  (installed skills|would install|skipped overrides|would skip|target|would target):' \
    || true
else
  bash "$INSTALLER" "${INSTALLER_ARGS[@]}" "$REPO_ROOT"
  RESYNC_STATUS=$?
fi
set -e

if [[ "$RESYNC_STATUS" -ne 0 ]]; then
  err "the re-invoked installer exited non-zero ($RESYNC_STATUS)"
  exit 1
fi

if $DRY_RUN; then
  ok "dry-run complete -- no files were written"
else
  ok "resync complete"
fi
exit 0
