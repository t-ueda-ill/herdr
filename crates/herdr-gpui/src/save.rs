//! Files and folders of a space saved on this machine, from the records
//! `pane.download.*` streams.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use herdr::api::schema::{PaneDownloadRecord, PaneUploadEntryKind};

/// This machine's downloads folder.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    }?;
    Some(Path::new(&home).join("Downloads"))
}

/// Whether anything sits at `path`, a link included. Why not `exists`: it
/// follows a link, and a dangling one would count as free.
fn taken(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// A name in `dir` that is not taken: `name`, then `name (1).ext`, ...
pub fn free_name(dir: &Path, name: &str) -> String {
    if !taken(&dir.join(name)) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !taken(&dir.join(candidate)))
        .unwrap_or_else(|| name.to_owned())
}

/// Characters that split or redirect a name on this machine. Why not on
/// every platform: a Linux file may be called `a:b.log` and saves safely
/// here, while on Windows a backslash climbs out and a colon names a drive
/// or stream.
const SEPARATORS: &[char] = if cfg!(windows) {
    &['/', '\\', ':']
} else {
    &['/']
};

/// Whether `name` is one plain file name on this machine.
fn plain_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    !name.contains(SEPARATORS)
        && matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(_)), None)
        )
}

/// Writes a download's records under `dir`, its top-level names renamed
/// where the folder already holds them.
pub struct TreeSaver {
    dir: PathBuf,
    /// (name the server sends, name written here).
    names: Vec<(String, String)>,
    open: Option<(String, File)>,
    /// Top-level folders this saver created, so only those are written into.
    claimed: Vec<PathBuf>,
    pub saved: Vec<PathBuf>,
}

