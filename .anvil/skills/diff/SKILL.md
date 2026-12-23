---
name: diff
description: Local, ephemeral, read-only word-level side-by-side prose diff viewer — compares two anvil version dirs, a deslop origin/cleaned pair, or two arbitrary files, with an optional `.review/` sidecar + rhetoric_lint overlay. Stdlib-only, localhost-bound, never writes to any input path.
domain: anvil
type: skill
user-invocable: true
---

# anvil:diff — Local side-by-side prose diff viewer

`anvil:diff` renders a **word-level**, side-by-side HTML diff between two
prose sources and serves it on `127.0.0.1` for one browser tab. It exists
because `git diff` (and any line-oriented diff) is the wrong tool for prose
review: a reflowed paragraph reads as "one deleted line, one added line"
even when three words changed. `anvil:diff` diffs word tokens, not lines,
so a pure rewrap renders as a near-empty diff instead of a wholesale
paragraph replacement.

```
python3 .anvil/anvil/skills/diff/lib/cli.py versions <thread-dir> <slug> [--from N] [--to N]
python3 .anvil/anvil/skills/diff/lib/cli.py deslop <thread-dir> --origin <path>
python3 .anvil/anvil/skills/diff/lib/cli.py files <left> <right>
```

(from the anvil source repo the path is
`anvil/skills/diff/lib/cli.py`; see `commands/diff.md` for the full
invocation, including the `uv run --project .anvil` form.)

It is the eighth utility skill (alongside `anvil:project-migrate`,
`anvil:rubric-rebackport`, `anvil:project-share`, `anvil:project-scout`,
`anvil:project-photos`, `anvil:project-book`, `anvil:help`) and, like
`anvil:help`, is **strictly read-only** — it never writes into a version
dir, an origin file, or any other input path. Non-interactive runs write
HTML to `--out` or print the path of an owner-only temporary file.
Explicit `--no-serve` without `--out` prints the HTML itself. An `--out`
that names an input, or lands inside a version dir of the compared
thread, is refused (see Constraints).

## Why it exists

Every revise pass produces a new immutable `{thread}.{N}/` version dir.
Comparing N to N+1 today means either eyeballing two files side by side
or running `git diff`, which is line-oriented and near-useless on
rewrapped prose. Review output and body text also live in different
files (`_review.json` sidecar vs. the body markdown/LaTeX), so deciding
whether a revise pass actually addressed a dim 9 finding means holding
two files and a JSON payload in your head. `anvil:diff` turns that into
one screen: the word-level diff, with rubric scores and `rhetoric_lint`
findings annotated inline on the lines they describe.

## Three input modes

1. **`versions <thread-dir> <slug> [--from N] [--to N]`** — the default
   and most common case. Resolves `{slug}.{N}` vs `{slug}.{N+1}` through
   `anvil.lib.latest_resolution.resolve_latest` (an operator's `.latest`
   pin is honored, matching every other `.latest` consumer in the
   framework). `--to` defaults to the `.latest`-resolved version;
   `--from` defaults to the version immediately before it. A
   single-version thread (nothing to diff yet) is a clean error, not a
   crash — pass `--from` explicitly once a second version exists. The
   body file inside each version dir is located by
   `lib/sources.py::resolve_body_file` (`<slug>.md`, then `<slug>.tex`,
   then the per-skill fixed body names such as `deck.md` and
   `report.md`, then a size-based fallback for custom filenames) — so a
   deck revision's `speaker-notes.md` is never diffed in place of the
   slides.
2. **`deslop <thread-dir> --origin <path>`** — diffs an
   `anvil:deslop` run's origin file against the `emit/cleaned.txt` it
   wrote (see `anvil/skills/deslop/lib/orchestrate.py::emit`), and
   attaches `emit/rationale.md`'s bullet list as document-level notes on
   the "cleaned" side. `anvil:deslop` never persists the origin path, so
   it must be supplied here explicitly.
3. **`files <left> <right>`** — the escape hatch: diff two arbitrary
   paths directly. No anvil-specific overlay context is inferred in this
   mode (there is no version dir or `.review/` sidecar concept for an
   arbitrary file pair) — the deterministic rhetoric-lint overlay still
   applies when `--lint` requests it.

## TeX threads: the whole `\input` tree is compared

