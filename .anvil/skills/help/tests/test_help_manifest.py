"""Manifest parsing + degraded-mode fallback (issue #725), and the linked
manifest a ``install.sh --link`` consumer carries (issue #1563): it names a
channel instead of listing skills and a version, so both are read through the
link."""

from __future__ import annotations

import json
import shutil
from pathlib import Path

import pytest

from anvil.lib.testing import tree_hash as _tree_hash
from _help_fixtures import (
    build_repo,
    write_codex_shim,
    write_manifest,
    write_shim,
    write_skill_dir,
)
from _help_skill_lib import introspect

LINKED_SKILLS = ("essay", "memo")
CHANNEL_VERSION = "0.11.61"


def _channel(
    root: Path, *, version: str = CHANNEL_VERSION, skills: tuple[str, ...] = LINKED_SKILLS
) -> Path:
    """A minimal channel tree: ``VERSION`` plus the ``skills/`` a consumer links."""

    channel = root / "anvil" / "stable"
    channel.mkdir(parents=True)
    (channel / "VERSION").write_text(version + "\n", encoding="utf-8")
    for name in skills:
        write_skill_dir(
            channel / "skills",
            name,
            description=f"{name} through the link.",
            user_invocable=False,
            commands=[f"{name}-draft"],
            rubric_total=44,
        )
    return channel


