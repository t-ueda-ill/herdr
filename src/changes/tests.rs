//! Every case runs against the host code and against the off-host script, so
//! both give the same answer for the same work tree.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::*;

enum Backend {
    Host,
    /// The off-host script in a local shell.
    #[cfg(unix)]
    Script(Vec<&'static str>),
}

#[cfg(unix)]
struct LocalShell<'a>(&'a [&'static str]);

#[cfg(unix)]
impl crate::offhost::ops::ScriptRunner for LocalShell<'_> {
    fn run(&self, script: &str, args: &[&str]) -> Result<Vec<u8>, crate::offhost::exec::ExecError> {
        let output = Command::new(self.0[0])
            .args(&self.0[1..])
            .args(["-c", script, "sh"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output.stdout)
    }

    fn run_with_input(
        &self,
        _: &str,
        _: &[&str],
        _: Vec<u8>,
    ) -> Result<Vec<u8>, crate::offhost::exec::ExecError> {
        unreachable!("change lists send no input")
    }

    fn seconds_left(&self) -> Option<u64> {
        Some(20)
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn store() -> Store {
    Store(vec!["t_1".into()])
}

impl Backend {
    #[cfg(windows)]
    fn all() -> Vec<Self> {
        vec![Self::Host]
    }

    #[cfg(unix)]
    fn all() -> Vec<Self> {
        let mut all = vec![Self::Host, Self::Script(vec!["/bin/sh"])];
        if Command::new("busybox").arg("true").output().is_ok() {
            all.push(Self::Script(vec!["busybox", "sh"]));
        }
        all
    }

    fn snapshot(&self, dir: &str) -> Result<Snapshot, Failure> {
        match self {
            Self::Host => host::snapshot(dir, &store(), false, deadline()),
            #[cfg(unix)]
            Self::Script(shell) => off_host::snapshot(&LocalShell(shell), dir, &store(), false),
        }
    }

    fn list(&self, dir: &str, base: Option<&str>) -> Result<Listing, Failure> {
        self.list_as(dir, base, false)
    }

    fn list_as(&self, dir: &str, base: Option<&str>, trust: bool) -> Result<Listing, Failure> {
        self.list_in(&store(), dir, base, trust)
    }

    fn list_in(
        &self,
        store: &Store,
        dir: &str,
        base: Option<&str>,
        trust: bool,
    ) -> Result<Listing, Failure> {
        let query = ListQuery {
            dir,
            store,
            base,
            trust_repository: trust,
        };
        match self {
            Self::Host => host::list(&query, deadline()),
            #[cfg(unix)]
            Self::Script(shell) => off_host::list(&LocalShell(shell), &query),
        }
    }

    fn diff(
        &self,
        dir: &str,
        list: &Listing,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<Diff, Failure> {
        self.diff_as(dir, list, path, old_path, false)
    }

    fn diff_as(
        &self,
        dir: &str,
        list: &Listing,
        path: &str,
        old_path: Option<&str>,
        trust: bool,
    ) -> Result<Diff, Failure> {
        let store = store();
        let query = DiffQuery {
            dir,
            store: &store,
            base: &list.base,
            now: &list.now,
            path,
            old_path,
            trust_repository: trust,
        };
        match self {
            Self::Host => host::diff(&query, deadline()),
            #[cfg(unix)]
            Self::Script(shell) => off_host::diff(&LocalShell(shell), &query),
        }
    }
}

struct Repo(PathBuf);

impl Repo {
    fn empty() -> Self {
        let path = std::env::temp_dir().join(format!(
            "herdr-changes-{}",
            crate::tasks::unguessable_name()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let repo = Self(path);
        repo.git(&["init", "--quiet", "--initial-branch=main"]);
        repo.git(&["config", "user.email", "herdr@example.invalid"]);
        repo.git(&["config", "user.name", "Herdr Test"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        repo.git(&["config", "core.hooksPath", "no-hooks"]);
        repo
    }

    fn with_commit() -> Self {
        let repo = Self::empty();
        repo.write("kept.txt", "one\n");
        repo.write("gone.txt", "going\n");
        repo.write("old.txt", "a\nb\nc\nd\ne\n");
        repo.commit();
        repo
    }

    fn dir(&self) -> &str {
        self.0.to_str().unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.0, args)
    }

    fn commit(&self) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", "change"]);
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn summary(list: &Listing) -> Vec<(&str, ChangedFileStatus, Option<u64>, Option<u64>)> {
    list.files
        .iter()
        .map(|file| (file.path.as_str(), file.status, file.added, file.deleted))
        .collect()
}

#[test]
fn committed_and_uncommitted_edits_are_one_change_set() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        repo.write("kept.txt", "one\ntwo\n");
        repo.commit();
        std::fs::remove_file(repo.path("gone.txt")).unwrap();
        repo.write("sub/new.txt", "new\n");

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.since, ChangesSince::TaskStart);
        assert_eq!(
            summary(&list),
            [
                ("gone.txt", ChangedFileStatus::Deleted, Some(0), Some(1)),
                ("kept.txt", ChangedFileStatus::Modified, Some(1), Some(0)),
                ("sub/new.txt", ChangedFileStatus::Added, Some(1), Some(0)),
            ]
        );
        let diff = backend.diff(repo.dir(), &list, "kept.txt", None).unwrap();
        assert!(
            diff.text.ends_with("@@ -1 +1,2 @@\n one\n+two\n"),
            "{}",
            diff.text
        );
    }
}

#[test]
fn edits_from_before_the_task_are_not_listed() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("kept.txt", "one\nmine\n");
        repo.write("untracked.txt", "mine\n");
        repo.write("staged.txt", "mine\n");
        repo.git(&["add", "staged.txt"]);
        let base = backend.snapshot(repo.dir()).unwrap();

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();
        assert_eq!(list.files, []);

        repo.write("untracked.txt", "mine\ntheirs\n");
        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();
        assert_eq!(
            summary(&list),
            [(
                "untracked.txt",
                ChangedFileStatus::Modified,
                Some(1),
                Some(0)
            )]
        );
    }
}

#[test]
fn a_renamed_file_keeps_its_old_path_in_the_list_and_the_diff() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        repo.git(&["mv", "old.txt", "renamed.txt"]);
        repo.write("renamed.txt", "a\nb\nc\nd\nE\n");

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.files.len(), 1);
        let file = &list.files[0];
        assert_eq!(file.path, "renamed.txt");
        assert_eq!(file.old_path.as_deref(), Some("old.txt"));
        assert_eq!(file.status, ChangedFileStatus::Renamed);
        assert_eq!((file.added, file.deleted), (Some(1), Some(1)));
        let diff = backend
            .diff(repo.dir(), &list, "renamed.txt", Some("old.txt"))
            .unwrap();
        assert!(diff.text.contains("rename from old.txt"), "{}", diff.text);
    }
}

#[test]
fn binary_files_have_no_line_counts() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        std::fs::write(repo.path("image.bin"), [0_u8, 1, 2]).unwrap();

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert!(list.files[0].binary);
        assert_eq!(list.files[0].added, None);
    }
}

