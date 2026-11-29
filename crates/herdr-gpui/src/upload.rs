//! Files dropped on the window, sent to a folder of the space through
//! `pane.upload.*`: what to send, and each write in order.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use herdr::api::schema::{
    PaneUploadBeginParams, PaneUploadEntryHeader, PaneUploadEntryKind, PaneUploadWriteParams,
};

/// The most top-level names one upload may carry, as the server allows.
const MAX_NAMES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `/`-separated, starting with one of the top-level names.
    pub path: String,
    pub local: PathBuf,
    pub kind: PaneUploadEntryKind,
    pub mode: u32,
    pub mtime: Option<i64>,
    pub size: u64,
    pub link_target: Option<String>,
}

/// Everything one drop sends, parents before their children.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub names: Vec<String>,
    pub entries: Vec<Entry>,
    pub bytes: u64,
}

impl Plan {
    pub fn begin(&self, pane_id: Option<String>, destination: String) -> PaneUploadBeginParams {
        PaneUploadBeginParams {
            pane_id,
            terminal_id: None,
            destination: Some(destination),
            names: self.names.clone(),
            entries: self.entries.len() as u64,
            bytes: self.bytes,
        }
    }
}

#[cfg(unix)]
fn mode_of(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    metadata.permissions().mode() & 0o777
}

/// Why fixed bits off Unix: Windows has no permission bits to carry, and
/// these are what a new file and folder get on the usual Unix target.
#[cfg(not(unix))]
fn mode_of(metadata: &std::fs::Metadata) -> u32 {
    if metadata.is_dir() {
        0o755
    } else {
        0o644
    }
}

fn mtime_of(metadata: &std::fs::Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let seconds = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    i64::try_from(seconds).ok()
}