impl TreeSaver {
    pub fn new(dir: PathBuf, names: &[String]) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let mut taken = Vec::<String>::new();
        let mut mapped = Vec::new();
        for name in names {
            if !plain_name(name) {
                return Err(io::Error::other(format!("unsafe name {name}")));
            }
            let mut local = free_name(&dir, name);
            while taken.contains(&local) {
                local = format!("{local}_");
            }
            taken.push(local.clone());
            mapped.push((name.clone(), local));
        }
        Ok(Self {
            dir,
            names: mapped,
            open: None,
            claimed: Vec::new(),
            saved: Vec::new(),
        })
    }

    /// Creates a top-level folder the first time it is needed. Why
    /// exclusively: whatever took the name since it was chosen, a link
    /// included, is refused instead of written into.
    fn claim(&mut self, top: &Path) -> io::Result<()> {
        if !self.claimed.iter().any(|claimed| claimed == top) {
            std::fs::create_dir(top)?;
            self.claimed.push(top.to_owned());
        }
        Ok(())
    }

    /// Where a record's path lands, refusing any that would leave `dir`.
    fn local_path(&self, path: &str) -> io::Result<PathBuf> {
        let mut parts = path.split('/');
        let first = parts.next().unwrap_or_default();
        let (_, local) = self
            .names
            .iter()
            .find(|(sent, _)| sent == first)
            .ok_or_else(|| io::Error::other(format!("unexpected path {path}")))?;
        let mut target = self.dir.join(local);
        for part in parts {
            if !plain_name(part) {
                return Err(io::Error::other(format!("unsafe path {path}")));
            }
            target.push(part);
        }
        if !target.starts_with(&self.dir) {
            return Err(io::Error::other(format!("unsafe path {path}")));
        }
        Ok(target)
    }

    pub fn write(&mut self, record: PaneDownloadRecord) -> io::Result<()> {
        let target = self.local_path(&record.path)?;
        let nested = record.path.contains('/');
        // `local_path` accepted the first part, so its folder is the top.
        let top = target
            .ancestors()
            .find(|ancestor| ancestor.parent() == Some(self.dir.as_path()))
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target.clone());
        let kind = record
            .entry
            .as_ref()
            .map(|entry| entry.kind)
            .unwrap_or(PaneUploadEntryKind::File);
        match kind {
            PaneUploadEntryKind::Directory => {
                self.claim(&top)?;
                if nested {
                    std::fs::create_dir_all(&target)?;
                }
                self.note(&record.path, target);
                return Ok(());
            }
            PaneUploadEntryKind::Symlink => {
                // Why skipped: a link from another machine may point
                // anywhere on this one.
                return Ok(());
            }
            PaneUploadEntryKind::File | PaneUploadEntryKind::Unknown => {}
        }
        if record.offset == 0 {
            if nested {
                self.claim(&top)?;
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            // Why create_new: a file or link that took the name since it was
            // chosen is refused rather than overwritten or followed.
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            self.open = Some((record.path.clone(), file));
        } else if self
            .open
            .as_ref()
            .is_none_or(|(path, _)| *path != record.path)
        {
            return Err(io::Error::other(format!(
                "{} continued without its start",
                record.path
            )));
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(&record.data)
            .map_err(io::Error::other)?;
        if let Some((_, file)) = self.open.as_mut() {
            file.seek(SeekFrom::Start(record.offset))?;
            file.write_all(&data)?;
        }
        if record.last {
            self.open = None;
            self.note(&record.path, target);
        }
        Ok(())
    }

    fn note(&mut self, path: &str, target: PathBuf) {
        if !path.contains('/') {
            self.saved.push(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::api::schema::PaneUploadEntryHeader;

    fn record(
        path: &str,
        kind: Option<PaneUploadEntryKind>,
        offset: u64,
        data: &[u8],
        last: bool,
    ) -> PaneDownloadRecord {
        PaneDownloadRecord {
            path: path.into(),
            entry: kind.map(|kind| PaneUploadEntryHeader {
                kind,
                mode: 0o644,
                mtime: None,
                size: Some(data.len() as u64),
                link_target: None,
            }),
            offset,
            data: base64::engine::general_purpose::STANDARD.encode(data),
            last,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("herdr-gpui-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_folder_and_its_files_land_under_a_free_name() {
        let dir = scratch("tree");
        std::fs::create_dir_all(dir.join("site")).unwrap();
        let mut saver = TreeSaver::new(dir.clone(), &["site".into()]).unwrap();
        saver
            .write(record(
                "site",
                Some(PaneUploadEntryKind::Directory),
                0,
                b"",
                true,
            ))
            .unwrap();
        saver
            .write(record(
                "site/a.txt",
                Some(PaneUploadEntryKind::File),
                0,
                b"hel",
                false,
            ))
            .unwrap();
        saver
            .write(record("site/a.txt", None, 3, b"lo", true))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("site (1)/a.txt")).unwrap(),
            "hello"
        );
        assert_eq!(saver.saved, [dir.join("site (1)")]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paths_that_would_leave_the_folder_are_refused() {
        let dir = scratch("escape");
        let mut saver = TreeSaver::new(dir.clone(), &["x".into()]).unwrap();
        assert!(saver
            .write(record(
                "x/../../evil",
                Some(PaneUploadEntryKind::File),
                0,
                b"!",
                true
            ))
            .is_err());
        assert!(saver
            .write(record(
                "other/file",
                Some(PaneUploadEntryKind::File),
                0,
                b"!",
                true
            ))
            .is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn top_level_names_that_are_not_a_single_plain_name_are_refused() {
        let dir = scratch("top");
        for name in ["..", ".", "", "a/b", "../evil", "/etc"] {
            assert!(
                TreeSaver::new(dir.clone(), &[name.into()]).is_err(),
                "{name:?} must be refused"
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_backslash_or_colon_is_refused_only_where_it_splits_a_path() {
        let dir = scratch("child");
        let mut saver = TreeSaver::new(dir.clone(), &["x".into()]).unwrap();
        for path in ["x/..\\evil", "x/c:evil"] {
            let written = saver.write(record(path, Some(PaneUploadEntryKind::File), 0, b"!", true));
            assert_eq!(written.is_err(), cfg!(windows), "{path:?}");
        }
        assert_eq!(
            TreeSaver::new(dir.clone(), &["a:b.log".into()]).is_err(),
            cfg!(windows)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_counts_as_taken_and_is_never_written_through() {
        let dir = scratch("link");
        std::fs::create_dir_all(&dir).unwrap();
        let outside = dir.with_extension("outside");
        let _ = std::fs::remove_file(&outside);
        std::os::unix::fs::symlink(&outside, dir.join("note.txt")).unwrap();
        assert_eq!(free_name(&dir, "note.txt"), "note (1).txt");
        let mut saver = TreeSaver::new(dir.clone(), &["note.txt".into()]).unwrap();
        saver
            .write(record(
                "note.txt",
                Some(PaneUploadEntryKind::File),
                0,
                b"x",
                true,
            ))
            .unwrap();
        assert!(!outside.exists(), "nothing is written through the link");
        assert_eq!(std::fs::read(dir.join("note (1).txt")).unwrap(), b"x");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_appears_under_the_reserved_name_is_not_overwritten() {
        let dir = scratch("race");
        let mut saver = TreeSaver::new(dir.clone(), &["a.txt".into()]).unwrap();
        std::fs::write(dir.join("a.txt"), b"theirs").unwrap();
        assert!(saver
            .write(record(
                "a.txt",
                Some(PaneUploadEntryKind::File),
                0,
                b"ours",
                true
            ))
            .is_err());
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"theirs");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_taken_file_name_gets_a_number_before_its_extension() {
        let dir = scratch("names");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("report.pdf"), b"").unwrap();
        std::fs::write(dir.join("report (1).pdf"), b"").unwrap();
        assert_eq!(free_name(&dir, "report.pdf"), "report (2).pdf");
        assert_eq!(free_name(&dir, "notes"), "notes");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
