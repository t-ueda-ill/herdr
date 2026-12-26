//! `verify.status`: whether the last result still holds for the files as they
//! are now. Nothing is kept up to date for it: the files are compared when
//! somebody asks.

use std::sync::mpsc::Sender;

use super::*;
use crate::api::schema::{ChangesSince, VerifyStanding, VerifyStatus, VerifyStatusParams};
use crate::verify::{Evidence, DEFINITION_PATH};

/// A work tree against what its last run saw.
#[derive(Debug)]
pub(crate) struct Judged {
    pub(super) place: Place,
    pub(super) definition: Definition,
    pub(super) latest: Option<VerifyId>,
    pub(super) current: bool,
    changed_since: Vec<String>,
    changed_since_truncated: bool,
    guards_changed: Vec<String>,
    pub(super) guards_truncated: bool,
    since: ChangesSince,
    /// Something changed since `since`.
    pub(super) changed: bool,
}

/// Compares on a worker. `evidence` is what the runs on this location saw, the
/// newest first.
pub(super) fn judge(site: &VerifySite, evidence: &[Evidence]) -> Result<Judged, Failure> {
    let (place, definition) = find(site)?;
    let mut site = site.clone();
    site.work_tree.dir = place.top.clone();
    let store = Store::view(crate::tasks::unix_ms());
    let start = since_start(&site, &store)?;
    let latest = evidence.iter().find(|seen| seen.top == place.top);
    let mut current = false;
    let mut changed_since = Vec::new();
    let mut changed_since_truncated = false;
    if let Some(seen) = latest {
        if seen.tree != start.now {
            let since = compare(&site, &store, Some(&seen.tree))?;
            current = since.now == seen.tree;
            // Why not after `base_lost`: the list is against another point.
            if !current && !since.base_lost {
                changed_since_truncated = since.truncated;
                changed_since = since.files.into_iter().map(|file| file.path).collect();
            }
        } else {
            current = true;
        }
        // Why also the file itself: Git may ignore it, and then no snapshot
        // shows that it changed.
        if seen.definition != definition.sha256 {
            current = false;
            if !changed_since.iter().any(|path| path == DEFINITION_PATH) {
                changed_since.push(DEFINITION_PATH.to_owned());
            }
        }
    }
    Ok(Judged {
        guards_changed: definition.guarded(&start.files),
        guards_truncated: start.truncated
            || start.base_lost
            || start
                .not_compared
                .iter()
                .any(|path| definition.is_guard(path)),
        changed: !start.files.is_empty(),
        since: start.since,
        latest: latest.map(|seen| seen.id),
        current,
        changed_since,
        changed_since_truncated,
        place,
        definition,
    })
}

impl App {
    pub(super) fn start_verify_status(
        &mut self,
        id: String,
        params: VerifyStatusParams,
        respond_to: Sender<String>,
    ) {
        let site = match self.verify_site(params.task_id, params.pane_id) {
            Ok((_, site)) => site,
            Err((code, message)) => {
                let _ = respond_to.send(encode_error(id, code, message));
                return;
            }
        };
        let Some(permit) = self.try_acquire_directory_slot(&id, &respond_to) else {
            return;
        };
        let evidence = self.verify.table.evidence(&site.location.id);
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named_with(
            "herdr-verify-status",
            (id, respond_to, permit),
            move |(request, respond_to, _permit)| {
                let judged = judge(&site, &evidence).map(Box::new);
                let _ = event_tx.blocking_send(crate::events::AppEvent::Verify(Box::new(
                    VerifyEvent::Judged {
                        request,
                        respond_to,
                        site: Box::new(site),
                        judged,
                    },
                )));
            },
        );
        if let Err(((id, respond_to, _), err)) = spawned {
            tracing::warn!(err = %err, "failed to spawn verify thread");
            let _ = respond_to.send(encode_error(
                id,
                "verify_failed",
                format!("could not start: {err}"),
            ));
        }
    }

    pub(super) fn verify_status_response(
        &self,
        id: String,
        judged: Result<Box<Judged>, Failure>,
    ) -> String {
        let judged = match judged {
            Ok(judged) => *judged,
            Err((code, message)) => return encode_error(id, code, message),
        };
        let run = judged.latest.and_then(|run| self.verify.table.get(run));
        let verify = run.map(|run| {
            self.verify
                .table
                .info(run, self.verify_pane(&run.asked), false)
        });
        let standing = match &verify {
            None => VerifyStanding::None,
            Some(_) if judged.current => VerifyStanding::Current,
            Some(_) => VerifyStanding::Outdated,
        };
        encode_success(
            id,
            ResponseResult::VerifyStatus {
                status: VerifyStatus {
                    standing,
                    verify,
                    changed_since: judged.changed_since,
                    changed_since_truncated: judged.changed_since_truncated,
                    guards_changed: judged.guards_changed,
                    guards_truncated: judged.guards_truncated,
                    guards_since: judged.since,
                },
            },
        )
    }
}
