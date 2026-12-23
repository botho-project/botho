# anvil/lib — Review Schema, Aggregation, Vision & Legacy Adapter Reference

Detailed field tables, aggregation rules, `VisionCritic` usage, and legacy migration contracts for [anvil/lib/README.md](../README.md).

## Canonical `_review.json` field reference (`review_schema.py`)

### `Review` (per-critic payload)
- `schema_version` (`"1"`, required)
- `kind` (`"judgment" | "tool_evidence" | "vision"`, default `"judgment"`)
- `version_dir` (str, required — e.g. `"acme-seed.3"`)
- `critic_id` (str, required — e.g. `"memo-review"`, `"deck-market"`)
- `model` (str, optional — recommended for reproducibility)
- `rubric` (str, optional — aggregator uses for mismatch warnings)
- `scores` (`Score[]`, required non-empty — include `score: null` for unowned dims)
- `findings` (`Finding[]`, optional)
- `critical_flags` (`CriticalFlag[]`, optional — non-empty forces `Verdict.BLOCK`)
- `total` (int, optional), `threshold` (int, optional; required on `AggregatedReview`), `verdict` (`Verdict`, ignored on input — recomputed by aggregator)
- `rendered_artifact` (str, required when `kind == "vision"`)
- `probes` (`Probe[] | null`, optional — `#863`; `null` = unknown freshness, `[]` = durable-only)

### `Score`, `Finding`, `Probe`, `ProbeLog`, `CriticalFlag`
- **`Score`**: `dimension` (str), `score` (`int | null`), `max` (`int >= 1`), `critical` (`bool`, OR-aggregated), `evidence_span` (`"<path>:L<start>-L<end>"` or `"<path>:slide=<N>"` or `"<path>:fig=<N>"`), `fix` (str), `justification` (str).
- **`Finding`**: `severity` (`"blocker" | "major" | "minor" | "nit"`), `dimension` (str, opt), `evidence_span` (str, opt), `rationale` (str), `suggested_fix` (str), `tool_calls` (`ToolCall[]`, required when `kind == "tool_evidence"`).
- **`Probe` (#863)**: `target` (URL/DOI/SKU/`host:port`), `method` (`http_status`, `sha256`, `version_string`, `content_match`, `quote_validity`), `observed` (str), `checked_at` (ISO-8601 UTC), plus optional `claim`, `evidence_span`, `recheck_command`, `max_age_days` (`>= 0`, default 14).
- **`ProbeLog` (`probes.json`, #863)**: `schema_version` (`"1"`), `version_dir`, `critic_id`, `probes` (`[]` explicitly means durable-only; missing file = unknown freshness). `probe_freshness.py` unions `_review.json` + `probes.json`.
- **`CriticalFlag`**: `type` (skill-defined tag), `justification` (1 paragraph), `evidence_span` (opt).

### `kind` & `verdict` enums
- **`kind`**: `judgment` (`.review/` subjective scoring), `tool_evidence` (`.audit/` tool-backed findings with non-empty `tool_calls`), `vision` (`anvil/lib/vision.py`). Eight shipped audit commands emit prose + `scorecard_kind`; `paper-audit`, `report-audit`, `proposal-audit` emit companion JSON writes (migration tracked in `ROADMAP.md`).
- **`verdict`**: `ADVANCE` (`total >= threshold` & no critical flag), `REVISE` (`total < threshold` & no critical flag), `BLOCK` (any critical flag), `STALLED` (`convergence.decide_termination`: successive totals within `± window` across `lookback` iterations below threshold; also surfaces `MAX_ITERATIONS`).

## Discovery & aggregation (`critics.py` & `convergence.py`)

```python
from pathlib import Path
from anvil.lib.critics import discover_critics, load_review, aggregate, compute_verdict

sibling_dirs = discover_critics(Path("acme-seed.3"))
reviews = [load_review(d) for d in sibling_dirs]
agg = aggregate(reviews)
verdict = compute_verdict(agg)
```

- **Aggregation**: `score` = mean of non-null scores rounded with Python banker's rounding (`round`; float mean preserved on `AggregatedReview.score_means`); `critical` = logical OR; `fix` = deduplicated union joined by `"; "`; `evidence_span` / `justification` = first non-null; `max` must agree across critics (`ValueError` otherwise). `findings` deduplicate by `(severity, dimension, rationale, suggested_fix)`; `critical_flags` by `(type, justification)`.
- **Worked banker's-rounding example**: `4.5 → 4`, `3.5 → 4`; any `critical=true` forces `BLOCK` regardless of total.

## Rendered-artifact review (`vision.py` & `render.py`)

- **Library shape**: render via `render_marp_to_pdf` / `render_pdf_to_pngs` (plus `render_pandoc_to_pdf`, `render_matplotlib_figures`; all raise `RenderError`), critique with `VisionCritic(critic_id=..., callback=...)` (default Anthropic SDK; inject `callback=` for CI/offline tests in `tests/lib/test_vision.py`, `ANVIL_ENABLE_VLM_TESTS=1` for live VLM smoke tests) writing `<thread>.{N}.vision/_review.json`.
- **Default 6-dimension rubric (0..5 each, /30)**: `vertical_overflow`, `label_cropping`, `axis_legibility`, `palette_adherence`, `mathtext_artifacts`, `slide_density`.
- **Critical flags**: `rendered_overflow_unrecoverable`, `mathtext_artifact_breaks_meaning` (`$X` italic bug).

## Legacy adapter, migration & schema export

- **Precedence**: `_review.json` always wins when present alongside prose triples (`verdict.md`/`scoring.md`/`comments.md` `human-verdict`, or `_summary.md`/`findings.md`/`_meta.json` `machine-summary`). If `_meta.json` declares `scorecard_kind` and prose totals match JSON, no `DeprecationWarning` is emitted (`#1327`; see `snippets/scorecard_kind.md`); legacy-triple-only siblings emit `DeprecationWarning`.
- **Regenerate schemas**: `python3 -m anvil.lib.export_schema` deterministically regenerates `review_schema.json` and `rubric_schema.json`.
- **Tests**: `pytest tests/lib/` (`test_review_schema.py`, `test_critics.py`, etc.).
