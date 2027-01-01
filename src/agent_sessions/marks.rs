//! What the user marked about sessions, stored at `agent-sessions.json`
//! beside Herdr's session. It holds titles, and nothing else that was said.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::SessionAgent;

const FILE_VERSION: u32 = 1;
/// Well past the age of the sessions that are read.
const DISMISSED_KEPT_MS: u64 = 60 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SessionKey {
    pub(crate) location: String,
    pub(crate) agent: SessionAgent,
    pub(crate) id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) favorite: bool,
    /// When the session was last active as the user hid that it stopped.
    pub(crate) dismissed_at: Option<u64>,
    /// For a favorite whose record is gone.
    pub(crate) title: String,
    pub(crate) last_active_ms: u64,
}

pub(crate) type Marks = BTreeMap<SessionKey, Mark>;

#[derive(Serialize, Deserialize)]
struct StoredMark {
    agent: String,
    session_id: String,
    location: String,
    #[serde(default)]
    favorite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dismissed_at: Option<u64>,
    title: String,
    last_active_at: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    sessions: Vec<StoredMark>,
}

fn to_file(marks: &Marks) -> StoredFile {
    StoredFile {
        version: FILE_VERSION,
        sessions: marks
            .iter()
            .map(|(key, mark)| StoredMark {
                agent: key.agent.label().to_owned(),
                session_id: key.id.clone(),
                location: key.location.clone(),
                favorite: mark.favorite,
                dismissed_at: mark.dismissed_at,
                title: mark.title.clone(),
                last_active_at: mark.last_active_ms,
            })
            .collect(),
    }
}

fn from_file(file: StoredFile) -> Marks {
    file.sessions
        .into_iter()
        .filter_map(|stored| {
            let key = SessionKey {
                location: stored.location,
                agent: SessionAgent::parse(&stored.agent)?,
                id: stored.session_id,
            };
            let mark = Mark {
                favorite: stored.favorite,
                dismissed_at: stored.dismissed_at,
                title: stored.title,
                last_active_ms: stored.last_active_at,
            };
            Some((key, mark))
        })
        .collect()
}

/// The error tells why the file must stay as it is.
fn load(path: &Path) -> Result<Marks, String> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Marks::new()),
        Err(err) => return Err(err.to_string()),
    };
    let file: StoredFile = serde_json::from_str(&content).map_err(|err| err.to_string())?;
    if file.version > FILE_VERSION {
        return Err("the file is from a newer herdr".into());
    }
    Ok(from_file(file))
}

/// The marks, shared with the workers that save them.
#[derive(Debug, Clone)]
pub(crate) struct MarkStore {
    marks: Arc<Mutex<Marks>>,
    /// Held while the file is written, so the last change is written last.
    /// Apart from `marks`, so a slow disk never holds the app.
    writing: Arc<Mutex<()>>,
    /// Err: marks cannot be kept, and why.
    path: Result<Option<PathBuf>, String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MarkStore {
    pub(crate) fn open(persist: bool) -> Self {
        if persist {
            Self::open_at(crate::session::data_dir().join("agent-sessions.json"))
        } else {
            Self::with(Marks::new(), Ok(None))
        }
    }

    fn with(marks: Marks, path: Result<Option<PathBuf>, String>) -> Self {
        Self {
            marks: Arc::new(Mutex::new(marks)),
            writing: Arc::default(),
            path,
        }
    }

    pub(super) fn open_at(path: PathBuf) -> Self {
        match load(&path) {
            Ok(marks) => Self::with(marks, Ok(Some(path))),
            Err(reason) => {
                tracing::warn!(path = %path.display(), %reason, "session marks will not be saved");
                let reason = format!("cannot use {}: {reason}", path.display());
                Self::with(Marks::new(), Err(reason))
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Marks {
        lock(&self.marks).clone()
    }

    /// Changes one mark and saves. Runs on a worker. Nothing changes when the
    /// file cannot be written.
    pub(crate) fn change(
        &self,
        key: &SessionKey,
        now_ms: u64,
        change: impl FnOnce(&mut Mark),
    ) -> Result<(), String> {
        let path = self.path.as_ref().map_err(Clone::clone)?;
        let _writing = lock(&self.writing);
        let mut marks = self.snapshot();
        change(marks.entry(key.clone()).or_default());
        marks.retain(|_, mark| {
            mark.favorite
                || mark
                    .dismissed_at
                    .is_some_and(|at| now_ms.saturating_sub(at) < DISMISSED_KEPT_MS)
        });
        if let Some(path) = path {
            crate::persist::tasks::save_private_json(path, &to_file(&marks))
                .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        }
        *lock(&self.marks) = marks;
        Ok(())
    }
}
