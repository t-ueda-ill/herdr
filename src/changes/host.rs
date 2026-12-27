//! Change lists for work trees on the server's host. Why not the off-host
//! script: a Windows host has no `sh`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::{
    cut_diff, not_a_repository, snapshots_gone, Diff, DiffQuery, Failure, ListQuery, Listing,
    Snapshot, Store, DAY_SECONDS, DEFAULT_BRANCHES, KEEP_DAYS, MAX_DIFF_BYTES, MAX_LIST_BYTES,
    MAX_UNTRACKED_BYTES,
};
use crate::api::schema::ChangesSince;
use crate::noninteractive_process::{run_with_deadline_limited, RawProcessOutput, RunError};

fn failure(detail: impl std::fmt::Display) -> Failure {
    ("changes_failed", detail.to_string())
}

struct Repository {
    top: String,
    git_dir: PathBuf,
    objects: PathBuf,
    /// Holds one folder of snapshot objects per store.
    stores: PathBuf,
    /// Before a store's name, where repositories share `stores`.
    prefix: String,
    /// It belongs to another user. Why it matters: that user writes its config
    /// and its Git folder, so a filter or hook would run as this user and a
    /// link would redirect our files. Snapshots then use a Git folder of ours.
    foreign: bool,
    deadline: Instant,
}

/// One folder of snapshot objects in use.
struct Session<'a> {
    repository: &'a Repository,
    folder: PathBuf,
    /// A name no running Git uses; the file exists only while a snapshot is taken.
    index: PathBuf,
}

fn run(
    directory: &str,
    trust: bool,
    args: &[&str],
    env: &[(&str, &OsStr)],
    input: Option<Vec<u8>>,
    stdout_limit: usize,
    deadline: Instant,
) -> Result<RawProcessOutput, Failure> {
    let mut argv = vec![
        "--literal-pathspecs",
        "-C",
        directory,
        // Why: a configured monitor would start a daemon or a program of the
        // repository for a read the user did not see.
        "-c",
        "core.fsmonitor=false",
        // Why: a split index would leave its shared half in the user's Git folder.
        "-c",
        "core.splitIndex=false",
    ];
    let mut env = env.to_vec();
    if trust {
        argv.extend(["-c", "safe.directory=*"]);
        // Why: a missing object would be fetched with a program its config names.
        env.extend([
            ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
            ("GIT_ALLOW_PROTOCOL", OsStr::new("")),
        ]);
    }
    argv.extend(args);
    run_with_deadline_limited(Path::new("git"), &argv, &env, input, stdout_limit, deadline).map_err(
        |error| match error {
            RunError::NotFound => failure("git is not installed"),
            RunError::Timeout => failure("git did not answer in time"),
            RunError::Failed { detail, .. } => failure(detail),
        },
    )
}

/// Why the last line: warnings such as line-ending advice come first.
fn git_error(output: &RawProcessOutput) -> Failure {
    let message = String::from_utf8_lossy(&output.stderr);
    failure(message.trim().lines().last().unwrap_or("git failed"))
}

fn succeeded(output: RawProcessOutput) -> Result<Vec<u8>, Failure> {
    if output.status == Some(0) {
        Ok(output.stdout)
    } else {
        Err(git_error(&output))
    }
}

fn line(output: &[u8]) -> String {
    String::from_utf8_lossy(output)
        .trim_end_matches(['\n', '\r'])
        .to_owned()
}

impl Repository {
    fn open(dir: &str, trust: bool, deadline: Instant) -> Result<Self, Failure> {
        match Self::open_as(dir, false, deadline) {
            Err((code, _)) if trust && code != "not_a_repository" => {
                Self::open_as(dir, true, deadline)
            }
            opened => opened,
        }
    }

