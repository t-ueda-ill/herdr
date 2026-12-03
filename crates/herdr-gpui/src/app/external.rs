//! Files opened in a desktop app through a copy, for those no path on this
//! desktop reaches: the copy is fetched with `pane.download.*`, watched,
//! and written back with `pane.upload.*` after each save. A write back over
//! an original that changed since asks first.
use std::path::PathBuf;
use std::time::SystemTime;

use gpui::Context;
use herdr::api::schema::{
    Method, PaneDownloadBeginParams, PaneDownloadCancelParams, PaneDownloadReadParams,
    PaneUploadCancelParams, PaneUploadCollision, PaneUploadFinishParams, ResponseResult,
};

use super::*;
use crate::copies::{self, Version};
use crate::open_with::App as DesktopApp;

/// A file of a space kept on this desktop for an app.
pub(super) struct ExternalCopy {
    pub(super) id: u64,
    /// The machine, and where the file lives: fixed when it was opened, so
    /// a later change of the space's pane does not send it elsewhere.
    link: usize,
    workspace: String,
    host: crate::model::FileHost,
    pub(super) source: String,
    pub(super) local: PathBuf,
    /// The original when the copy last matched it.
    base: Option<Version>,
    /// The copy's modification time when it last matched the original.
    synced: Option<SystemTime>,
    /// Whether saves go back to the original.
    pub(super) writing_back: bool,
    pub(super) state: CopyState,
    /// The app to open once the copy is in place.
    launch: Option<(DesktopApp, Option<usize>)>,
}

pub(super) enum CopyState {
    /// The original's facts were asked for.
    Stat(StatFor),
    /// The original is being fetched into the copy.
    Fetching {
        version: Version,
        transfer: Option<(String, u64, crate::save::TreeSaver)>,
        staging: PathBuf,
    },
    Idle,
    /// The original changed since the copy matched it, and the copy was
    /// saved too: the user chooses.
    Conflict,
    /// The copy is going back.
    Uploading {
        /// The copy's time when the upload read it.
        mtime: Option<SystemTime>,
        /// A side file, under a conflict name, sent instead of the copy.
        side: Option<PathBuf>,
        collision: PaneUploadCollision,
        /// What goes, until the server opens the upload.
        plan: Option<crate::upload::Plan>,
        upload: Option<crate::upload::Upload>,
    },
    Failed(String),
}

#[derive(Clone, Copy)]
pub(super) enum StatFor {
    /// Before opening: fetch unless the copy is current.
    Open,
    /// Before a write back: is the original as the copy last saw it?
    Check,
    /// After a write back: what the original is now.
    Written(Option<SystemTime>),
    /// Fetch the original over the copy, whatever the copy holds.
    Refetch,
}

/// How a conflict is settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Settle {
    /// The copy replaces the changed original.
    Overwrite,
    /// The copy goes beside the original under a conflict name, and write
    /// back stops for it.
    KeepBoth,
    /// The copy's changes are dropped: the original is fetched over it.
    Discard,
}

/// Which step of a copy a request was.
pub(super) enum CopyStep {
    Stat,
    Fetch,
    UploadBegin,
    UploadWrite,
    UploadFinish,
}

impl CopyState {
    pub(super) fn label(&self, writing_back: bool) -> String {
        match self {
            CopyState::Stat(_) => "checking…".into(),
            CopyState::Fetching { .. } => "downloading…".into(),
            CopyState::Idle if writing_back => "saves go back".into(),
            CopyState::Idle => "write back stopped".into(),
            CopyState::Conflict => "changed on both sides".into(),
            CopyState::Uploading { .. } => "writing back…".into(),
            CopyState::Failed(error) => format!("failed: {error}"),
        }
    }
}

