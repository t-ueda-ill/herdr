//! What an agent changed: the work tree now against a snapshot of it taken
//! when the agent was asked. A snapshot is a Git tree written from a copy of
//! the index into a folder of its own, so the user's index, objects and refs
//! stay as they are. Everything here blocks on processes: call it on a worker.

pub(crate) mod host;
pub(crate) mod off_host;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::api::schema::{ChangedFile, ChangedFileStatus, ChangesSince};

/// API error code and message.
pub(crate) type Failure = (&'static str, String);

/// The longest a snapshot at a task's start may take. Why drop a later one:
/// the agent may have edited files by then, and those edits would go missing
/// from the change list without a trace.
pub(crate) const BASE_DEADLINE: Duration = Duration::from_secs(3);

/// Why a limit: every untracked file is copied into the snapshot, and one
/// forgotten dump would cost seconds and its whole size on disk.
pub(crate) const MAX_UNTRACKED_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_FILES: usize = 5_000;
pub(crate) const MAX_NOT_COMPARED: usize = 100;
pub(crate) const MAX_DIFF_BYTES: usize = 1024 * 1024;
/// Bytes of `git diff-tree` output kept for one list.
const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;
/// Snapshots no request used for this long are deleted.
pub(crate) const KEEP_DAYS: u64 = 14;

const DAY_SECONDS: u64 = 24 * 60 * 60;

/// The remote default branch first: a local `main` can lag behind it.
const DEFAULT_BRANCHES: [&str; 5] = [
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

/// The work tree at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) top: String,
    pub(crate) tree: String,
}

/// The work tree as a task found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskBase {
    Pending,
    Recorded { top: String, tree: String },
    Missing { reason: String },
}

/// The folder a snapshot's objects go into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Store(Vec<String>);

impl Store {
    pub(crate) fn task(task: crate::tasks::TaskId) -> Self {
        Self(vec![task.public()])
    }

    /// Why a folder per day: a pane has no end after which its snapshots
    /// could go. Older ones are read as long as they are kept.
    pub(crate) fn view(unix_ms: u64) -> Self {
        let day = unix_ms / 1000 / DAY_SECONDS;
        Self(
            (0..=KEEP_DAYS)
                .map(|age| format!("view_{}", day.saturating_sub(age)))
                .collect(),
        )
    }

    fn write(&self) -> &str {
        &self.0[0]
    }

    fn read(&self) -> &[String] {
        &self.0
    }
}

pub(crate) struct ListQuery<'a> {
    /// A directory in the work tree.
    pub(crate) dir: &'a str,
    pub(crate) store: &'a Store,
    pub(crate) base: Option<&'a str>,
    pub(crate) trust_repository: bool,
}

pub(crate) struct DiffQuery<'a> {
    pub(crate) dir: &'a str,
    pub(crate) store: &'a Store,
    pub(crate) base: &'a str,
    pub(crate) now: &'a str,
    pub(crate) path: &'a str,
    pub(crate) old_path: Option<&'a str>,
    pub(crate) trust_repository: bool,
}

