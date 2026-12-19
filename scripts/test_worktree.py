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


class WorktreeCommandTests(unittest.TestCase):
    def test_a_task_worktree_starts_beside_the_repo_with_the_current_build(self) -> None:
        # Git marks object files read-only, which Windows refuses to delete.
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            repo = Path(tmp, "herdr")
            repo.mkdir()
            git(repo, "init", "-q", "-b", "master")
            git(repo, "-c", "user.name=t", "-c", "user.email=t@example.com",
                "-c", "commit.gpgsign=false",
                "commit", "-q", "--allow-empty", "-m", "init")
            built_target(repo)

            status = main(["task-a", "feature/task-a", "--base", "master"], cwd=repo)

            self.assertEqual(status, 0)
            worktree = Path(tmp, "herdr-worktrees", "task-a")
            self.assertEqual(git(worktree, "branch", "--show-current"), "feature/task-a")
            copied = worktree / "target" / "debug" / "deps" / "libherdr.rlib"
            self.assertEqual(int(copied.stat().st_mtime), OLD_MTIME)


if __name__ == "__main__":
    unittest.main()
