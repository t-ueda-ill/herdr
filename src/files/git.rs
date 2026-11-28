//! Git facts and raw bytes for files on the server's host: which files a
//! work tree changed, how one file differs from `HEAD`, and the bytes of a
//! file that is not text.

use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine as _;

use super::{absolute, failure, Result};
use crate::api::schema::{
    FileDiffParams, FileReadBytesParams, FilesGitStatusParams, GitFileStatus, ResponseResult,
};

/// How long one Git call may take. Why bounded: a huge or locked repository
/// must not hold a filesystem worker.
const GIT_DEADLINE: Duration = Duration::from_secs(10);

/// The diff text a response carries; longer diffs are cut.
pub(crate) const MAX_DIFF_BYTES: usize = 1024 * 1024;

/// The largest file `file.read_bytes` returns.
pub(crate) const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn git(directory: &Path, args: &[&str]) -> Result<crate::noninteractive_process::RawProcessOutput> {
    let mut argv = vec!["-C".to_owned(), directory.display().to_string()];
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    crate::noninteractive_process::run_with_deadline_raw(
        Path::new("git"),
        &argv,
        None,
        Instant::now() + GIT_DEADLINE,
    )
    .map_err(|error| match error {
        crate::noninteractive_process::RunError::NotFound => failure("git is not installed"),
        crate::noninteractive_process::RunError::Timeout => failure("git did not answer in time"),
        crate::noninteractive_process::RunError::Failed { detail, .. } => failure(detail),
    })
}

fn git_ok(directory: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = git(directory, args)?;
    if output.status == Some(0) {
        Ok(output.stdout)
    } else {
        let message = String::from_utf8_lossy(&output.stderr);
        Err(failure(
            message.lines().next().unwrap_or("git failed").trim(),
        ))
    }
}

/// The work tree's top directory containing `directory`.
fn top_level(directory: &Path) -> Result<String> {
    let top = git_ok(directory, &["rev-parse", "--show-toplevel"])?;
    Ok(String::from_utf8_lossy(&top).trim().to_owned())
}

/// Parses `git status --porcelain=v1 -z` output: `XY path`, with a second
/// path after a rename that is the old name and is skipped.
fn parse_status(top: &str, output: &[u8]) -> Vec<GitFileStatus> {
    let mut entries = Vec::new();
    let mut records = output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let code = String::from_utf8_lossy(&record[..2]).into_owned();
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        if code.starts_with('R') || code.starts_with('C') {
            records.next();
        }
        entries.push(GitFileStatus {
            path: format!(
                "{}/{}",
                top.trim_end_matches('/'),
                path.trim_end_matches('/')
            ),
            code,
        });
    }
    entries
}

pub(crate) fn git_status(params: FilesGitStatusParams) -> Result<ResponseResult> {
    let root = absolute(&params.root)?;
    let top = top_level(&root)?;
    let output = git_ok(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    )?;
    Ok(ResponseResult::FilesGitStatus {
        entries: parse_status(&top, &output),
        top,
    })
}

fn cut(mut diff: Vec<u8>) -> (String, bool) {
    let truncated = diff.len() > MAX_DIFF_BYTES;
    if truncated {
        diff.truncate(MAX_DIFF_BYTES);
    }
    (String::from_utf8_lossy(&diff).into_owned(), truncated)
}

pub(crate) fn diff(params: FileDiffParams) -> Result<ResponseResult> {
    let path = absolute(&params.path)?;
    let directory = path
        .parent()
        .ok_or_else(|| failure("a file path is required"))?;
    let name = path
        .file_name()
        .ok_or_else(|| failure("a file path is required"))?
        .to_string_lossy()
        .into_owned();
    let tracked = git(directory, &["ls-files", "--error-unmatch", "--", &name])?.status == Some(0);
    let output = if tracked {
        git_ok(
            directory,
            &["diff", "--no-color", "--no-ext-diff", "HEAD", "--", &name],
        )?
    } else {
        // Why `--no-index` against the null device: a file Git does not
        // track has no `HEAD` side, so it is shown as wholly added. That
        // diff exits 1 when the sides differ, which is the expected case.
        let output = git(
            directory,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-index",
                "--",
                "/dev/null",
                &name,
            ],
        )?;
        if !matches!(output.status, Some(0 | 1)) {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(failure(
                message.lines().next().unwrap_or("git failed").trim(),
            ));
        }
        output.stdout
    };
    let (diff, truncated) = cut(output);
    Ok(ResponseResult::FileDiff {
        path: params.path,
        diff,
        truncated,
    })
}