impl DiffQuery<'_> {
    /// Refuses ids Git could read as an option or a revision expression.
    pub(crate) fn validate(&self) -> Result<(), Failure> {
        for id in [self.base, self.now] {
            if !is_object_id(id) {
                return Err((
                    "invalid_params",
                    "base and now must come from changes.list".into(),
                ));
            }
        }
        for path in std::iter::once(self.path).chain(self.old_path) {
            if path.is_empty() || path.contains('\0') {
                return Err(("invalid_params", "a file path is required".into()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) top: String,
    pub(crate) base: String,
    pub(crate) now: String,
    pub(crate) since: ChangesSince,
    /// The asked-for base is no longer stored, so `base` is another point.
    pub(crate) base_lost: bool,
    pub(crate) files: Vec<ChangedFile>,
    pub(crate) not_compared: Vec<String>,
    pub(crate) truncated: bool,
}

impl Listing {
    /// `left_out` names files that exist but are not in the current snapshot.
    fn new(
        top: String,
        (base, since): (String, ChangesSince),
        now: String,
        base_lost: bool,
        output: &[u8],
        left_out: Vec<String>,
    ) -> Self {
        let parsed = parse_files(output);
        let mut files = parsed.files;
        // Why: one that grew past the limit or became ignored is in the base
        // only, and would be listed as deleted.
        files.retain(|file| {
            file.status != ChangedFileStatus::Deleted || !left_out.contains(&file.path)
        });
        let mut not_compared = left_out;
        not_compared.extend(parsed.unnameable);
        not_compared.sort();
        not_compared.dedup();
        let truncated =
            parsed.cut || files.len() > MAX_FILES || not_compared.len() > MAX_NOT_COMPARED;
        files.truncate(MAX_FILES);
        not_compared.truncate(MAX_NOT_COMPARED);
        Self {
            top,
            base,
            now,
            since,
            base_lost,
            files,
            not_compared,
            truncated,
        }
    }
}

pub(crate) struct Diff {
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn snapshots_gone() -> Failure {
    (
        "changes_expired",
        "these snapshots are no longer stored; run changes.list again".into(),
    )
}

fn not_a_repository(dir: &str) -> Failure {
    (
        "not_a_repository",
        format!("not in a Git work tree: {dir:?}"),
    )
}

fn cut_diff(mut bytes: Vec<u8>) -> Diff {
    let truncated = bytes.len() > MAX_DIFF_BYTES;
    bytes.truncate(MAX_DIFF_BYTES);
    Diff {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        truncated,
    }
}

struct Parsed {
    files: Vec<ChangedFile>,
    /// Files whose name is not UTF-8, so no request could name them.
    unnameable: Vec<String>,
    cut: bool,
}

/// Reads `git diff-tree --raw --numstat -z`: first a `:… STATUS` record per
/// file, then its line counts. A cut end loses the last files or counts only.
fn parse_files(output: &[u8]) -> Parsed {
    let name = |token: &[u8]| std::str::from_utf8(token).map(str::to_owned);
    // Without a final NUL the last token is a cut name.
    let whole = output
        .iter()
        .rposition(|byte| *byte == 0)
        .map_or(&[][..], |end| &output[..end]);
    let cut = whole.len() + 1 < output.len();
    let mut tokens = whole.split(|byte| *byte == 0).peekable();
    let mut files = Vec::new();
    let mut unnameable = Vec::new();
    let mut index = HashMap::new();
    while let Some(record) = tokens.next_if(|token| token.starts_with(b":")) {
        let letter = record
            .rsplit(|byte| *byte == b' ')
            .next()
            .and_then(|status| status.first());
        let Some(first) = tokens.next() else { break };
        let (old_path, path) = if matches!(letter, Some(b'R' | b'C')) {
            let Some(second) = tokens.next() else { break };
            (Some(first), second)
        } else {
            (None, first)
        };
        let (Ok(old_path), Ok(path)) = (old_path.map(name).transpose(), name(path)) else {
            // Why the old name too: a request can name it, and nothing else tells
            // that the file is gone.
            let names = old_path.into_iter().chain([path]);
            unnameable.extend(names.map(|name| String::from_utf8_lossy(name).into_owned()));
            continue;
        };
        index.insert(path.clone(), files.len());
        files.push(ChangedFile {
            path,
            old_path,
            status: match letter {
                Some(b'A') => ChangedFileStatus::Added,
                Some(b'M') => ChangedFileStatus::Modified,
                Some(b'D') => ChangedFileStatus::Deleted,
                Some(b'R') => ChangedFileStatus::Renamed,
                Some(b'T') => ChangedFileStatus::TypeChanged,
                _ => ChangedFileStatus::Unknown,
            },
            added: None,
            deleted: None,
            binary: false,
        });
    }
    while let Some(record) = tokens.next() {
        let mut fields = record.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(deleted), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            // A rename: the old name, then the new one.
            tokens.next();
            let Some(path) = tokens.next() else { break };
            path
        } else {
            path
        };
        let Some(file) = name(path)
            .ok()
            .and_then(|path| index.get(&path))
            .and_then(|position: &usize| files.get_mut(*position))
        else {
            continue;
        };
        let count = |field: &[u8]| std::str::from_utf8(field).ok()?.parse().ok();
        file.added = count(added);
        file.deleted = count(deleted);
        file.binary = added == b"-";
    }
    Parsed {
        files,
        unnameable,
        cut,
    }
}