    fn open_as(dir: &str, foreign: bool, deadline: Instant) -> Result<Self, Failure> {
        let ask = |argument: &str| {
            let output = run(
                dir,
                foreign,
                &["rev-parse", argument],
                &[],
                None,
                usize::MAX,
                deadline,
            )?;
            if output.status == Some(0) {
                return Ok(line(&output.stdout));
            }
            let message = String::from_utf8_lossy(&output.stderr);
            Err(if message.contains("not a git repository") {
                not_a_repository(dir)
            } else {
                git_error(&output)
            })
        };
        let top = ask("--show-toplevel")?;
        let git_dir = PathBuf::from(ask("--absolute-git-dir")?);
        // Why the plain form: on Windows Git opens no index or object folder
        // whose path has the `\\?\` prefix.
        let plain = crate::platform::plugin_runtime_path(Path::new(dir));
        let common = plain.join(ask("--git-common-dir")?);
        let common = std::path::absolute(common).map_err(failure)?;
        if top.is_empty() {
            return Err(not_a_repository(dir));
        }
        let mut repository = Self {
            top,
            git_dir,
            objects: common.join("objects"),
            stores: common.join("herdr").join("changes"),
            prefix: String::new(),
            foreign,
            deadline,
        };
        if foreign {
            let name = common.display().to_string().into_bytes();
            let id = succeeded(repository.git(&["hash-object", "--stdin"], Some(name))?)?;
            repository.prefix = format!("{}-", line(&id));
            repository.stores = crate::config::state_dir().join("changes");
        }
        Ok(repository)
    }

    /// Git with the repository's own config: only for reads that run nothing.
    fn git(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<RawProcessOutput, Failure> {
        run(
            &self.top,
            self.foreign,
            args,
            &[],
            input,
            usize::MAX,
            self.deadline,
        )
    }

    /// The one-line answer, or `None` when Git has none.
    fn ask(&self, args: &[&str]) -> Result<Option<String>, Failure> {
        let output = self.git(args, None)?;
        let answer = line(&output.stdout);
        Ok((output.status == Some(0) && !answer.is_empty()).then_some(answer))
    }

    fn session(&self, store: &str) -> Session<'_> {
        let folder = self.stores.join(format!("{}{store}", self.prefix));
        let index = folder.join(format!("index.{}", crate::tasks::unguessable_name()));
        Session {
            repository: self,
            folder,
            index,
        }
    }