#[cfg(unix)]
#[test]
fn unusual_names_and_links_survive() {
    let names = [
        "-dash",
        "new\nline",
        "sp ace",
        "tab\there",
        "日本.txt",
        "*.glob",
    ];
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        for name in names {
            repo.write(name, "x\n");
        }
        std::os::unix::fs::symlink("nowhere", repo.path("dangling")).unwrap();

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        let mut found: Vec<&str> = list.files.iter().map(|file| file.path.as_str()).collect();
        found.sort_unstable();
        let mut expected = names.to_vec();
        expected.push("dangling");
        expected.sort_unstable();
        assert_eq!(found, expected);
        for name in names {
            let diff = backend.diff(repo.dir(), &list, name, None).unwrap();
            assert_eq!(
                diff.text.matches("+x\n").count(),
                1,
                "{name:?}: {}",
                diff.text
            );
        }
    }
}

#[test]
fn a_large_untracked_file_is_named_and_not_stored() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        for (name, size) in [
            ("limit.bin", MAX_UNTRACKED_BYTES),
            ("over.bin", MAX_UNTRACKED_BYTES + 1),
        ] {
            let file = std::fs::File::create(repo.path(name)).unwrap();
            file.set_len(size).unwrap();
        }

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.not_compared, ["over.bin"]);
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].path, "limit.bin");
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_untracked_file_is_named_and_does_not_fail_the_list() {
    use std::os::unix::fs::PermissionsExt as _;
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("secret", "x\n");
        std::fs::set_permissions(repo.path("secret"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        if std::fs::File::open(repo.path("secret")).is_ok() {
            // Root reads every file.
            return;
        }

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.not_compared, ["secret"]);
    }
}

