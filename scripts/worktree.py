"""Create a task worktree that starts from the current checkout's build.

Cargo fingerprints path dependencies by paths relative to the workspace and by
file mtimes, so a copied `target/` with preserved timestamps is fresh in the new
worktree. Sharing one CARGO_TARGET_DIR between worktrees does not work: each
checkout's sources carry different mtimes, so the two trees keep rebuilding
each other's artifacts.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
from pathlib import Path


def seed_target(source_checkout: Path, dest_checkout: Path) -> bool:
    source = source_checkout / "target"
    dest = dest_checkout / "target"
    # A symlinked target is shared on purpose; copying the link would share it too.
    if source.is_symlink() or not source.is_dir() or dest.exists():
        return False
    if sys.platform.startswith("linux"):
        # Reflinks make the copy free on btrfs/XFS; elsewhere cp still beats
        # copytree by streaming in C.
        subprocess.run(
            ["cp", "-a", "--reflink=auto", str(source), str(dest)], check=True
        )
    else:
        shutil.copytree(source, dest, symlinks=True, copy_function=shutil.copy2)
    return True


def git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True, encoding="utf-8"
    ).stdout.strip()


def main(argv: list[str] | None = None, cwd: Path | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("slug", help="directory name under ../herdr-worktrees")
    parser.add_argument("branch", help="new branch for the task")
    parser.add_argument("--base", default="origin/master")
    args = parser.parse_args(argv)

    here = Path(git(cwd or Path.cwd(), "rev-parse", "--show-toplevel"))
    common_dir = Path(
        git(here, "rev-parse", "--path-format=absolute", "--git-common-dir")
    )
    worktree = common_dir.parent.parent / "herdr-worktrees" / args.slug

    git(here, "worktree", "add", "-b", args.branch, str(worktree), args.base)
    if seed_target(here, worktree):
        print(f"seeded {worktree / 'target'} from {here / 'target'}")
    print(worktree)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
