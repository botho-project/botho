---
name: diff
description: Local, read-only, word-level side-by-side prose diff viewer — anvil version dirs, a deslop origin/cleaned pair, or two arbitrary files, with an optional .review/ sidecar + rhetoric_lint overlay. Serves on 127.0.0.1; never writes to any input path.
---

# `/anvil:diff`

Utility skill. Renders a word-level, side-by-side HTML diff between two
prose sources and serves it locally for interactive review. **Strictly
read-only over every input path**. File output goes to `--out` or to an
owner-only temporary HTML file.

## Usage

```
/anvil:diff versions <thread-dir> <slug> [--from N] [--to N] [--no-review-overlay]
/anvil:diff deslop <thread-dir> --origin <path>
/anvil:diff files <left> <right>
```

Shared flags (all three modes):

```
--left-label <text>       # override the left-pane heading
--right-label <text>      # override the right-pane heading
--lint {left,right,both,none}   # rhetoric-lint overlay side(s); default: right
--port <N>                 # bind this port instead of an OS-assigned one
--no-serve                  # print the HTML to stdout instead of serving it
--serve                     # start the server even in Antigravity or with redirected stdout
--out <path>                # also write the rendered HTML to this path (use `--out <path> --no-serve` for non-blocking file output)
```

`--out` must name a location that is not an input of the run: a path
that is one of the inputs, or inside a version dir of the compared
thread or one of its critic siblings (selected or not), is refused with
exit `1` and nothing is written (see "Failure modes").

## Runnable entry point

The flow ships as a directly runnable argparse CLI, `lib/cli.py`
(mirroring `project-share/lib/cli.py`). From a **consumer repo root**
(where anvil is installed under `.anvil/`):

```
python3 .anvil/anvil/skills/diff/lib/cli.py versions <thread-dir> <slug>
python3 .anvil/anvil/skills/diff/lib/cli.py deslop <thread-dir> --origin <path>
python3 .anvil/anvil/skills/diff/lib/cli.py files <left> <right>
```

From the **anvil source repo** the path is
`anvil/skills/diff/lib/cli.py` instead.

The CLI bootstraps `sys.path` (walking up to the ancestor carrying
`anvil/__init__.py`, so both layouts resolve) and loads the sibling
`lib/` package via `anvil.lib.skill_lib_loader` — no hand-rolled
importlib driver needed. It prints diagnostics to stderr and exits
nonzero on a resolution failure (missing version dir, missing origin
file, missing `emit/cleaned.txt`). If the anvil framework itself cannot
be imported (e.g. `pydantic` missing because `uv sync --project .anvil`
never ran), it prints a remediation and exits 1; under `uv`, invoke it
as `uv run --project .anvil python .anvil/anvil/skills/diff/lib/cli.py
<mode> ...`.

## Procedure

### 1. Resolve the input pair

- **`versions`** — `lib/sources.py::resolve_version_pair(thread_dir,
  slug, from_n=..., to_n=...)` resolves `{slug}.{N}` vs `{slug}.{N+1}`
  through the canonical resolver (`anvil.lib.latest_resolution.resolve_latest`), which tolerates every on-disk shape (pinned symlink, real directory, or walk-to-highest), so an operator's pin is honored.
  `--to` defaults to the highest resolvable version; `--from` defaults
  to the version immediately before it.
  `resolve_version_dir` follows each selected version symlink once.
  `resolve_body_file` then locates each resolved version dir's body file
  (`<slug>.md`, then `<slug>.tex`, then the per-skill fixed body names
  such as `deck.md` and `report.md`, then a size-based fallback for
  custom filenames). A single-version thread with no explicit `--from`
  raises a clean error naming the flag to pass, rather than crashing.
- **`deslop`** — `lib/sources.py::resolve_deslop_pair(thread_dir,
  origin)` requires `emit/cleaned.txt` to exist under `thread_dir`
  (written by `anvil/skills/deslop/lib/orchestrate.py::emit`) and
  `origin` to exist on disk (deslop never persists the origin path, so
  it must be supplied here). Returns the rationale path too, when
  `emit/rationale.md` exists.
