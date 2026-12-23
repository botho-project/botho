"""Harness detection and command-hint formatting for Anvil CLIs (issue #1589).

Anvil supports multiple agent harnesses with different slash-command conventions:

- **Claude Code** (default when ``ANTIGRAVITY_AGENT`` is unset/falsy):
  ``/anvil:<skill>`` or ``/anvil:<skill>-<phase>``.
- **Antigravity CLI (``agy``)** (when ``ANTIGRAVITY_AGENT`` is truthy/non-empty,
  excluding ``"0"``): ``/anvil-<skill>`` or ``/anvil-<skill> <phase>``.

Keeping this mapping in one stdlib-only helper ensures every Python CLI emits
harness-appropriate next-step hints without duplicating environment checks or
breaking hyphenated skill names such as ``ip-uspto-provisional`` or
``project-migrate``.
"""

from __future__ import annotations

import os
from typing import Mapping

# All 24 shipped Anvil skill directory names, sorted longest-first so a prefix
# match never splits ``ip-uspto-provisional`` at ``ip-uspto``.
KNOWN_SKILLS: tuple[str, ...] = tuple(
    sorted(
        (
            "datasheet",
            "deck",
            "deslop",
            "diff",
            "essay",
            "help",
            "installation",
            "ip-search",
            "ip-uspto",
            "ip-uspto-provisional",
            "memo",
            "memoir",
            "paper",
            "primer",
            "project-book",
            "project-migrate",
            "project-photos",
            "project-scout",
            "project-share",
            "proposal",
            "report",
            "rubric-rebackport",
            "slides",
            "spec",
        ),
        key=lambda name: (-len(name), name),
    )
)


def is_antigravity_agent(env: Mapping[str, str] | None = None) -> bool:
    """Return ``True`` when running under Antigravity CLI (``ANTIGRAVITY_AGENT``)."""
    source = os.environ if env is None else env
    raw = source.get("ANTIGRAVITY_AGENT", "")
    val = raw.strip()
    return bool(val) and val != "0"


def _split_skill_and_phase(skill: str, phase: str | None) -> tuple[str, str | None]:
    """Resolve ``(skill_name, phase)`` without splitting hyphenated skills."""
    if phase is not None:
        return skill, phase
    if skill in KNOWN_SKILLS:
        return skill, None
    for known in KNOWN_SKILLS:
        prefix = f"{known}-"
        if skill.startswith(prefix):
            return known, skill[len(prefix) :]
    return skill, None


def format_skill_cmd(
    skill: str,
    phase: str | None = None,
    args: str | None = None,
    env: Mapping[str, str] | None = None,
) -> str:
    """Format an Anvil slash-command hint for the active agent harness.

    Args:
        skill: Skill name (e.g. ``"memo"``, ``"project-migrate"``) or combined
            ``"<skill>-<phase>"`` command stem (e.g. ``"memo-draft"``).
        phase: Optional phase name (e.g. ``"draft"``, ``"review"``).
        args: Optional trailing argument string (e.g. ``"<slug>"``).
        env: Optional environment mapping; defaults to ``os.environ``.

    Returns:
        ``/anvil-<skill>[ <phase>][ <args>]`` when ``ANTIGRAVITY_AGENT`` is set,
        otherwise ``/anvil:<skill>[-<phase>][ <args>]``.
    """
    base_skill, resolved_phase = _split_skill_and_phase(skill, phase)
    if is_antigravity_agent(env):
        cmd = f"/anvil-{base_skill}"
        if resolved_phase:
            cmd = f"{cmd} {resolved_phase}"
    else:
        cmd = f"/anvil:{base_skill}"
        if resolved_phase:
            cmd = f"{cmd}-{resolved_phase}"
    if args:
        cmd = f"{cmd} {args}"
    return cmd