A paper's body file is a master that `\input`s its sections, and a
revise pass usually edits a section, not the master. Diffing the two
masters alone then reports "identical — no differences" over a paper
that changed (issue #1663). So when both version dirs resolve to a
`.tex` body, `versions` mode compares the **tree**:

- `lib/sources.py::resolve_tex_tree` runs the framework's include
  resolver (`anvil.lib.tex_includes.resolve_tex_inputs` — the one the
  paper review reads through: comment-aware, `.tex`-defaulting,
  cycle-safe) over each master, and `pair_tex_trees` lines the two trees
  up file by file. The masters are paired whatever they are named;
  every other file is paired by its path inside the version dir
  (`sections/results.tex` with `sections/results.tex`) — the path it is
  included under, so a symlinked section keeps its own name, as do the
  files found beside it (`sections/primary/results.tex`). When two linked
  section files would give different files the same name in either
  version, or a retargeted link changes a child's projected path,
  each is paired and named after its includer on both sides
  (`sections/primary.tex > results.tex`). Retargeting a repeated section
  still compares its children, even when they share a backing file with
  another section. A symlinked master is resolved from the version dir,
  where TeX runs. A `.tex`
  file the master does not reach is never compared and never affects a name.
- The page gets one two-pane block per file
  (`anvil.lib.prose_diff.render_files_html`), headed by the file's path
  and `unchanged`, `changed`, `added` or `removed`, each with its own
  line numbers — an edit appears under the name of the section it was
  made in, at that section's line. The verdict line counts the files:
  `word-level diff (side-by-side) · 4 files compared, 1 changed`.
- When a section is missing or unreadable, the page lists the written
  `\input` target and its including file under the affected side
  ("Sources not compared (before)" or "(after)"). The readable sections
  are compared and the verdict ends `— comparison incomplete`. A section
  both versions include that one of them cannot read is headed
  `unavailable before` or `unavailable after` — never `added` or
  `removed`, since an unreadable source is not an edit — its pane on that
  side says "could not be read on this side", the other side's text is
  shown unmarked, and the verdict tallies it apart from the compared
  files (`· 3 files compared, 1 changed, 1 unavailable`).
- A single-file paper (no includes) gets the ordinary one-file page and
  verdict.

Review notes are placed as on a single-file page, against the masters:
a span naming a master's line is shown beside it, and a span naming an
included file is a document-level note that keeps it as its location.
The rhetoric lint runs over every compared file, so a finding sits in
the block it was found in.

## Sidecar overlay

The differentiator is not the diff — it is the diff **annotated with
anvil's own signals**, so "read the review JSON, then find the paragraph
it means" becomes one screen:

- **`.review/` sidecar** (`versions` mode only, unless `--no-review-overlay`):
  every critic sibling of each displayed revision (`anvil.lib.critics
  .discover_critics` / `load_review`) is translated into per-dimension
  score notes and per-finding notes. When a `.latest` symlink selects a
  revision, each pane uses its numbered target for both the body and
  critic discovery. The body and review stay on the selected revision
  even if the symlink advances during the run (#1645).
  A note sits inline on a line only when the critic's `evidence_span` (the documented
  `<path>:L<start>-L<end>` format — see `anvil/lib/review_schema.py`)
  names the body file that pane displays and that pane has a row for
  the start line. Every other note renders once as a document-level
  note on its own side at the top of the page. It keeps the original
  evidence span, including references to included files, lines past
  the body's end, slides, and PDF pages (#1651).
- **`rhetoric_lint`** (`--lint {left,right,both,none}`, default
  `right`): runs the deterministic `anvil.lib.rhetoric_lint` pass over
  the selected side(s) and renders each finding inline on the line it
  fired on (or as a document-level note when the finding is not
  line-anchored). This is where the #919 rule work becomes directly
  visible on the text it flags, instead of living in a JSON blob.

Both overlays **degrade gracefully**: a missing `.review/` sibling, a
malformed `_review.json`, or zero lint findings all render a perfectly
usable page with that section simply omitted — never an exception. See
`lib/overlay.py` for the non-throwing contract.

## Constraints (load-bearing, not decoration)

- **Stdlib only.** The diff engine and HTML renderer
  (`anvil.lib.prose_diff`) import only `difflib`, `html`, `re`,
  `dataclasses` — no web framework, no third-party HTML templating.
  Verified by `tests/lib/test_prose_diff.py`'s AST import-discipline
  check. The rendered page has **no CDN assets and no `<script>`** — it
  is a single self-contained HTML file that works fully offline.
- **Read-only, always.** No input path (version dir, origin file,
  `.review/` sidecar, arbitrary file) is ever written to. Verified by
  `tests/test_diff_readonly.py`'s SHA-256 zero-mutation contract across
  all three modes. There is **no in-browser editing** in v1 — "apply
  this hunk" is a deliberately deferred v2 design question (see
  Non-goals).
