# anvil/lib/

Framework primitives consumed by Anvil skills:

1. **Markdown snippets** under `snippets/` — canonical conventions (`_progress.json`, timestamps, version layout, `scorecard_kind`, etc.) consumed directly by LLM commands (#10).
2. **Python types & verifiers** — `review_schema.py`, `review_schema.json`, `critics.py`, and deterministic pre-flight/audit modules for programmatic validation and aggregation (#26). Snippets and Python types MUST agree.

For detailed field tables, worked aggregation examples, `VisionCritic` callbacks, `cite.py` / `rubric.py` usage, and Marp pin details, see [references/review-and-vision-api.md](references/review-and-vision-api.md) and [references/citations-rubrics-and-marp.md](references/citations-rubrics-and-marp.md).

## Review vs audit

Two sibling critic classes share `_review.json`:

- **Review critics** (`<thread>.{N}.review/`, specialists like `deck-narrative`) score subjective dimensions from text alone (`kind: judgment`).
- **Audit critics** (`<thread>.{N}.audit/`) verify tool-checked claims (`kind: tool_evidence`, requiring `tool_calls[]` on every finding; `Review._validate_kind_required_fields`). Audit normally runs post-`READY`. See `snippets/audit.md` for full rules and `Probe`/`probes.json` freshness contracts.

## Layout

```
anvil/lib/
  README.md                    This file.
  references/                  Detailed API, schema, citation, rubric & Marp docs.
  snippets/                    Canonical markdown text fragments (#10):
    progress.md                _progress.json schema, merge rule, crash recovery.
    timestamp.md               ISO-8601 UTC format convention.
    version_layout.md          <thread>.{N}/ + sibling naming rules.
    thread_state.md            Derive state-machine position from on-disk evidence.
    state_machine.md           Base state machine + canonical extension points.
    rubric.md                  Weighted-dimension scoring, rubric_id stamping & convergence.
    critics.md                 Sibling discovery, aggregation & output-guard notes.
    scorecard_kind.md          human-verdict | machine-summary discriminator.
    audit.md                   .review/ vs .audit/, tool_calls & probes.json (#863).
    git_sync.md                Opt-in git commit_per_phase / git.push hook (#426).
    brand-theme-porting.md     LaTeX beamer .sty -> Marp CSS porting.
    cite.md                    Citation primitive convention.
    directed_revision.md       Operator-directed revision (--polish "<reason>").
    pending_marker.md          Pending-measurement placeholder convention.
    perspective.md             Pre-draft external-substrate sibling.
    provenance.md              Local-corpus ground-truth provenance.
    voice_grounding.md         Persona docs as drafting/review substrate.
    plain_language.md          Explain before you name (#1042).
  figures/                     palette.py, palette.json, anvil.mplstyle, mermaid-theme.json.
  marp/config.yml              Canonical Marp renderer pin (#32).
  memo/                        PDF render-chain substrate (styles.css, templates, README.md).
  review_schema.py             Pydantic models for unified `_review.json` (#26).
  review_schema.json           JSON Schema export (`python3 -m anvil.lib.export_schema`).
  rubric.py                    Pydantic Rubric YAML models & 3-tier venue discovery (#33).
  rubric_schema.json           JSON Schema export for rubric models (#33).
  critics.py                   Discovery, loading, aggregation, verdict & legacy adapter (#26).
  convergence.py               `check_stable` & `decide_termination` (`Verdict.STALLED`, #27).
  render.py                    Marp -> PDF, PDF -> PNGs, pandoc -> PDF, figure walker (#30).
  vision.py                    `VisionCritic` + `VisionRubric` (`kind=Kind.VISION`, #30).
  cite.py                      DOI / arXiv / URL parsing, Crossref/arXiv resolution, BibTeX (#41).
  export_schema.py             One-shot exporter for review_schema.json & rubric_schema.json.
  ai_byline.py                 Opt-in AI-authorship byline renderer (#941).
  audience_check.py            Advisory audience-fit & public_repo_url_source lint (#1322).
  reader_flow_lint.py          Advisory define-before-use & roadmap-order lint (#1401).
  float_proximity.py           Advisory float-proximity pre-flight (#1398).
  numeral_multiset.py          Numeral-multiset invariant for reorder revisions (#1400).
  cross_thread_refs.py         Cross-thread reference resolver (#287).
  evidence_check.py            Quoted-evidence verifier for critic scoring tables (#464).
  evidence_drift.py            Deterministic BRIEF/refs evidence-drift advisory (#857).
  figure_content.py            Figure-content VLM critic (#340).
  harness.py                   Harness detection + command-hint formatter (`format_skill_cmd`, #1589).
  hyperlink_resolver.py        Hyperlink resolver critic (#335, #460).
  inventorship_evidence.py     Deterministic git-history inventorship mining (#445).
  latest_resolution.py         Canonical `.latest` resolution for thread version dirs.
  marp_lint.py                 Static marp-vscode slide-content-overflow lint.
  numeric_consistency.py       Deterministic numeric-consistency gate (#462).
  operator_feedback.py         `<thread>.{N}.operator/` sibling reopen primitive (#1322).
  parity.py                    Shared hard claims parity lint (deck <-> memo).
  pending_marker.py            Deterministic `[PENDING <source>]` placeholder gate (#841/#842).
  probe_freshness.py           Perishable-claim freshness advisory (#863).
  project_brief/               Typed parser package for project-level BRIEF.md (#285, #1124).
  project_detect.py            Project shape detection (#297, #407).
  project_discovery.py         Project-as-thread-root discovery (#284, #295).
  prose_diff.py                Word-level prose diff engine + HTML renderer (#925), single- or multi-file (#1663).
  provenance_anchor.py         Deterministic provenance.md anchor-drift advisory (#868).
  render_gate/                 Deterministic render-gate for paginated artifacts (#1129).
  revise_consistency.py        Deterministic stale-token sweep for `*-revise`.
  rhetoric_lint.py             Deterministic rhetoric lint (anti-trope / AI-tell scan).
  rubric_overrides_suffix.py   Calibration-suffix attachment for `rubric_overrides`.
  scorecard_check.py           Deterministic scorecard arithmetic validation (#392).
  sidecar.py                   `staged_sidecar` context manager + atomic rename (#350).
  skill_lib_loader.py          Shared loader for a skill's hyphenated `lib/` package (#879).
  tex_includes.py              Recursive `\input`/`\include` resolver for LaTeX threads; reading-order flattener that maps character offsets to source files and lines (#1634).
  theme.py                     Per-company theme primitive (#322).
  vocab_reminder.py            Precision-vocabulary REMINDER tool (#579).
  atomic_write.py              Atomic tmp-sibling + `os.replace` writes (#1104).
  body_resolution.py           Shared body-file resolution for version-dir verifiers (#1110).
  frontmatter.py               Shared YAML-frontmatter extraction (#1075).
  lint_disable.py              Shared `anvil-lint-disable` directive parsing (#1614).
  testing.py                   Shared test-support helpers (tree hashing) (#1125).
  word_count.py                Canonical essay word count (#1349).
  examples/                    `review-example.json` & `vision-review-example.json`.
```

## Snippets, install copying & Marp renderer pin

- **Snippets**: Commands reference `anvil/lib/snippets/<name>.md` (copied by `scripts/install-anvil.sh` stage 5 to `<consumer>/.anvil/anvil/lib/`). When inline summaries diverge from a snippet, the snippet wins.
- **Marp pin (`marp/config.yml`)**: Both `deck` and `slides` pass `--config-file` and pin frontmatter (`math: mathjax`, `html: true`) + pre-rendered `mmdc → PNG` diagrams (`![alt](figures/<name>.png)`). See [references/citations-rubrics-and-marp.md](references/citations-rubrics-and-marp.md#marp-renderer-pin-marpconfigyml-32).

## Canonical `_review.json`, aggregation & vision

- **`review_schema.py` & `critics.py`**: Unified `_review.json` (`kind` in `judgment` | `tool_evidence` | `vision`; `verdict` in `ADVANCE` | `REVISE` | `BLOCK` | `STALLED`) with `discover_critics`, `load_review` (including legacy prose-triple adapter), `aggregate` (mean + banker's rounding, OR-aggregated `critical`), and `compute_verdict` (`convergence.decide_termination`). Regenerate JSON Schemas via `python3 -m anvil.lib.export_schema`.
- **Vision critique (`vision.py` & `render.py`)**: Renders slides/figures to PNGs and runs `VisionCritic` (6-dim /30 default rubric; `callback=` injection for offline/CI).
- See [references/review-and-vision-api.md](references/review-and-vision-api.md) for all model fields, worked aggregation math, and legacy adapter migration steps.

## Citations (`cite.py`), Rubric YAMLs (`rubric.py`) & Deferred scope

- **`cite.py` (#41)**: Parses/resolves DOIs (Crossref) and arXiv IDs, caches under `~/.cache/anvil/cite/`, and emits deterministic BibTeX 0.99 (`tests/lib/test_cite.py`; CSL stays per-skill).
- **`rubric.py` (#33)**: Loads gate rubrics (`advisory: false`) and 3-tier venue overlays (`advisory: true` — `neurips`, `nature`, `arxiv`) reading `<thread>/.anvil.json`.
- **Deferred (NOT in v0)**: `citation_lint`, `voice_lint`, two-stage terminal-state runtime hook, and migrating the remaining audit commands to `kind: tool_evidence` (`ROADMAP.md` § Later). See [references/citations-rubrics-and-marp.md](references/citations-rubrics-and-marp.md).

## See also

- `anvil/skills/*/SKILL.md` & `anvil/skills/README.md`
- `anvil/lib/examples/review-example.json`
- Repository root `README.md`