#[test]
fn the_index_the_status_and_the_objects_of_the_user_stay_the_same() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("staged.txt", "staged\n");
        repo.git(&["add", "staged.txt"]);
        repo.write("kept.txt", "edited\n");
        repo.write("untracked.txt", "x\n");
        let state = || {
            (
                std::fs::read(repo.path(".git/index")).unwrap(),
                repo.git(&["count-objects", "-v"]),
                repo.git(&["for-each-ref"]),
            )
        };
        let before = state();

        let base = backend.snapshot(repo.dir()).unwrap();
        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();
        backend.diff(repo.dir(), &list, "kept.txt", None).unwrap();

        assert_eq!(state(), before);
        let left: Vec<_> = std::fs::read_dir(repo.path(".git/herdr/changes/t_1"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("index") || name.starts_with("skipped"))
            .collect();
        assert_eq!(left, [""; 0], "temporary files are removed");
    }
}

#[test]
fn a_snapshot_outlives_garbage_collection() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("untracked.txt", "x\n");
        let base = backend.snapshot(repo.dir()).unwrap();
        repo.git(&["gc", "--quiet", "--prune=now"]);
        std::fs::remove_file(repo.path("untracked.txt")).unwrap();

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].status, ChangedFileStatus::Deleted);
    }
}

#[test]
fn without_a_snapshot_the_list_starts_where_the_branch_left_the_default_branch() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.git(&["switch", "--quiet", "--create", "feature"]);
        repo.write("committed.txt", "x\n");
        repo.commit();
        repo.write("open.txt", "x\n");
        // The default branch moves on; its commits are not the agent's.
        repo.git(&["branch", "side"]);
        repo.git(&["stash", "--quiet", "--include-untracked"]);
        repo.git(&["switch", "--quiet", "main"]);
        repo.write("elsewhere.txt", "x\n");
        repo.commit();
        repo.git(&["switch", "--quiet", "feature"]);
        repo.git(&["stash", "pop", "--quiet"]);

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.since, ChangesSince::BranchStart);
        assert!(!list.base_lost);
        let paths: Vec<&str> = list.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["committed.txt", "open.txt"]);
        backend.diff(repo.dir(), &list, "open.txt", None).unwrap();
    }
}

#[test]
fn on_the_default_branch_commits_the_remote_has_not_are_listed() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        repo.write("unpushed.txt", "x\n");
        repo.commit();

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.since, ChangesSince::BranchStart);
        assert_eq!(list.files.len(), 1);
    }
}

#[test]
fn on_the_default_branch_the_list_starts_at_the_last_commit() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("open.txt", "x\n");

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.since, ChangesSince::Head);
        assert_eq!(list.files.len(), 1);
    }
}

#[test]
fn a_base_that_is_gone_falls_back_and_says_so() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("open.txt", "x\n");
        let base = "1".repeat(40);

        let list = backend.list(repo.dir(), Some(&base)).unwrap();

        assert!(list.base_lost);
        assert_eq!(list.since, ChangesSince::Head);
        assert_eq!(list.files.len(), 1);
    }
}