- **`--out` cannot be an input (#1628).** The HTML export is the one
  write this skill performs, so its destination is checked against the
  selected mode's inputs as soon as they are resolved — before anything
  is rendered, served or written
  (`lib/sources.py::check_output_path`). Refused, with exit `1`, a
  message naming the conflicting input, and nothing written:
  - `files` — either compared file;
  - `versions` — anything at or under a version dir of the compared
    thread or one of its `<version>.<tag>/` siblings, selected for the
    comparison or not (#1694: every version dir is immutable once
    written, so a digit typo in `--out` cannot overwrite a revision the
    diff never opens) — a *new* file there too, with or without
    `--no-review-overlay`, reached by its own name or through a
    `.latest` pin. A directory linked from a protected tree is also
    protected, including when `--out` uses its storage path directly.
    In TeX comparisons this also protects external includes, even when
    the viewer cannot read the chapter.
  - `deslop` — the origin file, `emit/cleaned.txt` and
    `emit/rationale.md` (the rationale slot is protected even when the
    run has no rationale).

  The export checks filesystem identity, including relative paths,
  `..` components, symlinks and hard links. If a permission or I/O
  error prevents the check, the command exits `1` and names the path
  it could not inspect. A separate report can be written beside the
  compared files or next to the version directories.
- **Localhost bind, ephemeral, no auth.** `lib/server.py::build_server`
  only ever binds `127.0.0.1` (`ALLOWED_HOST`) on an OS-assigned
  ephemeral port (`port=0` by default). No daemon, no state directory,
  no persistence between runs.

## Procedure

1. Resolve the input pair for the requested mode via `lib/sources.py`
   (`resolve_version_pair` / `resolve_deslop_pair` / a direct path pair
   for `files`).
2. Read the resolved files' text — the pair, or for a TeX thread every
   file the two masters reach. Decode UTF-8 with replacement for invalid
   bytes, including when discovering the TeX include tree.
3. Diff each file pair's text with `anvil.lib.prose_diff.diff_prose` —
   word-level, per-side line tagging.
4. Assemble the overlay(s) via `lib/overlay.py`
   (`load_review_overlay` / `load_rhetoric_lint_overlay`) per the
   requested mode and `--lint` selection.
5. Render the self-contained page with
   `anvil.lib.prose_diff.render_html` (one file) or
   `render_files_html` (a TeX tree).
6. Serve it via `lib/server.py` (`build_server` +
   `serve_until_interrupt`), printing the URL — or, with `--no-serve`
   (or automatically with `ANTIGRAVITY_AGENT` set or non-TTY stdout), write/print
   the HTML and exit `0`. Explicit `--serve` starts the server. When
   invoking the server inside an agent environment (`--serve`), run the
   command with `IsDaemon: true` so it does not block the sync ceiling.

## State machine

None. `anvil:diff` has no thread, no version dir, no critic sibling, no
rubric of its own — a single read-only invocation per run, like
`anvil:help`.

## Non-goals (v1)

- A general-purpose git diff viewer — scoped to anvil version dirs and
  deslop output; use `git diff` for arbitrary repo history.
- Editing, applying hunks, or writing anything back to a version dir.
  This needs its own design discussion about which file an "apply"
  would even target, given version-dir immutability.
- Serving beyond localhost, or persisting state between runs.
- Replacing the review sidecar as the source of truth — this skill
  *reads* `_review.json`; it never becomes a second place review state
  lives.
- A unified-diff toggle / watch-mode auto-refresh — both flagged as
  open questions in the issue, deferred to a follow-up rather than
  bundled into this scope.

## Tests

The lib loads under the unique package name `diff_lib` via
`tests/_diff_skill_lib.py` (the #362/#367 cross-skill collision
pattern). Files (per the #58 distinct-filename convention):

- `tests/lib/test_prose_diff.py` (top-level, since `anvil.lib.prose_diff`
  is a promoted framework primitive, not skill-local) — identical text,
  pure-rewrap minimal diff, insertions/deletions, non-ASCII/emoji
  tokens, HTML self-containment, overlay rendering, stdlib-only import
  discipline.
- The TeX include-tree comparison (issue #1663): `test_prose_diff.py`
  covers the multi-file page (per-file headings and statuses, local line
  numbers, the verdict over several files, unread sources withholding the
  identical verdict); `test_diff_cli.py`
  (`TestCliVersionsModeTexIncludes`) the page end to end, including a
  nested include, legacy-encoded sources, and a file outside the tree;
  `test_diff_readonly.py` the zero-mutation contract over the whole tree.
- `anvil/skills/diff/tests/test_diff_sources.py` — body-file resolution,
  version enumeration, version-pair resolution (including the pinned
  `.latest` symlink case), resolution of a selected version symlink,
  deslop-pair resolution, TeX tree resolution and pairing, and the
  `--out` guard's protected-input listing and identity checks (symlink,
  hard-link, not-yet-existing destination).
- `anvil/skills/diff/tests/test_diff_overlay.py` — review-sidecar
  translation (scores + findings, evidence_span line-anchoring only for
  a span that names the displayed body, missing/malformed-sidecar
  graceful degradation), rhetoric-lint translation.
- `anvil/skills/diff/tests/test_diff_server.py` — loopback bind + real
  ephemeral-port fetch (200 + body match), `serve_until_interrupt`'s
  print-then-close contract.
- `anvil/skills/diff/tests/test_diff_cli.py` — all three modes end to
  end, stdlib-only module-level imports, error paths, and review selection
  with default and explicit revisions or a symlink that advances during a run.
- `anvil/skills/diff/tests/test_diff_readonly.py` — SHA-256 zero-mutation
  contract across all three modes and explicit `--out` handling: an
  export aimed at any protected input fails with the input tree
  byte-identical, an export to a separate report still writes HTML.
