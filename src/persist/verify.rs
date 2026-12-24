//! Check runs and allowed commands, stored at `verify.json` beside the
//! session. One thread writes, so a slow disk never holds the app.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use tracing::warn;

use crate::verify::{VerifyTable, VERIFY_FILE_VERSION};

fn verify_path() -> PathBuf {
    crate::session::data_dir().join("verify.json")
}

#[derive(Debug)]
struct Writer {
    /// The newest table that is not written yet.
    latest: Arc<Mutex<Option<VerifyTable>>>,
    wake: SyncSender<()>,
    thread: JoinHandle<()>,
}

#[derive(Debug)]
pub(crate) struct VerifyStore {
    /// None: nothing is kept, or the file belongs to a newer herdr.
    path: Option<PathBuf>,
    writer: Option<Writer>,
    closed: bool,
}

impl VerifyStore {
    pub(crate) fn open(persist: bool) -> (VerifyTable, Self) {
        if persist {
            Self::open_at(verify_path())
        } else {
            (VerifyTable::default(), Self::at(None))
        }
    }

    fn at(path: Option<PathBuf>) -> Self {
        Self {
            path,
            writer: None,
            closed: false,
        }
    }

    fn open_at(path: PathBuf) -> (VerifyTable, Self) {
        match load(&path) {
            Ok(table) => (table, Self::at(Some(path))),
            Err(reason) => {
                warn!(path = %path.display(), %reason, "check runs will not be saved");
                (VerifyTable::default(), Self::at(None))
            }
        }
    }

    pub(crate) fn save(&mut self, table: &VerifyTable) {
        let Some(path) = self.path.clone().filter(|_| !self.closed) else {
            return;
        };
        if self.writer.is_none() {
            let latest = Arc::new(Mutex::new(None::<VerifyTable>));
            let pending = latest.clone();
            let (wake, woken) = sync_channel::<()>(1);
            let thread = crate::thread_spawn::spawn_named("herdr-verify-save", move || {
                while woken.recv().is_ok() {
                    let table = pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    let Some(table) = table else { continue };
                    if let Err(err) = super::tasks::save_private_json(&path, &table) {
                        warn!(err = %err, "failed to save the check runs");
                    }
                }
            });
            match thread {
                Ok(thread) => {
                    self.writer = Some(Writer {
                        latest,
                        wake,
                        thread,
                    })
                }
                Err(err) => {
                    warn!(err = %err, "failed to spawn the check run writer");
                    return;
                }
            }
        }
        if let Some(writer) = &self.writer {
            *writer.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(table.clone());
            // Why a full channel is fine: the wake in it comes after this table.
            let _ = writer.wake.try_send(());
        }
    }

    /// Waits until the last save is on disk and takes no more.
    pub(crate) fn close(&mut self) {
        self.closed = true;
        if let Some(Writer { wake, thread, .. }) = self.writer.take() {
            drop(wake);
            let _ = thread.join();
        }
    }

    #[cfg(unix)]
    pub(crate) fn reopen(&mut self) {
        self.closed = false;
    }
}

/// The error tells why the file must stay as it is.
fn load(path: &Path) -> Result<VerifyTable, String> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(VerifyTable::default()),
        Err(err) => return Err(err.to_string()),
    };
    let version = serde_json::from_str::<serde_json::Value>(&content)
        .ok()
        .and_then(|value| value.get("version")?.as_u64());
    if version.is_some_and(|version| version > u64::from(VERIFY_FILE_VERSION)) {
        return Err("the file is from a newer herdr".into());
    }
    Ok(serde_json::from_str(&content).unwrap_or_else(|err| {
        warn!(path = %path.display(), err = %err, "failed to parse the check runs, ignoring");
        VerifyTable::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::Location;
    use crate::verify::{Asked, Begun, Definition, Place};

    fn scratch() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "herdr-verify-file-{}",
                crate::tasks::unguessable_name()
            ))
            .join("verify.json")
    }

    fn with_one_run() -> VerifyTable {
        let mut table = VerifyTable::default();
        let begun = table.begin(
            Asked::default(),
            Place {
                location: Location::new(None, None),
                top: "/work/api".into(),
                git_dir: "/work/api/.git".into(),
            },
            Definition::parse(b"[[check]]\nname = \"a\"\nrun = \"true\"\n").unwrap(),
            1,
        );
        assert!(matches!(begun, Begun::Waiting(_)));
        table
    }

    #[test]
    fn the_last_saved_runs_load_back() {
        let path = scratch();
        let (table, mut store) = VerifyStore::open_at(path.clone());
        store.save(&table);
        store.save(&with_one_run());
        store.close();

        let (loaded, _) = VerifyStore::open_at(path.clone());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        assert_eq!(loaded, with_one_run());
    }

    #[test]
    fn a_file_from_a_newer_herdr_is_kept() {
        let path = scratch();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"version":99}"#).unwrap();

        let (_, mut store) = VerifyStore::open_at(path.clone());
        store.save(&with_one_run());
        store.close();
        let kept = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        assert_eq!(kept, r#"{"version":99}"#);
    }
}