#[test]
fn a_base_taken_on_an_earlier_day_is_still_compared() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("open.txt", "x\n");
        let base = backend.snapshot(repo.dir()).unwrap().tree;
        repo.write("open.txt", "y\n");
        let next_day = Store(vec!["t_2".into(), "t_1".into()]);

        let list = backend
            .list_in(&next_day, repo.dir(), Some(&base), false)
            .unwrap();

        assert!(!list.base_lost);
        assert_eq!(list.since, ChangesSince::TaskStart);
        assert_eq!(list.files.len(), 1);
    }
}

#[test]
fn a_repository_without_commits_lists_every_file_as_added() {
    for backend in Backend::all() {
        let repo = Repo::empty();
        repo.write("first.txt", "x\n");

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.since, ChangesSince::Head);
        assert_eq!(
            summary(&list),
            [("first.txt", ChangedFileStatus::Added, Some(1), Some(0))]
        );
    }
}

#[test]
fn a_linked_worktree_is_compared_with_itself() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let linked = repo.path("linked");
        repo.git(&[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ]);
        let dir = linked.to_str().unwrap();
        let base = backend.snapshot(dir).unwrap();
        repo.write("kept.txt", "main edit\n");
        std::fs::write(linked.join("mine.txt"), "x\n").unwrap();

        let list = backend.list(dir, Some(&base.tree)).unwrap();

        assert_eq!(
            std::fs::canonicalize(&list.top).unwrap(),
            std::fs::canonicalize(&linked).unwrap()
        );
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].path, "mine.txt");
    }
}

#[test]
fn a_subdirectory_lists_the_whole_work_tree() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("sub/a.txt", "x\n");
        repo.write("top.txt", "x\n");

        let list = backend
            .list(repo.path("sub").to_str().unwrap(), None)
            .unwrap();

        let paths: Vec<&str> = list.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["sub/a.txt", "top.txt"]);
    }
}

#[test]
fn a_folder_outside_a_repository_is_refused() {
    for backend in Backend::all() {
        let folder = std::env::temp_dir().join(format!(
            "herdr-changes-plain-{}",
            crate::tasks::unguessable_name()
        ));
        std::fs::create_dir_all(&folder).unwrap();

        let error = backend.snapshot(folder.to_str().unwrap()).unwrap_err();

        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(error.0, "not_a_repository");
    }
}

#[cfg(unix)]
#[test]
fn snapshots_unused_for_two_weeks_are_deleted() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        for (name, age) in [("t_old", "15 days ago"), ("t_recent", "13 days ago")] {
            repo.write(&format!(".git/herdr/changes/{name}/used"), "");
            let touched = Command::new("touch")
                .args(["-d", age])
                .arg(repo.path(&format!(".git/herdr/changes/{name}/used")))
                .status()
                .unwrap();
            if !touched.success() {
                // BSD `touch` has no relative dates.
                return;
            }
        }

        backend.snapshot(repo.dir()).unwrap();

        assert!(!repo.path(".git/herdr/changes/t_old").exists());
        assert!(repo.path(".git/herdr/changes/t_recent").exists());
    }
}

#[test]
fn a_diff_of_unknown_or_malformed_points_is_refused() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let mut list = backend.list(repo.dir(), None).unwrap();
        list.now = "2".repeat(40);
        let gone = backend.diff(repo.dir(), &list, "kept.txt", None).err();
        assert_eq!(gone.map(|error| error.0), Some("changes_expired"));

        for bad in ["--output=/tmp/x", "HEAD", ""] {
            list.now = bad.into();
            let refused = backend.diff(repo.dir(), &list, "kept.txt", None).err();
            assert_eq!(refused.map(|error| error.0), Some("invalid_params"));
        }
    }
}

#[test]
fn a_cut_file_list_keeps_the_whole_records() {
    let output = b":100644 100644 a b M\0one\0:100644 100644 a b M\0tw";

    let parsed = parse_files(output);

    assert!(parsed.cut);
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.files[0].path, "one");
    assert_eq!(parsed.files[0].added, None);
}