pub(crate) fn read_bytes(params: FileReadBytesParams) -> Result<ResponseResult> {
    let path = absolute(&params.path)?;
    let metadata = std::fs::metadata(&path).map_err(failure)?;
    if !metadata.is_file() {
        return Err(failure("not a regular file"));
    }
    if metadata.len() > MAX_BYTES {
        return Err((
            "too_large",
            format!("file exceeds the {} MiB limit", MAX_BYTES / (1024 * 1024)),
        ));
    }
    let bytes = std::fs::read(&path).map_err(failure)?;
    Ok(ResponseResult::FileBytes {
        path: params.path,
        size: bytes.len() as u64,
        data: base64::engine::general_purpose::STANDARD.encode(&bytes),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    fn repo() -> tempfile_dir::Dir {
        let dir = tempfile_dir::Dir::new("herdr-files-git");
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?}");
        };
        run(&["init", "-q"]);
        std::fs::write(dir.path().join("tracked.txt"), "one\n").unwrap();
        run(&["add", "tracked.txt"]);
        run(&["commit", "-q", "-m", "first"]);
        dir
    }

    /// A scratch directory removed on drop.
    mod tempfile_dir {
        pub(super) struct Dir(std::path::PathBuf);
        impl Dir {
            pub(super) fn new(prefix: &str) -> Self {
                let path = std::env::temp_dir().join(format!(
                    "{prefix}-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                std::fs::create_dir_all(&path).unwrap();
                // Why canonical: git reports the physical path of the top.
                Self(std::fs::canonicalize(path).unwrap())
            }
            pub(super) fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn git_status_lists_changed_and_untracked_files_with_absolute_paths() {
        let dir = repo();
        std::fs::write(dir.path().join("tracked.txt"), "two\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        let ResponseResult::FilesGitStatus { top, entries } = git_status(FilesGitStatusParams {
            root: dir.path().display().to_string(),
        })
        .unwrap() else {
            panic!("a git status answer");
        };
        assert_eq!(top, dir.path().display().to_string());
        let codes = entries
            .iter()
            .map(|entry| {
                (
                    entry.path.rsplit('/').next().unwrap().to_owned(),
                    entry.code.clone(),
                )
            })
            .collect::<Vec<_>>();
        assert!(
            codes.contains(&("tracked.txt".into(), " M".into())),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("new.txt".into(), "??".into())),
            "{codes:?}"
        );
    }

    #[test]
    fn git_status_outside_a_work_tree_is_an_error() {
        let dir = tempfile_dir::Dir::new("herdr-files-nogit");
        assert!(git_status(FilesGitStatusParams {
            root: dir.path().display().to_string(),
        })
        .is_err());
    }

    #[test]
    fn a_renamed_path_skips_its_old_name() {
        let entries = parse_status("/top", b"R  new.txt\0old.txt\0 M other.txt\0");
        let paths = entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>();
        assert_eq!(paths, ["/top/new.txt", "/top/other.txt"]);
    }

    #[test]
    fn diff_of_a_tracked_file_is_against_head_and_an_untracked_one_is_all_added() {
        let dir = repo();
        let tracked = dir.path().join("tracked.txt");
        std::fs::write(&tracked, "two\n").unwrap();
        let ResponseResult::FileDiff {
            diff, truncated, ..
        } = diff(FileDiffParams {
            path: tracked.display().to_string(),
        })
        .unwrap()
        else {
            panic!("a diff answer");
        };
        assert!(diff.contains("-one") && diff.contains("+two"), "{diff}");
        assert!(!truncated);

        let untracked = dir.path().join("new.txt");
        std::fs::write(&untracked, "fresh\n").unwrap();
        let ResponseResult::FileDiff { diff: added, .. } = super::diff(FileDiffParams {
            path: untracked.display().to_string(),
        })
        .unwrap() else {
            panic!("a diff answer");
        };
        assert!(added.contains("+fresh"), "{added}");
    }

    #[test]
    fn read_bytes_returns_base64_and_refuses_directories() {
        let dir = tempfile_dir::Dir::new("herdr-files-bytes");
        let file = dir.path().join("image.bin");
        std::fs::write(&file, [0u8, 159, 146, 150]).unwrap();
        let ResponseResult::FileBytes { size, data, .. } = read_bytes(FileReadBytesParams {
            path: file.display().to_string(),
        })
        .unwrap() else {
            panic!("a bytes answer");
        };
        assert_eq!(size, 4);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
            [0u8, 159, 146, 150]
        );
        assert!(read_bytes(FileReadBytesParams {
            path: dir.path().display().to_string(),
        })
        .is_err());
    }
}