- **`files`** — the two paths are used directly; each must exist.
- **A TeX thread** (`versions` mode, both bodies `.tex`) — the pair is
  not two files but two trees. `lib/sources.py::resolve_tex_tree` walks
  each master through `anvil.lib.tex_includes.resolve_tex_inputs` (the
  paper review's resolver: comment-aware, `.tex`-defaulting, cycle-safe)
  and `pair_tex_trees` lines the trees up: the two masters together,
  then every reached file by its path inside the version dir
  (`sections/results.tex` with `sections/results.tex`). If that path
  identifies different files within either version, or the same include
  reaches a different projected path, child-relative includes are paired
  by their include relationships on both sides
  (`sections/primary.tex > results.tex`). A file reached
  on one side only is kept, against nothing; a `.tex` file the master
  does not reach is not compared. If an include cannot be located or
  read, record its written target and the including file on that side,
  and keep the include's path and relationship so that a section both
  versions include stays paired, `unavailable` on the side that could
  not read it.

### 2. Read + diff

Read the resolved pair of files, or every reached file in a TeX
include tree, as UTF-8 text with invalid bytes replaced. Call
`anvil.lib.prose_diff.diff_prose(left_text, right_text)` — a
word-level diff over the whole document's token stream (not
line-paired), so a pure rewrap does not read as a full-paragraph
replacement. Each side is tagged with its OWN 1-based line numbers
(no row-alignment between sides).

For a TeX thread this runs once per paired file, so each block's line
numbers are the file's own. The page is then rendered with
`anvil.lib.prose_diff.render_files_html`: one two-pane block per file,
headed by its path and `unchanged`, `changed`, `added` or `removed`; a
file missing on one side says "not present on this side" in that pane. A
section both versions include that one of them cannot read is headed
`unavailable before` or `unavailable after` instead — an unreadable
source is not an edit — with "could not be read on this side" in that
pane and the other side's text shown unmarked; the verdict tallies it
apart from the compared files (`· 3 files compared, 1 changed, 1
unavailable`).
Review notes are read against the two masters: a note naming a master's
line sits on that line, and one naming an included file is a
document-level note that keeps the span as its location. The lint runs
over every compared file. The verdict line counts the files (`word-level diff (side-by-side)
· 4 files compared, 1 changed`).

### 3. Assemble the overlay(s)