impl HerdrApp {
    /// Opens `path` in `app` through a copy on this desktop.
    pub(super) fn open_copy(
        &mut self,
        path: String,
        app: DesktopApp,
        line: Option<usize>,
        origin: FileOrigin,
        cx: &mut Context<Self>,
    ) {
        if !self.supports("pane.download.begin") || !self.supports("pane.upload.begin") {
            self.model.status = "this server cannot send files to open in an app".into();
            cx.notify();
            return;
        }
        let link = origin.machine;
        if let Some(copy) = self
            .copies
            .iter_mut()
            .find(|copy| copy.link == link && copy.host == origin.host && copy.source == path)
        {
            let id = copy.id;
            if matches!(copy.state, CopyState::Idle | CopyState::Failed(_)) {
                copy.launch = Some((app, line));
                copy.state = CopyState::Stat(StatFor::Open);
                self.copy_stat(id);
            } else if copy.local.exists() {
                // Busy writing back or waiting on a choice: the copy as it
                // stands is the user's latest.
                copy.launch = Some((app, line));
                self.launch_copy(id, cx);
            } else {
                copy.launch = Some((app, line));
            }
            return;
        }
        let Some(root) = copies::cache_dir().map(|cache| copies::root(&cache)) else {
            self.model.status = "no cache folder on this desktop to keep a copy in".into();
            return;
        };
        if let Err(error) = copies::prepare(&root) {
            self.model.status = format!("cannot prepare {}: {error}", root.display());
            return;
        }
        let label = self.links[link].label.clone();
        // Why the host's name, not the space: two panes of one space can
        // reach different hosts holding the same path.
        let host = self.links[link].snapshot.as_ref().map_or_else(
            || "host".to_owned(),
            |snapshot| requests::host_name(snapshot, &origin.host),
        );
        let place = [label.as_str(), host.as_str()];
        let local = copies::local_path(&root, &place, &path);
        self.next_copy += 1;
        let id = self.next_copy;
        self.copies.push(ExternalCopy {
            id,
            link,
            workspace: origin.workspace,
            host: origin.host,
            source: path.clone(),
            local,
            base: None,
            synced: None,
            writing_back: true,
            state: CopyState::Stat(StatFor::Open),
            launch: Some((app, line)),
        });
        self.model.status = format!("copying {} to this desktop…", self.shown_path(&path));
        self.copy_stat(id);
        cx.notify();
    }

    fn copy_index(&self, id: u64) -> Option<usize> {
        self.copies.iter().position(|copy| copy.id == id)
    }

    /// Asks for the original's facts.
    fn copy_stat(&mut self, id: u64) {
        let Some(index) = self.copy_index(id) else {
            return;
        };
        let copy = &self.copies[index];
        match requests::stat(&copy.host, &copy.source) {
            Some(method) => self.request_to(copy.link, method, Pending::Copy(id, CopyStep::Stat)),
            None => self.copy_failed(id, "cannot ask about the file".into()),
        }
    }

    pub(super) fn copy_failed(&mut self, id: u64, error: String) {
        let Some(index) = self.copy_index(id) else {
            return;
        };
        let copy = &mut self.copies[index];
        // The fetch's folder, or the folder of a side file; never the
        // copy's own folder.
        let scratch = match &copy.state {
            CopyState::Fetching { staging, .. } => Some(staging.clone()),
            CopyState::Uploading { side, .. } => side
                .as_ref()
                .and_then(|side| side.parent())
                .map(PathBuf::from),
            _ => None,
        };
        if let Some(scratch) = scratch {
            let _ = std::fs::remove_dir_all(scratch);
        }
        copy.launch = None;
        copy.state = CopyState::Failed(error.clone());
        let name = file_name(&copy.source);
        self.model.status = format!("{name}: {error}");
    }