    /// The session to list in: Git compares two trees only from one folder, so
    /// it is the one that holds `base`.
    fn session_with(&self, store: &Store, base: Option<&str>) -> Result<Session<'_>, Failure> {
        if let Some(base) = base {
            for name in store.read() {
                let session = self.session(name);
                if session.folder.is_dir() && session.has_tree(base)? {
                    return Ok(session);
                }
            }
        }
        Ok(self.session(store.write()))
    }

    fn drop_unused_stores(&self) {
        let Ok(entries) = std::fs::read_dir(&self.stores) else {
            return;
        };
        for entry in entries.flatten() {
            let unused = std::fs::metadata(entry.path().join("used"))
                .and_then(|used| used.modified())
                .ok()
                .and_then(|used| SystemTime::now().duration_since(used).ok())
                .is_some_and(|age| age >= Duration::from_secs(KEEP_DAYS * DAY_SECONDS));
            if unused {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.index);
        let mut lock = self.index.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

impl Session<'_> {
    fn prepare(&self) -> Result<(), Failure> {
        let info = self.folder.join("info");
        if let Some(above) = self.repository.stores.parent().and_then(Path::parent) {
            std::fs::create_dir_all(above).map_err(failure)?;
        }
        // Why private: the objects hold what the user's own files hold, but
        // Git makes them readable to all.
        for folder in [
            self.repository.stores.parent(),
            Some(self.repository.stores.as_path()),
            Some(self.folder.as_path()),
        ]
        .into_iter()
        .flatten()
        {
            match crate::platform::create_private_dir(folder) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(failure(error));
                }
                _ => {}
            }
            if self.repository.foreign && !crate::platform::is_own_dir(folder) {
                return Err(failure(format!(
                    "{} is not a folder of this user",
                    folder.display()
                )));
            }
        }
        std::fs::create_dir_all(info).map_err(failure)?;
        self.mark_used()?;
        self.link_objects()?;
        if self.repository.foreign {
            self.prepare_own_git_dir()?;
        }
        self.repository.drop_unused_stores();
        Ok(())
    }

    fn own_git_dir(&self) -> PathBuf {
        self.folder.join("git")
    }

    /// The least Git takes for a repository, plus the format of the objects.
    fn prepare_own_git_dir(&self) -> Result<(), Failure> {
        let own = self.own_git_dir();
        for folder in ["objects", "refs"] {
            std::fs::create_dir_all(own.join(folder)).map_err(failure)?;
        }
        std::fs::write(own.join("HEAD"), "ref: refs/heads/none\n").map_err(failure)?;
        let format = self
            .repository
            .ask(&["rev-parse", "--show-object-format"])?
            .unwrap_or_default();
        let config = if format == "sha256" {
            "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectformat = sha256\n"
        } else {
            "[core]\n\trepositoryformatversion = 0\n"
        };
        std::fs::write(own.join("config"), config).map_err(failure)
    }

    /// Lets Git read the repository's own objects beside the snapshots.
    fn link_objects(&self) -> Result<(), Failure> {
        // Why a file and not the variable: the variable splits paths at `:`.
        let objects = if self.repository.foreign {
            let objects = self.repository.objects.display().to_string();
            if cfg!(windows) {
                objects.replace('\\', "/")
            } else {
                objects
            }
        } else {
            // Why relative: a container can see the same repository elsewhere,
            // and each side would replace the path of the other.
            "../../../objects".to_owned()
        };
        let objects = format!("{objects}\n").into_bytes();
        let alternates = self.folder.join("info").join("alternates");
        // Why not always: a Git that runs now would read a half-written file.
        if std::fs::read(&alternates).is_ok_and(|found| found == objects) {
            return Ok(());
        }
        std::fs::write(alternates, objects).map_err(failure)
    }

    fn mark_used(&self) -> Result<(), Failure> {
        std::fs::write(self.folder.join("used"), b"").map_err(failure)
    }

    fn git(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<RawProcessOutput, Failure> {
        self.git_limited(args, input, usize::MAX)
    }

    fn git_limited(
        &self,
        args: &[&str],
        input: Option<Vec<u8>>,
        stdout_limit: usize,
    ) -> Result<RawProcessOutput, Failure> {
        // Why: Git calls a hook after it writes an index, also a copy of it.
        // Why a missing folder in ours: on Windows anyone can make `/dev/null`.
        let no_hooks = format!("core.hooksPath={}", self.folder.join("no-hooks").display());
        let args = [&["-c", no_hooks.as_str()], args].concat();
        let own = self.own_git_dir();
        let mut env = vec![
            ("GIT_INDEX_FILE", self.index.as_os_str()),
            ("GIT_OBJECT_DIRECTORY", self.folder.as_os_str()),
        ];
        if self.repository.foreign {
            env.extend([
                ("GIT_DIR", own.as_os_str()),
                ("GIT_WORK_TREE", OsStr::new(&self.repository.top)),
            ]);
        }
        run(
            &self.repository.top,
            self.repository.foreign,
            &args,
            &env,
            input,
            stdout_limit,
            self.repository.deadline,
        )
    }

    fn git_ok(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, Failure> {
        succeeded(self.git(args, input)?)
    }

    /// The first `limit` bytes and one more when there are more.
    fn git_first(&self, args: &[&str], limit: usize) -> Result<Vec<u8>, Failure> {
        succeeded(self.git_limited(args, None, limit + 1)?)
    }

    fn has_tree(&self, id: &str) -> Result<bool, Failure> {
        let tree = format!("{id}^{{tree}}");
        Ok(self.git(&["cat-file", "-e", &tree], None)?.status == Some(0))
    }

    /// Writes the work tree as a tree object; also names what was left out.
    fn write_tree(&self) -> Result<(String, Vec<String>), Failure> {
        let index = self.repository.git_dir.join("index");
        // Why the time too: Git compares the content of a file only when the
        // index is not newer, so a new time hides an edit of the same size.
        let modified = std::fs::metadata(&index).and_then(|index| index.modified());
        match modified.and_then(|modified| {
            std::fs::copy(&index, &self.index)?;
            std::fs::File::options()
                .append(true)
                .open(&self.index)?
                .set_modified(modified)
        }) {
            Ok(()) => {}
            // A repository without commits or staged files has no index.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failure(error)),
        }
        self.look_at_every_file()?;
        // Why not `add -u`: it runs `git status` in every submodule, with the
        // submodule's own config.
        let changed = self.git_ok(&["ls-files", "--modified", "--deleted", "-z"], None)?;
        if !changed.is_empty() {
            let update = ["update-index", "--add", "--remove", "-z", "--stdin"];
            self.git_ok(&update, Some(changed))?;
        }
        let untracked = self.git_ok(&["ls-files", "--others", "--exclude-standard", "-z"], None)?;
        let mut kept = Vec::new();
        let mut left_out = Vec::new();
        for name in untracked
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
        {
            let path = Path::new(&self.repository.top).join(path_of(name));
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let readable = metadata.is_symlink()
                || (metadata.len() <= MAX_UNTRACKED_BYTES && std::fs::File::open(&path).is_ok());
            if metadata.is_dir() {
                // A nested repository: its files belong to it.
            } else if readable {
                kept.extend_from_slice(name);
                kept.push(0);
            } else {
                left_out.push(String::from_utf8_lossy(name).into_owned());
            }
        }
        if !kept.is_empty() {
            self.git_ok(&["update-index", "--add", "-z", "--stdin"], Some(kept))?;
        }
        let tree = line(&self.git_ok(&["write-tree"], None)?);
        Ok((tree, left_out))
    }

    /// Clears the marks in our copy of the index that make Git overlook edits.
    fn look_at_every_file(&self) -> Result<(), Failure> {
        let tagged = self.git_ok(&["ls-files", "-v", "-z"], None)?;
        let mut unchanged = Vec::new();
        let mut skipped = Vec::new();
        for entry in tagged.split(|byte| *byte == 0) {
            let [tag, b' ', name @ ..] = entry else {
                continue;
            };
            if tag.is_ascii_lowercase() {
                unchanged.extend_from_slice(name);
                unchanged.push(0);
            }
            // Why not a missing one: a sparse checkout left it out, and it
            // would be listed as deleted.
            if tag.eq_ignore_ascii_case(&b'S')
                && std::fs::symlink_metadata(Path::new(&self.repository.top).join(path_of(name)))
                    .is_ok()
            {
                skipped.extend_from_slice(name);
                skipped.push(0);
            }
        }
        // Why two calls: Git clears only one kind of mark at a time.
        for (clear, names) in [
            ("--no-assume-unchanged", unchanged),
            ("--no-skip-worktree", skipped),
        ] {
            if !names.is_empty() {
                self.git_ok(&["update-index", clear, "-z", "--stdin"], Some(names))?;
            }
        }
        Ok(())
    }

    /// Files in `base` that Git no longer lists but that still exist, as when
    /// an untracked file became ignored.
    fn no_longer_listed(&self, base: &str, now: &str) -> Result<Vec<String>, Failure> {
        let gone = self.git_ok(
            &[
                "diff-tree",
                "-r",
                "-M",
                "--diff-filter=D",
                "--name-only",
                "-z",
                base,
                now,
            ],
            None,
        )?;
        let top = Path::new(&self.repository.top);
        Ok(gone
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .filter(|name| {
                std::fs::symlink_metadata(top.join(path_of(name)))
                    .is_ok_and(|found| !found.is_dir())
            })
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect())
    }

    /// The point to compare with when no snapshot was taken at the start.
    fn committed_base(&self) -> Result<(String, ChangesSince), Failure> {
        let tree_of = |commit: &str| {
            let tree = format!("{commit}^{{tree}}");
            self.repository
                .ask(&["rev-parse", "--verify", "--quiet", &tree])?
                .ok_or_else(|| failure("the base commit has no tree"))
        };
        let commit = |name: &str| {
            let commit = format!("{name}^{{commit}}");
            self.repository
                .ask(&["rev-parse", "--verify", "--quiet", &commit])
        };
        let Some(head) = commit("HEAD")? else {
            let empty = self
                .git_ok(&["mktree"], Some(Vec::new()))
                .map(|id| line(&id))?;
            return Ok((empty, ChangesSince::Head));
        };
        for branch in DEFAULT_BRANCHES {
            let Some(tip) = commit(branch)? else {
                continue;
            };
            return match self.repository.ask(&["merge-base", &head, &tip])? {
                Some(fork) if fork != head => Ok((tree_of(&fork)?, ChangesSince::BranchStart)),
                _ => Ok((tree_of(&head)?, ChangesSince::Head)),
            };
        }
        Ok((tree_of(&head)?, ChangesSince::Head))
    }
}

/// Git prints names as bytes on Unix and as UTF-8 on Windows.
fn path_of(name: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        PathBuf::from(OsStr::from_bytes(name))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(name).into_owned())
    }
}

