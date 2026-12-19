from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts.worktree import main, seed_target

OLD_MTIME = 1_700_000_000


def git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True, encoding="utf-8"
    ).stdout.strip()


def built_target(checkout: Path) -> Path:
    artifact = checkout / "target" / "debug" / "deps" / "libherdr.rlib"
    artifact.parent.mkdir(parents=True)
    artifact.write_text("built")
    os.utime(artifact, (OLD_MTIME, OLD_MTIME))
    return artifact


class SeedTargetTests(unittest.TestCase):
    def test_the_build_output_is_copied_with_its_timestamps(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source, dest = Path(tmp, "source"), Path(tmp, "dest")
            built_target(source)
            dest.mkdir()

            self.assertTrue(seed_target(source, dest))

            copied = dest / "target" / "debug" / "deps" / "libherdr.rlib"
            self.assertEqual(copied.read_text(), "built")
            self.assertEqual(int(copied.stat().st_mtime), OLD_MTIME)

    def test_a_checkout_that_never_built_seeds_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source, dest = Path(tmp, "source"), Path(tmp, "dest")
            source.mkdir()
            dest.mkdir()

            self.assertFalse(seed_target(source, dest))
            self.assertFalse((dest / "target").exists())

    def test_an_existing_build_output_is_left_alone(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            source, dest = Path(tmp, "source"), Path(tmp, "dest")
            built_target(source)
            (dest / "target").mkdir(parents=True)
            (dest / "target" / "mine").write_text("keep")

            self.assertFalse(seed_target(source, dest))
            self.assertEqual((dest / "target" / "mine").read_text(), "keep")
            self.assertFalse((dest / "target" / "debug").exists())


    def test_a_symlinked_build_output_is_not_copied(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            shared, source, dest = Path(tmp, "shared"), Path(tmp, "source"), Path(tmp, "dest")
            built_target(shared)
            source.mkdir()
            dest.mkdir()
            try:
                (source / "target").symlink_to(shared / "target", target_is_directory=True)
            except OSError:
                self.skipTest("symlinks need privileges on this host")

            self.assertFalse(seed_target(source, dest))
            self.assertFalse((dest / "target").exists())


def commit(repo: Path) -> None:
    git(repo, "add", "-A")
    git(repo, "-c", "user.name=t", "-c", "user.email=t@example.com",
        "-c", "commit.gpgsign=false",
        "commit", "-q", "--allow-empty", "-m", "commit")


class WorktreeCommandTests(unittest.TestCase):
    def test_sources_built_unchanged_keep_their_build_time_age(self) -> None:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            repo = Path(tmp, "herdr")
            (repo / "src").mkdir(parents=True)
            (repo / "src" / "same.rs").write_text("same")
            (repo / "src" / "edited.rs").write_text("committed")
            git(repo, "init", "-q", "-b", "master")
            commit(repo)
            (repo / "src" / "edited.rs").write_text("edited after commit")
            for name in ["same.rs", "edited.rs"]:
                os.utime(repo / "src" / name, (OLD_MTIME, OLD_MTIME))
            built_target(repo)

            main(["task-b", "feature/task-b", "--base", "master"], cwd=repo)

            worktree = Path(tmp, "herdr-worktrees", "task-b")
            self.assertEqual(int((worktree / "src" / "same.rs").stat().st_mtime), OLD_MTIME)
            self.assertEqual((worktree / "src" / "edited.rs").read_text(), "committed")
            self.assertNotEqual(
                int((worktree / "src" / "edited.rs").stat().st_mtime), OLD_MTIME
            )

    def test_directories_of_unchanged_sources_keep_their_build_time_age(self) -> None:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            repo = Path(tmp, "herdr")
            for name in ["vendor/lib/a.zig", "src/edited.rs"]:
                (repo / name).parent.mkdir(parents=True, exist_ok=True)
                (repo / name).write_text("committed")
            git(repo, "init", "-q", "-b", "master")
            commit(repo)
            (repo / "src" / "edited.rs").write_text("edited after commit")
            for name in ["vendor/lib", "vendor", "src"]:
                os.utime(repo / name, (OLD_MTIME, OLD_MTIME))
            built_target(repo)

            main(["task-c", "feature/task-c", "--base", "master"], cwd=repo)

            worktree = Path(tmp, "herdr-worktrees", "task-c")
            for name in ["vendor/lib", "vendor"]:
                self.assertEqual(int((worktree / name).stat().st_mtime), OLD_MTIME, name)
            self.assertNotEqual(int((worktree / "src").stat().st_mtime), OLD_MTIME)

    def test_a_task_worktree_starts_beside_the_repo_with_the_current_build(self) -> None:
        # Git marks object files read-only, which Windows refuses to delete.
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            repo = Path(tmp, "herdr")
            repo.mkdir()
            git(repo, "init", "-q", "-b", "master")
            commit(repo)
            built_target(repo)

            status = main(["task-a", "feature/task-a", "--base", "master"], cwd=repo)

            self.assertEqual(status, 0)
            worktree = Path(tmp, "herdr-worktrees", "task-a")
            self.assertEqual(git(worktree, "branch", "--show-current"), "feature/task-a")
            copied = worktree / "target" / "debug" / "deps" / "libherdr.rlib"
            self.assertEqual(int(copied.stat().st_mtime), OLD_MTIME)


if __name__ == "__main__":
    unittest.main()
