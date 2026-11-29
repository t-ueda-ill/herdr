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

/// A name in `dir` that is not taken: `name`, then `name (1).ext`, ...
pub fn free_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !dir.join(candidate).exists())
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
            saved: Vec::new(),
        })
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
        let kind = record
            .entry
            .as_ref()
            .map(|entry| entry.kind)
            .unwrap_or(PaneUploadEntryKind::File);
        match kind {
            PaneUploadEntryKind::Directory => {
                std::fs::create_dir_all(&target)?;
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
        if record.offset == 0
            || self
                .open
                .as_ref()
                .is_none_or(|(path, _)| *path != record.path)
        {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(record.offset == 0)
                .open(&target)?;
            self.open = Some((record.path.clone(), file));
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
