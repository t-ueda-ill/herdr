"""Create a task worktree that starts from the current checkout's build.

Cargo fingerprints path dependencies by workspace-relative paths and by file
mtimes. A copied `target/` keeps its timestamps, and sources whose content is
the same in both checkouts take the source checkout's mtimes, so only what
really differs rebuilds. Sharing one CARGO_TARGET_DIR between worktrees does
not work: the checkouts' sources carry different mtimes, so the two trees keep
rebuilding each other's artifacts.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path, PurePosixPath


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


def match_unchanged_mtimes(source_checkout: Path, dest_checkout: Path) -> int:
    """Give tracked files with the same content in both checkouts the source mtime."""
    head = git(dest_checkout, "rev-parse", "HEAD")
    # Working tree against the new checkout's commit: uncommitted edits count as
    # different, so a file the source built from other content stays new here.
    differs = set(git(source_checkout, "diff", "--name-only", "-z", head).split("\0"))
    # rerun-if-changed on a directory also reads the directories' own mtimes; a
    # directory that gained or lost an entry is an ancestor of a differing path.
    changed_dirs = {parent for name in differs if name for parent in PurePosixPath(name).parents}
    names = [name for name in git(dest_checkout, "ls-files", "-z").split("\0") if name]
    dirs = {parent for name in names for parent in PurePosixPath(name).parents}
    matched = 0
    for name in names:
        if name in differs:
            continue
        source, dest = source_checkout / name, dest_checkout / name
        if source.is_symlink() or dest.is_symlink() or not source.is_file():
            continue
        copy_times(source, dest)
        matched += 1
    for name in dirs - changed_dirs - {PurePosixPath(".")}:
        source, dest = source_checkout / name, dest_checkout / name
        if source.is_dir() and not source.is_symlink() and dest.is_dir():
            copy_times(source, dest)
    return matched


def copy_times(source: Path, dest: Path) -> None:
    stat = source.stat()
    os.utime(dest, ns=(stat.st_atime_ns, stat.st_mtime_ns))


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
        matched = match_unchanged_mtimes(here, worktree)
        print(f"seeded {worktree / 'target'} from {here / 'target'} ({matched} sources unchanged)")
    print(worktree)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
