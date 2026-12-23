<!-- BEGIN LOOM ORCHESTRATION (AGENTS) -->
This repository uses [Loom](https://github.com/rjwalters/loom) for AI-powered development orchestration (dual-runtime: Claude Code reads `CLAUDE.md`; OpenAI Codex CLI and other AGENTS.md-aware runtimes read this file). See the Loom repository for the full guide (roles, labels, worktrees, configuration). When installed, Loom also writes a locally-substituted copy of the runtime-neutral guide to `.loom/AGENTS.md`.
<!-- END LOOM ORCHESTRATION (AGENTS) -->

<!-- BEGIN ANVIL -->
This repository uses [Anvil](https://github.com/2AMLogic/anvil) for AI-powered artifact creation. See `.anvil/CLAUDE.md` for the full guide (skills, rubric, state machine). To upgrade Anvil, re-run `install-anvil.sh .` from the anvil checkout without `--skills=` to pick up newly-shipped skills; pass `--skills=...` only to install a strict subset.
In Antigravity CLI (`agy`), invoke an installed skill via `/anvil-<skill> [<phase>] [<slug>]` (e.g. `/anvil-paper draft <slug>`); in Codex CLI, invoke `$anvil-<skill>` from the skill picker -- in both harnesses the registration shim lives at `.agents/skills/anvil-<skill>/SKILL.md` and points back to the canonical body under `.anvil/skills/<skill>/`.
<!-- END ANVIL -->