/// The top directory of the work tree at `dir`, and the Git folder that all
/// work trees of its repository share.
pub(crate) fn work_tree(dir: &str, deadline: Instant) -> Result<(String, String), Failure> {
    let repository = Repository::open(dir, false, deadline)?;
    let common = repository.objects.parent().unwrap_or(&repository.git_dir);
    let common = std::fs::canonicalize(common).unwrap_or_else(|_| common.to_path_buf());
    Ok((repository.top.clone(), common.display().to_string()))
}

pub(crate) fn snapshot(
    dir: &str,
    store: &Store,
    trust: bool,
    deadline: Instant,
) -> Result<Snapshot, Failure> {
    let repository = Repository::open(dir, trust, deadline)?;
    let session = repository.session(store.write());
    session.prepare()?;
    let (tree, _) = session.write_tree()?;
    Ok(Snapshot {
        top: repository.top.clone(),
        tree,
    })
}

pub(crate) fn list(query: &ListQuery<'_>, deadline: Instant) -> Result<Listing, Failure> {
    let repository = Repository::open(query.dir, query.trust_repository, deadline)?;
    let session = repository.session_with(query.store, query.base)?;
    session.prepare()?;
    let (now, mut left_out) = session.write_tree()?;
    let kept = match query.base {
        Some(base) if session.has_tree(base)? => Some(base.to_owned()),
        _ => None,
    };
    let base_lost = query.base.is_some() && kept.is_none();
    let base = match kept {
        Some(base) => (base, ChangesSince::TaskStart),
        None => session.committed_base()?,
    };
    let output = session.git_first(
        &[
            "diff-tree",
            "-r",
            "-M",
            "--raw",
            "--numstat",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            &base.0,
            &now,
        ],
        MAX_LIST_BYTES,
    )?;
    if base.1 == ChangesSince::TaskStart {
        left_out.extend(session.no_longer_listed(&base.0, &now)?);
    }
    Ok(Listing::new(
        repository.top.clone(),
        base,
        now,
        base_lost,
        &output,
        left_out,
    ))
}

pub(crate) fn diff(query: &DiffQuery<'_>, deadline: Instant) -> Result<Diff, Failure> {
    query.validate()?;
    let repository = Repository::open(query.dir, query.trust_repository, deadline)?;
    for store in query.store.read() {
        let session = repository.session(store);
        if !session.folder.is_dir() {
            continue;
        }
        if !session.has_tree(query.now)? || !session.has_tree(query.base)? {
            continue;
        }
        session.mark_used()?;
        let mut args = vec![
            "diff-tree",
            "-p",
            "-r",
            "-M",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            query.base,
            query.now,
            "--",
            query.path,
        ];
        args.extend(query.old_path);
        return Ok(cut_diff(session.git_first(&args, MAX_DIFF_BYTES)?));
    }
    Err(snapshots_gone())
}