- `versions` mode (unless `--no-review-overlay`): discover critics beside
  the same resolved directory used for each pane's body. The body and
  review stay on the selected revision even if a version symlink advances
  during the run. Default selection and an explicit `--to N` of the same
  revision show the same review (#1645). See the review-sidecar section
  of `../SKILL.md`. `lib/overlay.py::load_review_overlay(version_dir,
  body_file)` discovers every `.review`-shaped critic sibling
  (`anvil.lib.critics.discover_critics` / `load_review`) and translates
  scores (skipping unowned/`None` dims) and findings into overlay
  notes. A note is anchored to a line only when its `evidence_span`
  (`<path>:L<start>-L<end>`, path relative to the version dir) names
  `body_file` and its start line has a row in that pane. Other
  references, including slide and page locators, appear in a
  document-level note with the supplied span as its location (#1651).
  Non-throwing: a missing sibling or malformed `_review.json` degrades
  to fewer notes, never an exception.
- `--lint {left,right,both,none}`: for the selected side(s),
  `lib/overlay.py::load_rhetoric_lint_overlay(text)` runs
  `anvil.lib.rhetoric_lint.lint_rhetoric` and translates its findings
  (each already carries a real 1-based `line`, or `None`).
- `deslop` mode: `emit/rationale.md`'s bullet list (when present) is
  attached to the "cleaned" side as document-level notes (the
  underlying data has no per-hunk anchor to attach to).

### 4. Render + serve

`anvil.lib.prose_diff.render_html(...)` produces one self-contained
HTML string (no CDN assets, no `<script>`). Each overlay note is
rendered exactly once: inline when its pane has a row for the note's
line, otherwise with that side's document-level notes — so a reference
that starts past the body's end is listed there with its span rather
than dropped (#1651). Then:

- Default (interactive): `lib/server.py::build_server` binds `127.0.0.1` on an
  OS-assigned ephemeral port (or `--port`) and
  `serve_until_interrupt` prints the URL and serves until `Ctrl+C`,
  closing the socket cleanly on exit. In Antigravity (`ANTIGRAVITY_AGENT`
  set) or with non-TTY stdout, the CLI writes HTML to `--out` or a new
  private temp file, reports its path and exits `0`. To override this when
  launching a live server from an agent tool, use `--serve` with
  `IsDaemon: true`.
- `--out <path> --no-serve`: write the HTML to `<path>` and exit `0`
  immediately (recommended for non-blocking agent inspection).
- `--no-serve`: skip the server; print the HTML to stdout (unless
  `--out` was also given, in which case only the write-confirmation
  line prints).
- `--out <path>` writes the HTML to the specified file. As soon as
  step 1 has resolved the inputs — before the page is rendered or
  anything is written — `lib/sources.py::check_output_path` compares
  `<path>` with them and refuses it when it is one of
  them (`files`: both compared files; `deslop`: the origin,
  `emit/cleaned.txt` and `emit/rationale.md`) or lies at or under a
  version dir of the compared thread or any of its `<version>.<tag>/`
  siblings (`versions`) — selected or not, since every version dir is
  immutable once written (`lib/sources.py::thread_version_inputs`) —
  including linked subdirectories even when named by their
  storage paths. For TeX comparisons, the check also protects included
  files outside the version directories, including unreadable chapters.
  The check runs in every serve mode.

## Failure modes

- **`--out` names an input** (any mode) — a clean message on stderr
  naming the destination and the input it collides with, e.g.
  `diff cli: refusing to write --out acme.2/view.html: it is inside
  acme.2 (selected version directory), an input of this diff.`; exit 1.
  Nothing is written, rendered or served. Pass a destination outside
  the inputs — next to the version dirs in the thread dir is fine. In
  `versions` mode the same refusal covers a version dir the comparison
  did not select (`it is inside acme.3 (unselected version directory)`),
  with or without `--no-review-overlay`.

- **A file identity check or protected directory listing fails.**
  `--out` exits 1 and names the path whose inspection failed. Omit
  `--out` to view the diff without an explicit export destination.

- **Version dir / body file not found** (`versions` mode) — a clean
  `VersionPairError` message on stderr naming the missing path; exit 1.
  No output written.
- **`emit/cleaned.txt` or `--origin` missing** (`deslop` mode) — same
  shape: clean message, exit 1.
- **Arbitrary file missing** (`files` mode) — same shape: clean
  message, exit 1.
- **Missing/malformed `.review/` sidecar** — never a hard error; the
  overlay for that critic sibling is simply omitted (see step 3).
- **Zero rhetoric-lint findings** — the lint overlay section is simply
  absent from the rendered page; not an error.
- **Unresolved `\input` in a TeX thread** — the page compares the
  readable files (exit `0`) and lists each missing or unreadable include
  under "Sources not compared (before)" or "(after)". The verdict ends
  `— comparison incomplete`. A master that cannot be read at all is a clean
  `VersionPairError` (exit 1), like a missing body file. Invalid UTF-8
  bytes in a master or section are replaced with U+FFFD during both
  include resolution and comparison, so the remaining text is still diffed.

## Read-only guarantee

No input path (version dir, `.review/` sidecar, origin file, arbitrary
file) is ever written to, in any mode — verified by
`tests/test_diff_readonly.py`'s SHA-256 zero-mutation contract. That
includes the operator-chosen `--out`: a destination that is an input, by
any spelling (relative path, symlink, hard link), is refused rather than
overwritten (#1628), and so is one inside any version dir of the
compared thread, selected or not (#1694). The server itself
(`lib/server.py`) never re-opens
a filesystem path at request-handling time; it serves the same in-memory
HTML string built once at startup. Binds `127.0.0.1` only
(`lib/server.py::ALLOWED_HOST`) — no network exposure, no auth needed,
no daemon.