def _linked_repo(repo_root: Path, link_root: Path, *, link_skills: bool = True) -> None:
    """A linked consumer: the ``L5`` manifest, and ``.anvil/skills`` as a link into the channel."""

    (repo_root / ".anvil").mkdir(parents=True, exist_ok=True)
    (repo_root / ".anvil" / "install-metadata.json").write_text(
        json.dumps(
            {
                "mode": "linked",
                "link_root": str(link_root),
                "channel": "stable",
                "layout_version": 3,
                "min_version": "0.11.60",
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    if link_skills:
        (repo_root / ".anvil" / "skills").symlink_to(link_root / "anvil" / "stable" / "skills")


def _linked_codex_parent(repo_root: Path, names: tuple[str, ...], *, as_link: bool = True) -> None:
    """Register Codex skills the linked way: ``anvil-<name>/`` under ``.agents/skills/anvil``."""

    codex = repo_root / "codex-skills"
    for name in names:
        (codex / f"anvil-{name}").mkdir(parents=True)
        (codex / f"anvil-{name}" / "SKILL.md").write_text(
            f"---\nname: anvil-{name}\n---\nshim\n", encoding="utf-8"
        )
    (repo_root / ".agents" / "skills").mkdir(parents=True)
    parent = repo_root / ".agents" / "skills" / "anvil"
    if as_link:
        parent.symlink_to(codex)
    else:
        for name in names:
            (parent / f"anvil-{name}").mkdir(parents=True)
            (parent / f"anvil-{name}" / "SKILL.md").write_text(
                f"---\nname: anvil-{name}\n---\nshim\n", encoding="utf-8"
            )


def test_manifest_wellformed(tmp_path):
    build_repo(tmp_path)
    result = introspect.read_manifest(tmp_path)
    assert result.ok is True
    assert result.anvil_version == "0.9.0"
    assert result.installed_skills == ("essay", "help", "memo", "project-scout")
    assert result.skill_versions["memo"] == "0.9.0"
    assert result.reason == ""


def test_manifest_missing_is_soft_fail(tmp_path):
    build_repo(tmp_path, with_manifest=False)
    result = introspect.read_manifest(tmp_path)
    assert result.ok is False
    assert result.installed_skills == ()
    assert "not found" in result.reason


def test_manifest_malformed_json_is_soft_fail(tmp_path):
    build_repo(tmp_path, manifest_raw="{ this is not valid json ")
    result = introspect.read_manifest(tmp_path)
    assert result.ok is False
    assert "JSON" in result.reason


def test_manifest_missing_installed_skills_key(tmp_path):
    build_repo(tmp_path, manifest_raw='{"anvil_version": "0.9.0"}')
    result = introspect.read_manifest(tmp_path)
    assert result.ok is False
    assert "installed_skills" in result.reason


def test_manifest_non_object(tmp_path):
    build_repo(tmp_path, manifest_raw="[1, 2, 3]")
    result = introspect.read_manifest(tmp_path)
    assert result.ok is False


def test_shim_enumeration_fallback(tmp_path):
    build_repo(tmp_path, with_manifest=False)
    names = introspect.enumerate_shim_skills(tmp_path)
    # anvil- prefix stripped, sorted.
    assert names == ("essay", "help", "memo", "project-scout")


def test_shim_enumeration_no_claude_dir(tmp_path):
    assert introspect.enumerate_shim_skills(tmp_path) == ()


def test_shim_enumeration_codex_only(tmp_path):
    """Issue #1004: a Codex-only install (no `.claude/` at all) still
    reports the correct skill list from `.agents/skills/anvil-*/`."""
    write_codex_shim(tmp_path, "memo")
    write_codex_shim(tmp_path, "essay")
    assert introspect.enumerate_shim_skills(tmp_path) == ("essay", "memo")


def test_shim_enumeration_unions_claude_and_codex(tmp_path):
    """Claude-only, Codex-only, and both-registered skills all surface —
    the two shim globs are unioned, not one preferred over the other."""
    write_shim(tmp_path, "memo")
    write_codex_shim(tmp_path, "memo")
    write_shim(tmp_path, "essay")
    write_codex_shim(tmp_path, "project-scout")
    assert introspect.enumerate_shim_skills(tmp_path) == (
        "essay",
        "memo",
        "project-scout",
    )


def test_build_model_degraded_uses_codex_shims_only(tmp_path):
    """`build_model` in degraded mode works from Codex registrations alone
    (issue #1004) — a Codex-only session sees the same install state a
    Claude-only session would."""
    for name in ("memo", "essay"):
        write_codex_shim(tmp_path, name)
    # Reuse build_repo's skill-dir builder indirectly via a minimal manifest-
    # free repo: enumerate_shim_skills only needs the shim dirs, and
    # build_model degrades to unknown_skills when the .anvil/skills/<name>
    # body is absent -- so assert on the enumerated names directly instead
    # of constructing full skill bodies here.
    assert introspect.enumerate_shim_skills(tmp_path) == ("essay", "memo")
    model = introspect.build_model(tmp_path)
    assert model.degraded is True
    assert set(model.unknown_skills) == {"essay", "memo"}


def test_build_model_degraded_uses_shims(tmp_path):
    build_repo(tmp_path, with_manifest=False)
    model = introspect.build_model(tmp_path)
    assert model.degraded is True
    assert model.anvil_version is None
    assert {s.name for s in model.skills} == {
        "essay",
        "help",
        "memo",
        "project-scout",
    }


def test_build_model_manifest_not_degraded(tmp_path):
    build_repo(tmp_path)
    model = introspect.build_model(tmp_path)
    assert model.degraded is False
    assert model.anvil_version == "0.9.0"


def test_skill_named_in_manifest_but_dir_absent(tmp_path):
    build_repo(tmp_path)
    # Manifest names a skill with no on-disk directory.
    write_manifest(
        tmp_path,
        installed_skills=["memo", "ghost"],
        skill_versions={"memo": "0.9.0"},
    )
    model = introspect.build_model(tmp_path)
    assert "ghost" in model.unknown_skills
    assert model.find("ghost") is None
    assert model.find("memo") is not None


# ---------------------------------------------------------------------------
# Linked installs (issue #1563): the manifest names a channel, the channel
# decides the version, and the skills are whatever .anvil/skills resolves to.
# ---------------------------------------------------------------------------


def test_linked_manifest_reads_the_version_and_skills_through_the_channel(tmp_path):
    link_root = tmp_path / "link-root"
    _channel(link_root)
    consumer = tmp_path / "consumer"
    _linked_repo(consumer, link_root)

    result = introspect.read_manifest(consumer)

    assert result.ok is True, result.reason
    assert result.mode == "linked"
    assert result.channel == "stable"
    assert result.anvil_version == CHANNEL_VERSION
    assert result.installed_skills == tuple(sorted(LINKED_SKILLS))
    assert result.skill_versions == {}
    assert result.reason == ""


def test_linked_manifest_with_a_dangling_channel_has_no_version(tmp_path):
    consumer = tmp_path / "consumer"
    _linked_repo(consumer, tmp_path / "nowhere")

    result = introspect.read_manifest(consumer)

    assert result.ok is True
    assert result.anvil_version is None
    assert result.installed_skills == ()


def test_linked_skills_never_fall_back_to_the_source_layout(tmp_path):
    """A dangling ``.anvil/skills`` link yields no skills, not the checkout's own."""

    consumer = tmp_path / "consumer"
    write_skill_dir(
        consumer / "anvil" / "skills",
        "ghost",
        description="a skill only the source checkout has",
        user_invocable=False,
        commands=["ghost-draft"],
    )
    _linked_repo(consumer, tmp_path / "nowhere")

    assert introspect.read_manifest(consumer).installed_skills == ()
    model = introspect.build_model(consumer)
    assert model.degraded is False
    assert model.skills == ()
    assert model.unknown_skills == ()


def test_build_model_on_a_linked_install_is_not_degraded(tmp_path):
    link_root = tmp_path / "link-root"
    _channel(link_root)
    consumer = tmp_path / "consumer"
    _linked_repo(consumer, link_root)

    model = introspect.build_model(consumer)

    assert model.degraded is False
    assert model.anvil_version == CHANNEL_VERSION
    assert {s.name for s in model.skills} == set(LINKED_SKILLS)
    memo = model.find("memo")
    assert memo is not None
    assert memo.commands == ("memo-draft",)
    assert memo.rubric_total == 44
    assert memo.version is None


def test_render_help_on_a_linked_install_shows_the_channel_version_and_writes_nothing(
    tmp_path, monkeypatch
):
    monkeypatch.delenv("ANTIGRAVITY_AGENT", raising=False)
    link_root = tmp_path / "link-root"
    _channel(link_root)
    consumer = tmp_path / "consumer"
    _linked_repo(consumer, link_root)
    before = _tree_hash(consumer)

    overview = introspect.render_help(consumer)
    deep_dive = introspect.render_help(consumer, skill="memo")

    assert CHANNEL_VERSION in overview
    assert "degraded" not in overview.lower()
    assert "memo through the link." in overview
    assert "`/anvil:memo-draft`" in deep_dive
    assert _tree_hash(consumer) == before


@pytest.mark.parametrize("as_link", [True, False])
def test_shim_enumeration_scans_the_linked_codex_parent(tmp_path, as_link):
    """Issue #1562: Codex skills sit one level below a single ``.agents/skills/anvil``."""

    _linked_codex_parent(tmp_path, ("memo", "essay"), as_link=as_link)
    assert introspect.enumerate_shim_skills(tmp_path) == ("essay", "memo")


def test_shim_enumeration_unions_the_linked_codex_parent_with_claude_shims(tmp_path):
    _linked_codex_parent(tmp_path, ("memo", "essay"))
    write_shim(tmp_path, "help")
    assert introspect.enumerate_shim_skills(tmp_path) == ("essay", "help", "memo")


def test_build_model_degraded_on_a_codex_only_linked_install_reports_every_skill(tmp_path):
    """No manifest, no ``.claude/``: the linked Codex parent alone recovers the list."""

    build_repo(tmp_path, with_manifest=False)
    shutil.rmtree(tmp_path / ".claude")
    _linked_codex_parent(tmp_path, ("essay", "help", "memo", "project-scout"))

    model = introspect.build_model(tmp_path)

    # The list comes from the linked Codex parent, not from the skill-dir
    # fallback enumerate_source_skills would have found.
    assert introspect.enumerate_shim_skills(tmp_path) == (
        "essay",
        "help",
        "memo",
        "project-scout",
    )
    assert model.degraded is True
    assert {s.name for s in model.skills} == {"essay", "help", "memo", "project-scout"}
    assert model.unknown_skills == ()
