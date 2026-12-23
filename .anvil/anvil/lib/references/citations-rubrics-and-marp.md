# anvil/lib — Marp Pin, Citations (`cite.py`), Rubrics (`rubric.py`) & Snippets Reference

Detailed configuration contracts, API usage, and scope notes for [anvil/lib/README.md](../README.md).

## Marp renderer pin (`marp/config.yml`, #32)

Both presentation skills (`anvil:deck`, `anvil:slides`) pair `--config-file anvil/lib/marp/config.yml` (installed: `.anvil/anvil/lib/marp/config.yml`) with per-document frontmatter (`math: mathjax`, `html: true` via `templates/deck.md.j2`). Precedence: frontmatter > config-file > CLI flag.

- **Pinned options**: `math: mathjax` (v3 default, rich LaTeX subset), `html: true` (raw HTML passthrough), `allowLocalFiles: true` (embed local `figures/*.png`), `themeSet` (`anvil-deck` & `anvil-slides-theme`, respecting consumer `--theme-set` overrides).
- **Mermaid diagrams (`mmdc → PNG`, #65)**: `html: true` does NOT render fenced ```` ```mermaid ```` blocks in Marp PDF output (they render as raw monospace). Pre-render diagrams to `figures/<name>.png` via `mmdc`; `deck-figures.md` / `slides-figures.md` fail cleanly with `[blocker]` + `<name>.png-FAILED.md` + `npm install -g @mermaid-js/mermaid-cli` guidance when `mmdc` is absent.
- **Matplotlib split (#23)**: matplotlib palette/DPI conventions live in `anvil/skills/deck/assets/figure-conventions.md`; author cheat-sheets live at `anvil/skills/{deck,slides}/assets/marp-renderer.md`; `test_marp_smoke.py` verifies smoke fixtures cleanly without requiring Node in CI.

## Snippets consumption & original 8 snippets

Commands reference canonical fragments under `anvil/lib/snippets/<name>.md` (copied to `<consumer>/.anvil/anvil/lib/` in stage 5 of `scripts/install-anvil.sh`); when inline summaries diverge from a snippet, the snippet wins.

- **Original 8 snippets**: `progress.md` (`_progress.json` shallow-merge & crash recovery), `timestamp.md` (ISO-8601 UTC), `version_layout.md` (version & sibling dir layout), `thread_state.md` (on-disk state derivation), `state_machine.md` (extension hooks), `rubric.md` (weighted dims + `rubric_id` stamping + convergence), `critics.md` (glob discovery + mean aggregation), `scorecard_kind.md` (`human-verdict` | `machine-summary`).

## Citations (`cite.py`, #41)

```python
from pathlib import Path
from anvil.lib.cite import cite, parse_identifier, resolve, bib_key

key = cite("10.1038/nature12373", Path("acme-seed.3"))  # -> "@kucsko2013nanometre"
```

- **Kinds (v0)**: `DOI` (Crossref API) and `ARXIV` (arXiv API) supported; `PMID` and unrecognized `http(s)://` URLs parse (`IdentifierKind.URL`) and raise `UnsupportedIdentifierError` on `resolve()` (garbage raises `ValueError` at `parse_identifier`).
- **Cache**: atomic `.tmp` + `os.rename` in `~/.cache/anvil/cite/<kind>/<urlquoted-value>.json` (`0700`, no TTL, bypass with `CITE_CACHE_BYPASS=1`).
- **BibTeX & CSL boundary**: deterministic BibTeX 0.99 (`@article` for Crossref, `@misc` with `eprint` for arXiv; `inproceedings`/`book` reserved). CSL stays per-skill (`apa-7.csl`, USPTO custom style).
- **Rubric dims**: `citation_recall` and `citation_precision` are opt-in per-consumer dimensions (`snippets/rubric.md`).
- **Tests**: `tests/lib/test_cite.py` using cassettes in `tests/lib/cassettes/cite/` (`@pytest.mark.network` skipped by default).

## Rubric YAMLs (`rubric.py`, #33)

```python
from pathlib import Path
from anvil.lib.rubric import load_rubric, discover_venue_rubric

rubric = load_rubric(Path("anvil/skills/paper/rubrics/neurips.yaml"))
overlay = discover_venue_rubric(Path("portfolio/q3-method"), Path("anvil/skills/paper"))
```

- **Two kinds, one model**: `advisory: false` enforces sum-to-total and requires `threshold` (gate rubrics); `advisory: true` waives sum-to-total and makes `threshold` optional (venue overlays: `neurips` /16, `nature` /15, `arxiv` /10 under `anvil/skills/paper/rubrics/`).
- **3-tier venue discovery** (reads `<thread>/.anvil.json` `venue`, first hit wins): (1) `<thread>/.anvil/rubrics/<venue>.yaml`, (2) `<consumer>/.anvil/skills/paper/rubrics/<venue>.yaml`, (3) `<skill_root>/rubrics/<venue>.yaml`. Missing YAML returns `None` (caller warns and continues).
- **Tests**: `tests/lib/test_rubric.py`.

## Deferred (NOT in v0)

Tracked follow-ups: `citation_lint`, `voice_lint`, two-stage terminal-state runtime hook (`AUDITED → CUSTOMER-READY` / `FINALIZED`), and per-skill `kind: tool_evidence` migration for the remaining audit commands (`ROADMAP.md` § Later).