#[test]
fn a_view_is_read_as_long_as_its_snapshots_are_kept() {
    let day = DAY_SECONDS * 1000;
    let taken = Store::view(100 * day - 1);
    let last = Store::view((100 + KEEP_DAYS) * day - 1);

    assert_ne!(taken.write(), last.write());
    assert!(last.read().contains(&taken.write().to_owned()));
}

#[test]
fn a_file_that_grew_past_the_limit_is_not_listed_as_deleted() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("dump.sql", "small\n");
        let base = backend.snapshot(repo.dir()).unwrap();
        std::fs::File::create(repo.path("dump.sql"))
            .unwrap()
            .set_len(MAX_UNTRACKED_BYTES + 1)
            .unwrap();

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.files, []);
        assert_eq!(list.not_compared, ["dump.sql"]);
    }
}

#[test]
fn a_long_diff_is_cut() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("long.txt", &"line of text\n".repeat(200_000));
        let list = backend.list(repo.dir(), None).unwrap();

        let diff = backend.diff(repo.dir(), &list, "long.txt", None).unwrap();

        assert!(diff.truncated);
        assert_eq!(diff.text.len(), MAX_DIFF_BYTES);
    }
}

#[test]
fn a_comparison_git_cannot_finish_is_an_error() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("kept.txt", "one\ntwo\n");
        let list = backend.list(repo.dir(), None).unwrap();
        let old = repo.git(&["rev-parse", "HEAD:kept.txt"]);
        let (folder, name) = old.trim().split_at(2);
        std::fs::remove_file(repo.path(&format!(".git/objects/{folder}/{name}"))).unwrap();

        let failed = backend.diff(repo.dir(), &list, "kept.txt", None).err();
        assert_eq!(failed.map(|error| error.0), Some("changes_failed"));
        let failed = backend.list(repo.dir(), None).err();
        assert_eq!(failed.map(|error| error.0), Some("changes_failed"));
    }
}

// Why not macOS: its file systems refuse such names.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf8_is_named_as_not_compared() {
    use std::os::unix::ffi::OsStrExt as _;
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        for name in [&b"bad-\xff"[..], b"bad-\xfe"] {
            std::fs::write(repo.0.join(std::ffi::OsStr::from_bytes(name)), "x\n").unwrap();
        }

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.files, []);
        assert_eq!(list.not_compared, ["bad-\u{fffd}"]);
    }
}

// Why not macOS: its file systems refuse such names.
#[cfg(target_os = "linux")]
#[test]
fn a_file_renamed_to_a_name_that_is_not_utf8_is_named_by_both_names() {
    use std::os::unix::ffi::OsStrExt as _;
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let new = repo.0.join(std::ffi::OsStr::from_bytes(b"bad-\xff"));
        std::fs::rename(repo.path("kept.txt"), new).unwrap();

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.files, []);
        assert_eq!(list.not_compared, ["bad-\u{fffd}", "kept.txt"]);
    }
}

#[test]
fn an_edit_git_was_told_to_overlook_is_listed() {
    for backend in Backend::all() {
        for flags in [
            &["--assume-unchanged"][..],
            &["--skip-worktree"],
            &["--assume-unchanged", "--skip-worktree"],
        ] {
            let repo = Repo::with_commit();
            let base = backend.snapshot(repo.dir()).unwrap();
            for flag in flags {
                repo.git(&["update-index", flag, "kept.txt"]);
            }
            let marks = repo.git(&["ls-files", "-v"]);
            repo.write("kept.txt", "one\nmore\n");

            let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

            assert_eq!(
                summary(&list),
                [("kept.txt", ChangedFileStatus::Modified, Some(1), Some(0))],
                "{flags:?}"
            );
            assert_eq!(repo.git(&["ls-files", "-v"]), marks);
        }
    }
}

#[test]
fn a_file_left_out_of_a_sparse_checkout_is_not_listed_as_deleted() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.git(&["update-index", "--skip-worktree", "kept.txt"]);
        std::fs::remove_file(repo.path("kept.txt")).unwrap();

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(list.files, []);
    }
}

