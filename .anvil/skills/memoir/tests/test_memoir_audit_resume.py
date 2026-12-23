"""Exercise the memoir-audit command's sibling selection on the worked chapter."""

import re
import shutil
import subprocess
from pathlib import Path
from textwrap import dedent

import pytest

from anvil.lib import sidecar

SKILL = Path(__file__).resolve().parents[1]
EXAMPLE = SKILL / "examples" / "grani-memoir-mini"
CHAPTER = Path("00-introduction/00-introduction.1")
MANIFEST = "verdict.md,findings.md,comments.md,_summary.md,_meta.json,_progress.json"


def command_block(language):
    command = (SKILL / "commands/memoir-audit.md").read_text()
    block = re.search(rf"```{language}\n(.*?)```", command, re.DOTALL)
    assert block, f"memoir-audit needs its {language} procedure"
    return dedent(block[1]).strip()


def audit_plan(project):
    inputs = {"project_dir": project, "version_dir": project / CHAPTER}
    exec(command_block("python"), inputs)  # noqa: S102 - exercise the shipped command
    return inputs["required"], inputs["pending"]


@pytest.mark.parametrize(
    ("corpus", "published", "expected"),
    [
        ("resolved", (), ("audit", "corpus-audit")),
        ("resolved", ("audit",), ("corpus-audit",)),
        ("resolved", ("corpus-audit",), ("audit",)),
        ("resolved", ("audit", "corpus-audit"), ()),
        ("undeclared", (), ("audit",)),
        ("undeclared", ("audit",), ()),
        ("missing", (), ("audit",)),
        ("partially-resolved", ("audit",), ("corpus-audit",)),
    ],
)
def test_resume_audit(tmp_path, corpus, published, expected):
    # Start with the chapter and BRIEF. Add just the published siblings.
    project = tmp_path / "memoir"
    shutil.copytree(
        EXAMPLE, project, ignore=shutil.ignore_patterns("*.audit", "*.corpus-audit")
    )
    if corpus == "undeclared":
        brief = project / "BRIEF.md"
        declaration = "corpus:\n  - transcripts/\n  - letters/\n"
        assert declaration in brief.read_text()
        brief.write_text(brief.read_text().replace(declaration, ""))
    if corpus in ("missing", "partially-resolved"):
        (project / "letters").rename(project / "letters-unavailable")
    if corpus == "missing":
        (project / "transcripts").rename(project / "transcripts-unavailable")

    version = project / CHAPTER
    original = EXAMPLE / CHAPTER.parent
    for kind in published:
        final = version.with_name(f"{version.name}.{kind}")
        shutil.copytree(original / final.name, final)

    def published_bytes():
        return {
            path: path.read_bytes()
            for kind in published
            for path in version.with_name(f"{version.name}.{kind}").iterdir()
        }

    preserved = published_bytes()
    # Simulate interruption before publication, alongside any completed sibling.
    for kind in expected:
        staging = sidecar.stage_enter(version.with_name(f"{version.name}.{kind}"))
        (staging / "partial").touch()

    _, pending = audit_plan(project)
    assert pending == [version.with_name(f"{version.name}.{kind}") for kind in expected]

    for final in pending:
        staging = sidecar.staging_path_for(final)
        assert sidecar.main(["cleanup", str(final)]) == 0
        assert sidecar.main(["stage", str(final)]) == 0
        for name in MANIFEST.split(","):
            shutil.copyfile(original / final.name / name, staging / name)
        assert sidecar.main(["commit", str(final), "--required", MANIFEST]) == 0
        assert sorted(p.name for p in final.iterdir()) == sorted(MANIFEST.split(","))

    assert published_bytes() == preserved
    assert version.with_name(f"{version.name}.audit").is_dir()
    has_corpus = corpus in ("resolved", "partially-resolved")
    assert version.with_name(f"{version.name}.corpus-audit").is_dir() == has_corpus


@pytest.mark.parametrize(
    ("published_count", "ignored_file"),
    [
        pytest.param(1, None, id="after-general"),
        pytest.param(2, None, id="after-both"),
        pytest.param(2, "_progress.json", id="after-both-with-ignore"),
    ],
)
def test_git_sync_after_interruption(tmp_path, published_count, ignored_file):
    project = tmp_path / "my memoir"
    shutil.copytree(
        EXAMPLE, project, ignore=shutil.ignore_patterns("*.audit", "*.corpus-audit")
    )

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=project, text=True).strip()

    git("init", "--quiet")
    git("config", "user.name", "Memoir Test")
    git("config", "user.email", "memoir@example.invalid")
    if ignored_file:
        (project / ".gitignore").write_text(f"{ignored_file}\n")
        git("add", "--", ".gitignore")
    git("add", "--", "BRIEF.md", str(CHAPTER))
    git("commit", "-qm", "Start chapter")

    def publish(final):
        with sidecar.staged_sidecar(
            final, required_files=MANIFEST.split(",")
        ) as staging:
            for name in MANIFEST.split(","):
                shutil.copyfile(
                    EXAMPLE / CHAPTER.parent / final.name / name, staging / name
                )

    required, pending = audit_plan(project)
    for final in pending[:published_count]:
        publish(final)
    preserved = {
        path: (path.read_bytes(), path.stat().st_mtime_ns)
        for final in pending[:published_count]
        for path in final.iterdir()
    }
    (required[0] / "personal-notes.md").touch()
    (project / "other-phase.md").touch()
    git("add", "--", "other-phase.md")

    def resume():
        required, pending = audit_plan(project)
        for final in pending:
            publish(final)
        subprocess.run(
            [
                "bash",
                "-c",
                command_block("bash"),
                "git-sync",
                str(CHAPTER),
                "false",
                *required,
            ],
            cwd=project,
            check=True,
        )

    resume()
    expected = {
        str(final.relative_to(project) / name)
        for final in required
        for name in MANIFEST.split(",")
        if name != ignored_file
    }
    assert set(git("diff", "--name-only", "HEAD^", "HEAD").splitlines()) == expected
    assert (
        git("log", "-1", "--format=%s")
        == "anvil(memoir/audit): 00-introduction.1 [AUDITED]"
    )
    assert git("diff", "--cached", "--name-only") == "other-phase.md"
    for path, (contents, mtime) in preserved.items():
        assert path.read_bytes() == contents
        assert path.stat().st_mtime_ns == mtime
        if path.name == ignored_file:
            assert git("ls-files", "--", str(path.relative_to(project))) == ""
            continue
        assert (
            subprocess.check_output(
                ["git", "show", f"HEAD:{path.relative_to(project)}"], cwd=project
            )
            == contents
        )

    synced = git("rev-parse", "HEAD")
    resume()
    assert git("rev-parse", "HEAD") == synced
    assert git("diff", "--cached", "--name-only") == "other-phase.md"
