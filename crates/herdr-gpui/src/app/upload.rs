//! Files dropped on the files layer, sent through `pane.upload.*`.

use super::*;

impl HerdrApp {
    /// Whether an upload runs, waits for the server to start it, or waits
    /// for a choice about names already there. Why the wait counts: a
    /// second upload started then would take the first one's answers.
    pub(super) fn upload_busy(&self) -> bool {
        self.upload.is_some()
            || self.upload_collision.is_some()
            || self.links.iter().any(|link| {
                link.pending
                    .values()
                    .any(|pending| matches!(pending, Pending::UploadBegin(_)))
            })
    }

    /// Sends files dropped on the files layer into `destination`, through
    /// the space's pane when its files are not on the server's host.
    pub(super) fn start_upload(&mut self, paths: &[std::path::PathBuf], destination: String) {
        if self.upload_busy() {
            self.model.status = "an upload is still running".into();
            return;
        }
        if !self.supports("pane.upload.begin") {
            self.model.status = "this server cannot receive files".into();
            return;
        }
        let plan = match crate::upload::plan(paths) {
            Ok(plan) => plan,
            Err(error) => {
                self.model.status = format!("cannot upload: {error}");
                return;
            }
        };
        let pane_id = self
            .model
            .files
            .workspace_id
            .as_deref()
            .and_then(|workspace| {
                self.model
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| requests::off_host_pane(snapshot, workspace))
            });
        self.model.status = format!(
            "uploading {} to {}",
            plan.names.join(", "),
            self.shown_path(&destination)
        );
        let begin = plan.begin(pane_id, destination);
        self.request(
            Method::PaneUploadBegin(begin),
            Pending::UploadBegin(Box::new(plan)),
        );
    }

    /// Sends the next write, or publishes once every write is sent. Waits
    /// while names already in the folder have no answer yet.
    pub(super) fn continue_upload(&mut self) {
        let Some(collision) = self.upload_collision else {
            return;
        };
        let Some(upload) = self.upload.as_mut() else {
            return;
        };
        match upload.next_write() {
            Ok(Some(write)) => {
                if upload.total_bytes() > 0 {
                    self.model.status = format!(
                        "uploading {}%",
                        upload.sent_bytes * 100 / upload.total_bytes()
                    );
                }
                self.request(Method::PaneUploadWrite(write), Pending::UploadWrite);
            }
            Ok(None) => {
                let finish = PaneUploadFinishParams {
                    upload_id: upload.id.clone(),
                    collision,
                };
                self.request(Method::PaneUploadFinish(finish), Pending::UploadFinish);
            }
            Err(error) => self.cancel_upload(format!("upload stopped: {error}")),
        }
    }

    /// Answers the question about names already in the folder.
    pub(super) fn choose_upload_collision(&mut self, collision: Option<PaneUploadCollision>) {
        match collision {
            Some(collision) => {
                self.upload_collision = Some(collision);
                self.continue_upload();
            }
            None => self.cancel_upload("upload cancelled".into()),
        }
    }

    /// Drops the running upload, telling the server so it removes what it
    /// staged.
    pub(super) fn cancel_upload(&mut self, status: String) {
        self.upload_collision = None;
        if let Some(upload) = self.upload.take() {
            self.request(
                Method::PaneUploadCancel(PaneUploadCancelParams {
                    upload_id: upload.id,
                }),
                Pending::Ignore,
            );
        }
        self.model.status = status;
    }
}