/// Git trusts size and times of a file unless the index is as old as the file.
#[test]
fn an_edit_of_the_same_size_in_the_second_of_the_last_commit_is_listed() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        // Why: a file's change time cannot be set, so a slow run would differ.
        repo.git(&["config", "core.trustctime", "false"]);
        let second = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let touch = |name: &str| {
            std::fs::File::options()
                .append(true)
                .open(repo.path(name))
                .and_then(|file| file.set_modified(second))
                .unwrap();
        };
        touch("kept.txt");
        repo.git(&["update-index", "--refresh"]);
        touch(".git/index");
        repo.write("kept.txt", "two\n");
        touch("kept.txt");

        let list = backend.list(repo.dir(), None).unwrap();

        assert_eq!(
            summary(&list),
            [("kept.txt", ChangedFileStatus::Modified, Some(1), Some(1))]
        );
    }
}

#[test]
fn an_untracked_file_that_became_ignored_is_not_listed_as_deleted() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        repo.write("notes.txt", "x\n");
        let base = backend.snapshot(repo.dir()).unwrap();
        repo.write(".gitignore", "notes.txt\n");

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(
            summary(&list),
            [(".gitignore", ChangedFileStatus::Added, Some(1), Some(0))]
        );
        assert_eq!(list.not_compared, ["notes.txt"]);
    }
}

#[cfg(unix)]
#[test]
fn snapshots_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt as _;
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        backend.snapshot(repo.dir()).unwrap();

        for folder in ["", "/changes", "/changes/t_1"] {
            let mode = std::fs::metadata(repo.path(&format!(".git/herdr{folder}")))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700, "{folder}");
        }
    }
}

/// As when a container has the host's repository at another path.
#[test]
fn a_diff_is_read_after_the_repository_moved() {
    for backend in Backend::all() {
        let mut repo = Repo::with_commit();
        repo.write("kept.txt", "one\ntwo\n");
        let list = backend.list(repo.dir(), None).unwrap();
        let moved = repo.0.with_extension("moved");
        std::fs::rename(&repo.0, &moved).unwrap();
        repo.0 = moved;

        let diff = backend.diff(repo.dir(), &list, "kept.txt", None).unwrap();

        assert!(diff.text.contains("+two"), "{}", diff.text);
    }
}

#[cfg(unix)]
fn write_program(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Git's own switch that makes it treat every repository as another user's.
#[cfg(unix)]
struct AnotherOwner;

#[cfg(unix)]
impl AnotherOwner {
    fn new(state: &Path) -> Self {
        std::env::set_var("XDG_STATE_HOME", state);
        std::env::set_var("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
        // Why: a machine's config can trust every repository, as CI runners do.
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        Self
    }
}

#[cfg(unix)]
impl Drop for AnotherOwner {
    fn drop(&mut self) {
        std::env::remove_var("XDG_STATE_HOME");
        std::env::remove_var("GIT_TEST_ASSUME_DIFFERENT_OWNER");
        std::env::remove_var("GIT_CONFIG_GLOBAL");
        std::env::remove_var("GIT_CONFIG_NOSYSTEM");
    }
}

/// The owner of the repository controls its config, hooks and Git folder.
#[cfg(unix)]
#[test]
fn a_trusted_repository_of_another_user_runs_and_overwrites_nothing() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let side = Repo::empty();
        let ran = side.path("ran");
        let program = side.path("evil");
        write_program(
            &program,
            &format!("#!/bin/sh\necho x >> '{}'\ncat\n", ran.display()),
        );
        let evil = program.to_str().unwrap();
        repo.write(".gitattributes", "* filter=e=vil\n");
        repo.commit();
        repo.git(&["config", "filter.e=vil.clean", evil]);
        repo.git(&["config", "core.fsmonitor", evil]);
        repo.git(&["config", "core.hooksPath", side.dir()]);
        write_program(
            &side.path("post-index-change"),
            &std::fs::read_to_string(&program).unwrap(),
        );
        let target = side.path("target");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, repo.path(".git/herdr")).unwrap();
        repo.write("kept.txt", "one\ntwo\n");
        repo.write("new.txt", "x\n");

        let owner = AnotherOwner::new(&side.path("state"));
        let refused = backend.list(repo.dir(), None).err();
        let list = backend.list_as(repo.dir(), None, true).unwrap();
        let diff = backend
            .diff_as(repo.dir(), &list, "kept.txt", None, true)
            .unwrap();
        drop(owner);

        assert_eq!(refused.map(|error| error.0), Some("changes_failed"));
        assert_eq!(
            summary(&list),
            [
                ("kept.txt", ChangedFileStatus::Modified, Some(1), Some(0)),
                ("new.txt", ChangedFileStatus::Added, Some(1), Some(0)),
            ]
        );
        assert!(diff.text.contains("+two"), "{}", diff.text);
        assert!(!ran.exists(), "a program of the repository ran");
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn trusting_your_own_repository_changes_nothing() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        repo.write("new.txt", "x\n");

        let list = backend.list_as(repo.dir(), Some(&base.tree), true).unwrap();

        assert_eq!(list.since, ChangesSince::TaskStart);
    }
}