fn walk(local: &Path, path: String, plan: &mut Plan) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(local)?;
    let file_type = metadata.file_type();
    let mut entry = Entry {
        path: path.clone(),
        local: local.to_path_buf(),
        kind: PaneUploadEntryKind::File,
        mode: mode_of(&metadata),
        mtime: mtime_of(&metadata),
        size: 0,
        link_target: None,
    };
    if file_type.is_symlink() {
        entry.kind = PaneUploadEntryKind::Symlink;
        entry.link_target = Some(std::fs::read_link(local)?.to_string_lossy().into_owned());
        plan.entries.push(entry);
    } else if file_type.is_dir() {
        entry.kind = PaneUploadEntryKind::Directory;
        plan.entries.push(entry);
        let mut children = std::fs::read_dir(local)?
            .map(|child| child.map(|child| child.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        children.sort();
        for name in children {
            let child = local.join(&name);
            walk(&child, format!("{path}/{}", name.to_string_lossy()), plan)?;
        }
    } else if file_type.is_file() {
        entry.size = metadata.len();
        plan.bytes += entry.size;
        plan.entries.push(entry);
    } else {
        return Err(io::Error::other(format!(
            "{} is not a file, folder or link",
            local.display()
        )));
    }
    Ok(())
}

/// What dropping `paths` sends: each path under its own name.
pub fn plan(paths: &[PathBuf]) -> io::Result<Plan> {
    if paths.is_empty() || paths.len() > MAX_NAMES {
        return Err(io::Error::other(format!(
            "drop between 1 and {MAX_NAMES} items"
        )));
    }
    let mut plan = Plan::default();
    for local in paths {
        let name = local
            .file_name()
            .ok_or_else(|| io::Error::other(format!("{} has no name", local.display())))?
            .to_string_lossy()
            .into_owned();
        if plan.names.contains(&name) {
            return Err(io::Error::other(format!(
                "two dropped items are both named {name}"
            )));
        }
        plan.names.push(name.clone());
        walk(local, name, &mut plan)?;
    }
    Ok(plan)
}

/// An upload the server accepted, handing out its writes one at a time.
pub struct Upload {
    pub id: String,
    pub destination: String,
    pub conflicts: Vec<String>,
    plan: Plan,
    chunk: u64,
    index: usize,
    offset: u64,
    pub sent_bytes: u64,
}

impl Upload {
    pub fn new(
        plan: Plan,
        id: String,
        destination: String,
        conflicts: Vec<String>,
        chunk: u64,
    ) -> Self {
        Self {
            id,
            destination,
            conflicts,
            plan,
            chunk: chunk.max(1),
            index: 0,
            offset: 0,
            sent_bytes: 0,
        }
    }

    pub fn total_bytes(&self) -> u64 {
        self.plan.bytes
    }

    /// The next write, reading the file chunk it carries; `None` once every
    /// entry is sent.
    pub fn next_write(&mut self) -> io::Result<Option<PaneUploadWriteParams>> {
        let Some(entry) = self.plan.entries.get(self.index) else {
            return Ok(None);
        };
        let header = (self.offset == 0).then(|| PaneUploadEntryHeader {
            kind: entry.kind,
            mode: entry.mode,
            mtime: entry.mtime,
            size: (entry.kind == PaneUploadEntryKind::File).then_some(entry.size),
            link_target: entry.link_target.clone(),
        });
        let mut data = Vec::new();
        if entry.kind == PaneUploadEntryKind::File {
            let want = self.chunk.min(entry.size - self.offset);
            let mut file = File::open(&entry.local)?;
            file.seek(SeekFrom::Start(self.offset))?;
            file.take(want).read_to_end(&mut data)?;
            if (data.len() as u64) < want {
                return Err(io::Error::other(format!(
                    "{} got shorter while it was sent",
                    entry.local.display()
                )));
            }
        }
        let offset = self.offset;
        self.offset += data.len() as u64;
        self.sent_bytes += data.len() as u64;
        let last = entry.kind != PaneUploadEntryKind::File || self.offset >= entry.size;
        let path = entry.path.clone();
        if last {
            self.index += 1;
            self.offset = 0;
        }
        use base64::Engine as _;
        Ok(Some(PaneUploadWriteParams {
            upload_id: self.id.clone(),
            path,
            entry: header,
            offset,
            data: base64::engine::general_purpose::STANDARD.encode(&data),
            last,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "herdr-gpui-upload-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn decode(data: &str) -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap()
    }

    #[test]
    fn a_folder_is_sent_before_its_files_in_name_order() {
        let scratch = Scratch::new("tree");
        let folder = scratch.0.join("docs");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("b.txt"), "bb").unwrap();
        std::fs::write(folder.join("a.txt"), "a").unwrap();
        std::fs::write(folder.join("sub/c.txt"), "ccc").unwrap();
        let loose = scratch.0.join("note.md");
        std::fs::write(&loose, "n").unwrap();

        let plan = plan(&[folder, loose]).unwrap();
        assert_eq!(plan.names, ["docs", "note.md"]);
        let paths = plan
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            [
                "docs",
                "docs/a.txt",
                "docs/b.txt",
                "docs/sub",
                "docs/sub/c.txt",
                "note.md"
            ]
        );
        assert_eq!(plan.bytes, 7);
        let begin = plan.begin(Some("p1".into()), "/dest".into());
        assert_eq!((begin.entries, begin.bytes), (6, 7));
        assert_eq!(begin.destination.as_deref(), Some("/dest"));
    }

    #[test]
    fn two_dropped_items_with_one_name_are_refused() {
        let scratch = Scratch::new("dup");
        std::fs::create_dir_all(scratch.0.join("x")).unwrap();
        std::fs::create_dir_all(scratch.0.join("y")).unwrap();
        std::fs::write(scratch.0.join("x/same.txt"), "1").unwrap();
        std::fs::write(scratch.0.join("y/same.txt"), "2").unwrap();
        let error =
            plan(&[scratch.0.join("x/same.txt"), scratch.0.join("y/same.txt")]).unwrap_err();
        assert!(error.to_string().contains("same.txt"), "{error}");
        assert!(plan(&[]).is_err());
    }

    #[test]
    fn a_file_is_cut_into_chunks_and_only_the_first_carries_the_header() {
        let scratch = Scratch::new("chunks");
        let file = scratch.0.join("data.bin");
        std::fs::write(&file, b"abcdefg").unwrap();
        let mut upload = Upload::new(plan(&[file]).unwrap(), "u1".into(), "/d".into(), vec![], 3);

        let first = upload.next_write().unwrap().unwrap();
        assert_eq!(first.upload_id, "u1");
        assert_eq!(first.path, "data.bin");
        assert_eq!(first.offset, 0);
        assert_eq!(decode(&first.data), b"abc");
        assert!(!first.last);
        let header = first.entry.expect("the first chunk names the entry");
        assert_eq!(header.kind, PaneUploadEntryKind::File);
        assert_eq!(header.size, Some(7));

        let second = upload.next_write().unwrap().unwrap();
        assert_eq!((second.offset, second.entry.is_none()), (3, true));
        let third = upload.next_write().unwrap().unwrap();
        assert_eq!(decode(&third.data), b"g");
        assert!(third.last);
        assert!(upload.next_write().unwrap().is_none());
        assert_eq!(upload.sent_bytes, upload.total_bytes());
    }

    #[test]
    fn an_empty_file_and_a_folder_are_one_last_write_each() {
        let scratch = Scratch::new("empty");
        let folder = scratch.0.join("box");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("empty"), b"").unwrap();
        let mut upload = Upload::new(plan(&[folder]).unwrap(), "u".into(), "/d".into(), vec![], 4);
        let folder_write = upload.next_write().unwrap().unwrap();
        assert!(folder_write.last);
        assert_eq!(
            folder_write.entry.map(|header| (header.kind, header.size)),
            Some((PaneUploadEntryKind::Directory, None))
        );
        let empty = upload.next_write().unwrap().unwrap();
        assert!(empty.last && empty.data.is_empty());
        assert!(upload.next_write().unwrap().is_none());
    }

    #[test]
    fn a_file_that_shrinks_while_sent_is_an_error() {
        let scratch = Scratch::new("shrink");
        let file = scratch.0.join("log");
        std::fs::write(&file, b"123456").unwrap();
        let mut upload = Upload::new(
            plan(std::slice::from_ref(&file)).unwrap(),
            "u".into(),
            "/d".into(),
            vec![],
            4,
        );
        upload.next_write().unwrap();
        std::fs::write(&file, b"12").unwrap();
        assert!(upload.next_write().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_sent_as_the_link_and_not_followed() {
        let scratch = Scratch::new("link");
        let link = scratch.0.join("latest");
        std::os::unix::fs::symlink("target-file", &link).unwrap();
        let plan = plan(&[link]).unwrap();
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].kind, PaneUploadEntryKind::Symlink);
        assert_eq!(plan.entries[0].link_target.as_deref(), Some("target-file"));
    }
}