    /// Takes the answer to one step of a copy.
    pub(super) fn copy_answer(
        &mut self,
        id: u64,
        step: CopyStep,
        result: Result<ResponseResult, String>,
        cx: &mut Context<Self>,
    ) {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.cancel_copy_transfer(id);
                self.copy_failed(id, error);
                cx.notify();
                return;
            }
        };
        let outcome = match step {
            CopyStep::Stat => self.copy_stat_answer(id, result, cx),
            CopyStep::Fetch => self.copy_fetch_answer(id, result, cx),
            CopyStep::UploadBegin => self.copy_upload_begin(id, result),
            CopyStep::UploadWrite => self.copy_upload_next(id),
            CopyStep::UploadFinish => self.copy_upload_done(id),
        };
        if let Err(error) = outcome {
            self.cancel_copy_transfer(id);
            self.copy_failed(id, error);
        }
        cx.notify();
    }

    fn copy_stat_answer(
        &mut self,
        id: u64,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let stat = match result {
            ResponseResult::FileStat { stat } => stat,
            ResponseResult::PaneFileStat(status) => status.stat,
            _ => return Err("unexpected answer".into()),
        };
        let now = Version {
            mtime: stat.mtime,
            size: stat.size,
        };
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let CopyState::Stat(purpose) = copy.state else {
            return Ok(());
        };
        let edited = copies::edited(copy.synced, copies::modified(&copy.local));
        match purpose {
            StatFor::Open => {
                let current = copy.base.is_some_and(|base| !base.changed_to(&now));
                if copy.local.exists() && (current || edited) {
                    copy.state = CopyState::Idle;
                    self.launch_copy(id, cx);
                    Ok(())
                } else {
                    self.fetch_copy(id, now)
                }
            }
            StatFor::Check => {
                if copy.base.is_some_and(|base| !base.changed_to(&now)) {
                    self.write_back(id, Settle::Overwrite)
                } else {
                    copy.state = CopyState::Conflict;
                    self.overlay = Some(overlay::Overlay::CopyConflict(id));
                    Ok(())
                }
            }
            StatFor::Refetch => self.fetch_copy(id, now),
            StatFor::Written(mtime) => {
                copy.base = Some(now);
                copy.synced = mtime;
                copy.state = CopyState::Idle;
                self.model.status = format!("wrote {} back", file_name(&copy.source));
                Ok(())
            }
        }
    }

    /// Fetches the original into the copy, through a folder beside it so
    /// the copy is replaced at once and an app never reads half of it.
    fn fetch_copy(&mut self, id: u64, version: Version) -> Result<(), String> {
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let parent = copy
            .local
            .parent()
            .ok_or("the copy has no folder")?
            .to_owned();
        let staging = parent.join(format!(".herdr-fetch-{id}"));
        let _ = std::fs::remove_dir_all(&staging);
        copy.state = CopyState::Fetching {
            version,
            transfer: None,
            staging,
        };
        let begin = PaneDownloadBeginParams {
            pane_id: copy.host.pane().map(str::to_owned),
            paths: vec![copy.source.clone()],
            max_bytes: None,
        };
        let link = copy.link;
        self.request_to(
            link,
            Method::PaneDownloadBegin(begin),
            Pending::Copy(id, CopyStep::Fetch),
        );
        Ok(())
    }

    fn copy_fetch_answer(
        &mut self,
        id: u64,
        result: ResponseResult,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let CopyState::Fetching {
            version,
            transfer,
            staging,
        } = &mut copy.state
        else {
            return Ok(());
        };
        let done = match result {
            ResponseResult::PaneDownloadStarted(started) => {
                let saver = crate::save::TreeSaver::new(staging.clone(), &started.names)
                    .map_err(|error| error.to_string())?;
                *transfer = Some((started.download_id, 0, saver));
                false
            }
            ResponseResult::PaneDownloadChunk(chunk) => {
                let Some((_, seq, saver)) = transfer.as_mut() else {
                    return Ok(());
                };
                *seq = chunk.seq + 1;
                for record in chunk.records {
                    saver.write(record).map_err(|error| error.to_string())?;
                }
                chunk.done
            }
            _ => return Err("unexpected answer".into()),
        };
        if !done {
            if let Some((download_id, seq, _)) = transfer.as_ref() {
                let read = PaneDownloadReadParams {
                    download_id: download_id.clone(),
                    seq: *seq,
                };
                let link = copy.link;
                self.request_to(
                    link,
                    Method::PaneDownloadRead(read),
                    Pending::Copy(id, CopyStep::Fetch),
                );
            }
            return Ok(());
        }
        let saved = transfer
            .take()
            .and_then(|(_, _, saver)| saver.saved.first().cloned())
            .ok_or("nothing came")?;
        let version = *version;
        let staging = staging.clone();
        let placed = std::fs::rename(&saved, &copy.local);
        let _ = std::fs::remove_dir_all(&staging);
        placed.map_err(|error| format!("the copy could not be replaced: {error}"))?;
        copy.base = Some(version);
        copy.synced = copies::modified(&copy.local);
        copy.state = CopyState::Idle;
        self.launch_copy(id, cx);
        Ok(())
    }

    fn launch_copy(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.copy_index(id) else {
            return;
        };
        let copy = &mut self.copies[index];
        let Some((app, line)) = copy.launch.take() else {
            self.model.status = format!("{} is current again", file_name(&copy.source));
            return;
        };
        let file = copy.local.to_string_lossy().into_owned();
        let source = copy.source.clone();
        let origin = FileOrigin {
            machine: copy.link,
            workspace: copy.workspace.clone(),
            host: copy.host.clone(),
        };
        self.launch(source, file, app, line, origin, cx);
    }

    /// Stops a download or upload of a copy on the server.
    fn cancel_copy_transfer(&mut self, id: u64) {
        let Some(index) = self.copy_index(id) else {
            return;
        };
        let copy = &self.copies[index];
        let method = match &copy.state {
            CopyState::Fetching {
                transfer: Some((download_id, _, _)),
                ..
            } => Method::PaneDownloadCancel(PaneDownloadCancelParams {
                download_id: download_id.clone(),
            }),
            CopyState::Uploading {
                upload: Some(upload),
                ..
            } => Method::PaneUploadCancel(PaneUploadCancelParams {
                upload_id: upload.id.clone(),
            }),
            _ => return,
        };
        let link = copy.link;
        self.request_to(link, method, Pending::Ignore);
    }

    /// Starts writing the copy back, settled as `settle`.
    fn write_back(&mut self, id: u64, settle: Settle) -> Result<(), String> {
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let mtime = copies::modified(&copy.local);
        let (destination, name) = split_path(&copy.source).ok_or("the original has no folder")?;
        let (send, side, collision) = match settle {
            Settle::Overwrite => {
                // Why refused: the upload names the file by the copy's name,
                // and one this desktop could not keep would land beside the
                // original instead of over it.
                if copy.local.file_name().and_then(|n| n.to_str()) != Some(name) {
                    return Err(format!("{name} cannot be named so on this desktop"));
                }
                (copy.local.clone(), None, PaneUploadCollision::Replace)
            }
            Settle::KeepBoth => {
                let folder = copy
                    .local
                    .parent()
                    .ok_or("the copy has no folder")?
                    .join(format!(".herdr-side-{id}"));
                std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
                let side = folder.join(copies::conflict_name(name, SystemTime::now()));
                std::fs::copy(&copy.local, &side).map_err(|error| error.to_string())?;
                (side.clone(), Some(side), PaneUploadCollision::Rename)
            }
            Settle::Discard => {
                copy.launch = None;
                copy.state = CopyState::Stat(StatFor::Refetch);
                self.copy_stat(id);
                return Ok(());
            }
        };
        let plan = crate::upload::plan(&[send]).map_err(|error| error.to_string())?;
        let begin = plan.begin(copy.host.pane().map(str::to_owned), destination.to_owned());
        copy.state = CopyState::Uploading {
            mtime,
            side,
            collision,
            plan: Some(plan),
            upload: None,
        };
        let link = copy.link;
        self.request_to(
            link,
            Method::PaneUploadBegin(begin),
            Pending::Copy(id, CopyStep::UploadBegin),
        );
        Ok(())
    }

    fn copy_upload_begin(&mut self, id: u64, result: ResponseResult) -> Result<(), String> {
        let ResponseResult::PaneUploadStarted(started) = result else {
            return Err("unexpected answer".into());
        };
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        if let CopyState::Uploading { upload, plan, .. } = &mut self.copies[index].state {
            let plan = plan.take().ok_or("lost the upload")?;
            *upload = Some(crate::upload::Upload::new(
                plan,
                started.upload_id,
                started.destination,
                started.conflicts,
                started.chunk_bytes,
            ));
        }
        self.copy_upload_next(id)
    }

    fn copy_upload_next(&mut self, id: u64) -> Result<(), String> {
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let CopyState::Uploading {
            upload: Some(upload),
            collision,
            ..
        } = &mut copy.state
        else {
            return Ok(());
        };
        let (method, step) = match upload.next_write().map_err(|error| error.to_string())? {
            Some(write) => (Method::PaneUploadWrite(write), CopyStep::UploadWrite),
            None => (
                Method::PaneUploadFinish(PaneUploadFinishParams {
                    upload_id: upload.id.clone(),
                    collision: *collision,
                }),
                CopyStep::UploadFinish,
            ),
        };
        let link = copy.link;
        self.request_to(link, method, Pending::Copy(id, step));
        Ok(())
    }

    fn copy_upload_done(&mut self, id: u64) -> Result<(), String> {
        let Some(index) = self.copy_index(id) else {
            return Ok(());
        };
        let copy = &mut self.copies[index];
        let CopyState::Uploading { mtime, side, .. } = &copy.state else {
            return Ok(());
        };
        let mtime = *mtime;
        if let Some(side) = side.clone() {
            let _ = std::fs::remove_dir_all(side.parent().unwrap_or(&side));
            copy.writing_back = false;
            copy.state = CopyState::Idle;
            let name = side
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.model.status = format!(
                "kept your version as {name} beside the original; saves of this copy no longer go back"
            );
            self.refresh_files();
            return Ok(());
        }
        copy.state = CopyState::Stat(StatFor::Written(mtime));
        self.copy_stat(id);
        self.refresh_files();
        Ok(())
    }

    /// Looks for saved copies and starts writing them back, one machine's
    /// copies only while that machine is connected.
    pub(super) fn poll_copies(&mut self) {
        let due: Vec<u64> = self
            .copies
            .iter()
            .filter(|copy| {
                copy.writing_back
                    && matches!(copy.state, CopyState::Idle)
                    && self.links[copy.link].snapshot.is_some()
                    && copies::edited(copy.synced, copies::modified(&copy.local))
            })
            .map(|copy| copy.id)
            .collect();
        for id in due {
            if let Some(index) = self.copy_index(id) {
                self.copies[index].state = CopyState::Stat(StatFor::Check);
                self.copy_stat(id);
            }
        }
    }

    /// Settles the conflict the card shows.
    pub(super) fn settle_copy(&mut self, id: u64, settle: Settle, cx: &mut Context<Self>) {
        self.overlay = None;
        let Some(index) = self.copy_index(id) else {
            return;
        };
        if !matches!(self.copies[index].state, CopyState::Conflict) {
            return;
        }
        if let Err(error) = self.write_back(id, settle) {
            self.copy_failed(id, error);
        }
        cx.notify();
    }

    /// Stops or resumes writing a copy back.
    pub(super) fn toggle_write_back(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.copy_index(id) {
            let copy = &mut self.copies[index];
            copy.writing_back = !copy.writing_back;
            if copy.writing_back {
                if let CopyState::Failed(_) = copy.state {
                    copy.state = CopyState::Idle;
                }
            }
        }
        cx.notify();
    }

    /// Deletes a copy from this desktop. A copy with saves not yet back is
    /// kept while it still writes back, so a click cannot lose them.
    pub(super) fn remove_copy(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.copy_index(id) else {
            return;
        };
        let copy = &self.copies[index];
        let unsent = copies::edited(copy.synced, copies::modified(&copy.local));
        if copy.writing_back && unsent {
            self.model.status = format!(
                "{} has saves not written back yet; stop write back first to drop them",
                file_name(&copy.source)
            );
        } else if matches!(
            copy.state,
            CopyState::Stat(_) | CopyState::Fetching { .. } | CopyState::Uploading { .. }
        ) {
            self.model.status = "wait for the copy's transfer to end".into();
        } else {
            let copy = self.copies.remove(index);
            remove_copy(&copy.local);
            if matches!(self.overlay, Some(overlay::Overlay::CopyConflict(shown)) if shown == id) {
                self.overlay = None;
            }
        }
        cx.notify();
    }

    /// Deletes the copies that match their originals, when the window
    /// quits. Why not the others: their saves are not back yet, and the
    /// file on this desktop is then the only place they are.
    pub(super) fn clean_copies(&mut self) {
        for copy in &self.copies {
            let current = matches!(copy.state, CopyState::Idle)
                && !copies::edited(copy.synced, copies::modified(&copy.local));
            if current {
                remove_copy(&copy.local);
            }
        }
    }

    /// The copies, for the list under the files tree.
    pub(super) fn render_copies(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.copies.is_empty() {
            return None;
        }
        let link = |id: (&'static str, u64), label: &'static str| {
            div()
                .id((id.0, id.1 as usize))
                .text_xs()
                .cursor_pointer()
                .text_color(rgb(color::accent()))
                .child(label)
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_2()
                .border_t_1()
                .border_color(rgb(color::border()))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(color::muted()))
                        .child("Open in apps"),
                )
                .children(self.copies.iter().map(|copy| {
                    let id = copy.id;
                    let conflict = matches!(copy.state, CopyState::Conflict);
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgb(color::text()))
                                .child(file_name(&copy.source).to_owned()),
                        )
                        .child(
                            div()
                                .text_color(rgb(color::muted()))
                                .child(copy.state.label(copy.writing_back)),
                        )
                        .when(conflict, |this| {
                            this.child(link(("copy-settle", id), "choose").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.overlay = Some(overlay::Overlay::CopyConflict(id));
                                    cx.notify();
                                },
                            )))
                        })
                        .child(
                            link(
                                ("copy-toggle", id),
                                if copy.writing_back { "stop" } else { "resume" },
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle_write_back(id, cx)),
                            ),
                        )
                        .child(
                            link(("copy-remove", id), "remove").on_click(
                                cx.listener(move |this, _, _, cx| this.remove_copy(id, cx)),
                            ),
                        )
                }))
                .into_any_element(),
        )
    }

    /// The copy a conflict card is about, by name.
    pub(super) fn copy_name(&self, id: u64) -> String {
        self.copy_index(id)
            .map(|index| file_name(&self.copies[index].source).to_owned())
            .unwrap_or_default()
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Deletes a copy and its folder, which holds nothing else. Why
/// `remove_dir`: it refuses a folder that is not empty, so a file an app
/// left beside the copy stays.
fn remove_copy(local: &std::path::Path) {
    let _ = std::fs::remove_file(local);
    if let Some(folder) = local.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}

/// The folder and name of a space's path.
fn split_path(path: &str) -> Option<(&str, &str)> {
    let at = path.rfind(['/', '\\'])?;
    let folder = if at == 0 { &path[..1] } else { &path[..at] };
    Some((folder, &path[at + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_path_into_its_folder_and_name() {
        assert_eq!(split_path("/r/a.csv"), Some(("/r", "a.csv")));
        assert_eq!(split_path("/a.csv"), Some(("/", "a.csv")));
        assert_eq!(split_path(r"C:\r\a.csv"), Some((r"C:\r", "a.csv")));
        assert_eq!(split_path("a.csv"), None);
        assert_eq!(file_name("/r/a.csv"), "a.csv");
    }
}
