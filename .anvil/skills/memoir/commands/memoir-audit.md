---
name: memoir-audit
description: Auditor for the memoir skill. Completes the missing audits for the latest chapter version. Always requires a general factual/narrative-consistency sibling. When a corpus directory resolves, also requires the exhaustive kind:tool_evidence corpus-audit critic per anvil/lib/snippets/provenance.md §Section 4 as a <thread>.{N}.corpus-audit/ sibling — running the anchor-drift pre-pass (§Section 4a, #868) before inventorying every claim, classifying every provenance.md row VERIFIED/PARAPHRASE_OK/MISMATCH/NOT_FOUND/FABRICATED, running the scope-widening check (§Section 5a, #1032) against every row, and raising the six fabrication-class critical flags. Runs parallel with memoir-review. DRAFTED/REVISED → AUDITED transition.
---

# memoir-audit — Auditor

**Role**: auditor. Completes the required critic siblings for a chapter version:
a **general** factual/narrative-consistency audit (always) and an
**exhaustive** corpus-provenance audit (conditional on the corpus tier
having a resolved directory). Runs parallel with `memoir-review` per the
`report`/`primer`/`spec` two-critic shape — this command adds a THIRD
parallel sibling when the corpus tier is active, per SKILL.md's "N
parallel critics, one reviser" primitive (CLAUDE.md).
**Reads**: latest `<thread>.{N}/<thread>.tex` (+ `provenance.md` when the
corpus tier is active), `<thread>.{N}/_progress.json`, project `BRIEF.md`
(+ the resolved `corpus:` roots), `<thread>/refs/` + shared `research/`,
`rubric.md`.
**Writes**: only the missing required siblings listed below.

Both audit siblings are **read-only once written**. Revisions consume
them; they never modify them.

## Outputs

```
<thread>.{N}.audit/                         (general — ALWAYS required)
  verdict.md       Audit verdict + critical audit-flag paragraphs (factual + narrative consistency)
  findings.md      Per-claim table: Claim | Kind (factual/narrative) | Verified? | Evidence
  comments.md      Line-level audit comments keyed to the chapter body
  _summary.md      Machine-readable audit blocks
  _meta.json       { critic: "audit", ..., scorecard_kind: "human-verdict",
                     rubric_id: "anvil-memoir-v1", rubric_total: 44, advance_threshold: 39 }
  _progress.json   Phase state for the general auditor

<thread>.{N}.corpus-audit/                  (exhaustive — required when ≥1 corpus directory resolves)
  verdict.md       Corpus-audit verdict + fabrication-class critical-flag paragraphs
  findings.md      Per-provenance.md-row table: Claim | Source file | Line range | Classification | tool_calls evidence
                    (+ distinct anchor-drift rows per §Section 4a, #868 — never phrased as
                    MISMATCH/NOT_FOUND)
  comments.md      Line-level corpus-audit comments
  _summary.md      provenance_summary block (#597 §Section 7): total_claims / verified /
                    paraphrase_ok / mismatch / not_found / fabricated / anchor_drift_count (#868)
  _meta.json       { critic: "corpus-audit", ..., scorecard_kind: "human-verdict",
                     rubric_id: "anvil-memoir-v1", rubric_total: 44, advance_threshold: 39 }
  _progress.json   Phase state for the corpus-audit critic
```

**Atomicity** (issues #350, #376): each sibling is written atomically via
`anvil/lib/sidecar.py` — files staged under its own `.tmp/` dir,
atomically renamed on clean completion. Each published sibling is a
checkpoint for retries of the same version.

## Procedure

1. **Select the missing audits before cleanup or staging.** Find the highest
   `N` with `<thread>.{N}/<thread>.tex`. Use that version's directory
   (`version_dir`) and the project BRIEF's directory (`project_dir`) as
   `pathlib.Path` inputs.

   ```python
   from anvil.lib.project_brief import resolve_corpus_dirs

   corpus_dirs = resolve_corpus_dirs(project_dir)
   required = [version_dir.with_name(f"{version_dir.name}.audit")]
   if any(not root.missing for root in corpus_dirs):
       required.append(version_dir.with_name(f"{version_dir.name}.corpus-audit"))
   pending = [final_dir for final_dir in required if not final_dir.is_dir()]
   ```

   An existing final directory satisfies its audit. If `pending` is empty,
   go directly to step 5. The opt-in Git sync still applies.

2. **For each pending sibling**, read the body, matching BRIEF `documents:`
   entry, drafter's `_progress.json`, `<thread>/refs/`, and shared `research/`.
   Run only the corresponding audit below. Finish its verdict and publish
   that sibling before starting the next one. All three drivers use the
   same selection and the six-file manifest in Outputs.

   - With a **Python driver**, call `cleanup_one_staging(final_dir)`, then open
     `staged_sidecar(final_dir, required_files=...)` with the manifest.
     Write the audit into the staging directory, stamp `_meta.json` and
     `_progress.json` per Scorecard kind (#346), and write `_progress.json`
     last. Clean context exit
     verifies the manifest and publishes the directory.
   - For the **CLI**, use `uv run --project .anvil python -m anvil.lib.sidecar`
     with `cleanup FINAL_DIR`, then `stage FINAL_DIR`. Write the same files
     into the printed path in the same order, then publish with
     `commit FINAL_DIR --required verdict.md,findings.md,comments.md,_summary.md,_meta.json,_progress.json`.
   - For the **manual fallback**, clear stale staging only at the selected
     sibling's `.<final-name>.tmp/` path, then create that staging directory.
     Write the same files there, adding `"atomicity_fallback": "manual-mv"`
     to `_meta.json`. Write `_progress.json` last, verify the six files,
     and `mv` staging to the final name only if the destination is still absent.

   If a harness rejects filenames like `verdict.md`, `findings.md`, or
   `comments.md` on a `Write`, see `anvil/lib/snippets/critics.md`
   §"Orchestrator output-file guard collisions" for the Bash-heredoc fallback.

3. **General factual / narrative-consistency audit (when `.audit/` is pending).** Walk
   every load-bearing claim, scene, and chronological anchor in the
   chapter. For each, record a `findings.md` row (`Claim | Kind: factual
   | Verified? | Evidence`). This pass covers narrative accuracy BEYOND
   sourcing (chapter-internal consistency — does the chapter contradict
   its own earlier-stated timeline or detail; does a scene's physical
   staging make sense) — it is NOT a substitute for the corpus-provenance
   sweep at step 4, which is a distinct, exhaustive, evidence-cited pass.
   A chapter-internal contradiction (e.g. a character's age stated two
   incompatible ways within the same chapter) is a `major`/`blocker`
   `findings.md` row here, escalated to a critical flag only if it rises
   to a factual showstopper the reviser must fix before advance.

   - If the BRIEF has no `corpus:` key, `corpus: null`, or `corpus: []`,
     record a `major` finding recommending the operator declare a corpus.
   - For each declared directory marked `missing: true`, record a `major`
     finding for the broken declaration. The resolver never raises on a
     missing directory. Its absence alone produces no critical flag.
   - Record each general critical flag in `verdict.md`, or “Critical flags:
     none.” Set `audit_clean: true` iff zero unresolved general critical flags.

4. **Exhaustive corpus-provenance audit (when `.corpus-audit/` is pending).**
   Run the `kind: tool_evidence` critic against the resolved roots per
   `anvil/lib/snippets/provenance.md` §Section 4.

     1. **Inventory** every attributed quote and factual claim in the
        chapter, and every row in `<thread>.{N}/provenance.md`. A claim
        in the chapter with **no `provenance.md` row is a finding in
        itself** (unmapped claim).
     2. **Anchor-resolution pre-pass (§Section 4a, issue #868)**: for
        every row carrying an `Anchor` value, run `python -m
        anvil.lib.provenance_anchor check <thread>.{N}/provenance.md
        <corpus_root> [...]` (one invocation covers the whole table;
        prefix `uv run --project .anvil` in an installed consumer repo)
        BEFORE classification — it searches the WHOLE cited file for the
        anchor text, not just the hinted `Line range`, and reports
        `NO_ANCHOR` / `FILE_NOT_FOUND` / `NOT_FOUND` / `RESOLVED` /
        `DRIFTED` per row. A `DRIFTED` row emits a distinct
        `findings.md` row worded as **anchor drift** ("quoted text still
        present in `<file>` but now at line `<X>` — Line range hint is
        stale") — never phrased as `MISMATCH`/`NOT_FOUND`, and NOT a
        `critical_flags` entry (drift alone is not fabrication). A
        `NO_ANCHOR` row (legacy, pre-#868) is not a finding — proceed to
        classify it against the cited `Line range` exactly as before.
     3. For **each** map row, open the resolved passage — the anchor's
        ACTUAL location from step 2 when it drifted, otherwise the cited
        `Line range` — in the resolved corpus and **classify** it with
        the five-way vocabulary (§Section 5): `VERIFIED`, `PARAPHRASE_OK`,
        `MISMATCH`, `NOT_FOUND`, `FABRICATED`. A `DRIFTED` row's content
        classification is independent of its drift finding — a relocated
        passage that still supports the claim is `VERIFIED`/
        `PARAPHRASE_OK` same as any other row.
     4. Every `MISMATCH` / `NOT_FOUND` / `FABRICATED` row emits a
        `findings.md` row with a non-empty **`tool_calls`** array
        recording the file-read operation that produced the evidence
        (the passage read, the lines inspected) — this is a `kind:
        tool_evidence` critic; `anvil/lib/review_schema.py` already
        enforces `tool_calls` on every `tool_evidence` finding.
     5. Fabrication-class entries additionally emit the corresponding
        **critical flag** (§Section 6, listed below), which routes
        through the existing verdict machinery
        (`anvil/lib/critics.py::_compute_verdict_impl` already
        short-circuits any `critical_flags` → `Verdict.BLOCK`).

     `kind: tool_evidence` with `findings == []` is valid — a chapter
     whose every claim VERIFIED/PARAPHRASE_OK is a clean corpus audit
     (zero drift findings included).
     Write `_progress.json.metadata.provenance_summary` (§Section 7): the
     six counts (`total_claims`, `verified`, `paraphrase_ok`,
     `mismatch`, `not_found`, `fabricated`) summing to `total_claims`,
     plus an `anchor_drift_count` counting `DRIFTED` rows separately (a
     bookkeeping count, not one of the six that sum to `total_claims` —
     drift is orthogonal to content classification).

   **Identify fabrication-class critical flags** in the staged corpus-audit
   `verdict.md`, each with a one-paragraph justification quoting
   the offending chapter text and the corpus evidence (or its absence).
   These are the **six #597/#1032 flags, reused verbatim — no
   memoir-specific flag types for v1**:

   - **`fabricated_quote`** — verbatim-quoted text absent from the
     corpus.
   - **`fabricated_fact`** — a named date/name/event not traceable to
     any corpus passage.
   - **`misattribution_of_substance`** — an event or memory attributed
     to a speaker whose corpus does not contain it (the **substance-level**
     flag; the voice-identity twin — `misattribution` — is
     `memoir-review`'s job).
   - **`anachronism`** — an era-incompatible detail contradicted by the
     corpus chronology.
   - **`unattributed_paraphrase`** — authorial invention presented as a
     subject's memory without any corpus grounding.
   - **`scope_overreach`** (#1032) — a claim's universal quantifier
     ("anyone"/"every"/"all"), superlative ("first"/"only"/"most"), or
     negated existential ("no other X anywhere/exists") asserts wider
     scope than its cited `provenance.md` row supports, per the §Section
     5a scope-widening check — raised even when the row otherwise
     `VERIFIED`s or `PARAPHRASE_OK`s the underlying fact.

   If none, record "Critical flags: none." Set `audit_clean: true` iff
   zero unresolved fabrication-class critical flags.

5. **Report** the verdicts for the required siblings, reading any previously
   published verdict in place. E.g., `Audited 00-introduction.1 → general audit clean (1
   minor chapter-internal note); corpus tier active, corpus-audit clean
   (22 claims: 18 VERIFIED, 3 PARAPHRASE_OK, 1 NOT_FOUND — 0
   fabrication-class flags). Next: memoir-revise 00-introduction (after
   memoir-review)`. Finish with the Git sync step below, including on a retry
   that found all required verdicts already published.

## What memoir-audit does NOT do

- **Never edits the body.** Read-only against `<thread>.{N}/`.
- **Never scores the /44 rubric** — that is `memoir-review`.
- **Never writes a `corpus-audit` sibling when the corpus tier is
  inactive** — no `{ran: false}` placeholder dir; the tier's absence is
  surfaced as a `major` finding in the general audit sibling only.
- **Never crashes on a missing/unresolvable `corpus:`** —
  `resolve_corpus_dirs` never raises; the broken declaration is a
  `major` finding. The sweep runs only against resolved directories.
- **Never invents a memoir-specific critical-flag vocabulary** — reuses
  the six #597/#1032 fabrication-class flags verbatim.
- **Never populates or edits `provenance.md`** — that is the
  drafter's/reviser's job; the auditor reads and classifies it.

## Scorecard kind

Both critics emit the `human-verdict` scorecard kind per
`anvil/lib/snippets/scorecard_kind.md`. Each sibling's `_meta.json` MUST
include `"scorecard_kind": "human-verdict"` plus the three
rubric-stamping fields (`"rubric_id": "anvil-memoir-v1"`, `"rubric_total":
44`, `"advance_threshold": 39`).

## Git sync (opt-in, off by default)

Follow `anvil/lib/snippets/git_sync.md`. Skip this step unless the
consumer's `.anvil/config.json` enables `git.commit_per_phase`. Once all
required siblings are published, commit the tracked and non-ignored new
files from their manifests together. This recovers files published before
an interruption, even when `pending` was empty on entry. Limit staging
and committing to those files so other phases can keep their staged work.

Run this Bash script in the consumer checkout. Pass `version_dir`, the
configured `git.push` value (`true` or `false`, default `false`), then
each directory in step 1's `required` list as a separate argument.
On failure, warn with the Git error and continue reporting the audit verdicts.

```bash
set -e
version_dir=$1
push=$2
shift 2
files=()
for sibling in "$@"; do
    for file in "$sibling"/{verdict.md,findings.md,comments.md,_summary.md,_meta.json,_progress.json}; do
        eligible=$(git --literal-pathspecs ls-files --cached --others --exclude-standard -- "$file")
        if [[ -n $eligible ]]; then
            files+=("$file")
        fi
    done
done
[[ ${#files[@]} -gt 0 ]] || exit 0
git --literal-pathspecs add -- "${files[@]}"
changed=$(git --literal-pathspecs diff --cached --name-only -- "${files[@]}")
[[ -n $changed ]] || exit 0
git --literal-pathspecs commit --only -m "anvil(memoir/audit): ${version_dir##*/} [AUDITED]" -- "${files[@]}"
if [[ $push == true ]]; then
    git push
fi
```