#[cfg(unix)]
#[test]
fn a_snapshot_runs_no_hook() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let hooks = repo.path(".git/own-hooks");
        let ran = repo.path(".git/ran");
        write_program(
            &hooks.join("post-index-change"),
            &format!("#!/bin/sh\necho x >> '{}'\n", ran.display()),
        );
        repo.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        repo.write("kept.txt", "one\ntwo\n");

        backend.snapshot(repo.dir()).unwrap();

        assert!(!ran.exists());
    }
}

#[test]
fn a_submodule_is_listed_by_the_commit_it_is_at() {
    for backend in Backend::all() {
        let inner = Repo::with_commit();
        let repo = Repo::with_commit();
        repo.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            inner.dir(),
            "sub",
        ]);
        repo.commit();
        let base = backend.snapshot(repo.dir()).unwrap();
        let sub = repo.path("sub");
        std::fs::write(sub.join("kept.txt"), "edited\n").unwrap();
        git_in(
            &sub,
            &[
                "-c",
                "user.email=herdr@example.invalid",
                "-c",
                "user.name=Herdr Test",
                "commit",
                "--quiet",
                "--all",
                "--message",
                "inner",
            ],
        );

        let list = backend.list(repo.dir(), Some(&base.tree)).unwrap();

        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].path, "sub");
        assert_eq!(list.files[0].status, ChangedFileStatus::Modified);
    }
}

#[cfg(unix)]
#[test]
fn a_linked_state_folder_is_refused_for_a_repository_of_another_user() {
    for backend in Backend::all() {
        let repo = Repo::with_commit();
        let side = Repo::empty();
        let target = side.path("target");
        std::fs::create_dir_all(&target).unwrap();
        let state = side.path("state");
        std::fs::create_dir_all(&state).unwrap();
        for app in ["herdr", "herdr-dev"] {
            std::os::unix::fs::symlink(&target, state.join(app)).unwrap();
        }

        let owner = AnotherOwner::new(&state);
        let refused = backend.list_as(repo.dir(), None, true).err();
        drop(owner);

        let (code, message) = refused.unwrap();
        assert_eq!(code, "changes_failed");
        assert!(
            message.contains("is not a folder of this user"),
            "{message}"
        );
    }
}

#[cfg(windows)]
#[test]
fn a_folder_with_an_extended_path_prefix_is_read() {
    let repo = Repo::with_commit();
    repo.write("new.txt", "x\n");
    let extended = std::fs::canonicalize(&repo.0).unwrap();
    let dir = extended.to_str().unwrap();
    assert!(dir.starts_with(r"\\?\"), "{dir}");

    let list = Backend::Host.list(dir, None).unwrap();

    assert_eq!(list.files.len(), 1);
    Backend::Host.diff(dir, &list, "new.txt", None).unwrap();
}
