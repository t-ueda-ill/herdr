//! Updating this window and the machines it shows: the periodic look at
//! the release manifest, the swap and restart, and `herdr update` run
//! where a server lives.

use super::overlay::{
    server_update_outcome, update_failure, Overlay, ServerUpdate, ServerUpdateRun,
};
use super::*;
use crate::self_update::{self, UpdateState};
use herdr::update_manifest::{ClientRelease, Version};

impl HerdrApp {
    /// Looks for a newer herdr-gpui now and every half hour after, and
    /// shows the notes of an update this run installed.
    pub(super) fn start_update_checks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = Version::current().to_string();
        if self.overlay.is_none() {
            self.overlay = overlay::update_notes_card(
                self.settings.update_notes.as_ref(),
                &current,
                &self.settings.seen_release_notes,
            );
        }
        if let Ok(exe) = std::env::current_exe() {
            self_update::remove_old(&exe);
            self_update::remove_stale_staging(&exe, std::time::SystemTime::now());
        }
        let named_manifest = self_update::manifest_override().is_some();
        if !self_update::checks_enabled(true, named_manifest) {
            log::info!("update checks off in this build");
            return;
        }
        // Why one loop whatever the setting: turning the setting on or off
        // takes effect at the next tick without restarting the window.
        cx.spawn_in(window, async move |this, cx| loop {
            let Ok(enabled) = this.read_with(cx, |this, _| {
                self_update::checks_enabled(this.settings.update_check, named_manifest)
            }) else {
                break;
            };
            if enabled {
                let found = cx.background_spawn(async { self_update::check() }).await;
                if this
                    .update(cx, |this, cx| this.on_update_found(found, cx))
                    .is_err()
                {
                    break;
                }
            }
            cx.background_executor()
                .timer(self_update::CHECK_INTERVAL)
                .await;
        })
        .detach();
    }

    /// Looks for a newer herdr-gpui once, now; for the setting turned on.
    pub(super) fn check_for_update_now(&mut self, cx: &mut Context<Self>) {
        if !self_update::checks_enabled(
            self.settings.update_check,
            self_update::manifest_override().is_some(),
        ) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { self_update::check() }).await;
            let _ = this.update(cx, |this, cx| this.on_update_found(found, cx));
        })
        .detach();
    }

    fn on_update_found(
        &mut self,
        found: Result<Option<ClientRelease>, String>,
        cx: &mut Context<Self>,
    ) {
        // Why checked here too: the setting can be turned off while the
        // loop started at launch keeps running.
        if !self.settings.update_check {
            return;
        }
        let release = match found {
            Ok(release) => {
                log::info!(
                    "update check: {}",
                    release
                        .as_ref()
                        .map_or_else(|| "up to date".to_owned(), |r| r.version.to_string())
                );
                release
            }
            Err(error) => {
                log::warn!("update check failed: {error}");
                return;
            }
        };
        self.update = self
            .update
            .found(release, self.settings.skipped_update.as_deref());
        if self.update.release().is_some() && self.overlay.is_none() {
            self.overlay = Some(Overlay::ClientUpdate);
        }
        cx.notify();
    }

    /// "Later": the version is not offered again; a newer one is.
    pub(super) fn put_off_update(&mut self) {
        if let Some(release) = self.update.release() {
            self.settings.skipped_update = Some(release.version.to_string());
            self.update = UpdateState::Idle;
            self.save_settings();
        }
    }

    /// Why the window must not restart now, if it must not.
    fn restart_blocker(&self) -> Option<&'static str> {
        let downloading = self.saving.is_some()
            || self.links.iter().any(|link| {
                link.pending
                    .values()
                    .any(|pending| matches!(pending, Pending::SaveStream))
            });
        self_update::restart_blocker(
            self.model.documents.iter().any(|document| document.dirty()),
            self.upload_busy() || downloading,
        )
    }

    fn update_failed(&mut self, version: Version, message: String) {
        self.update = UpdateState::Failed { version, message };
        self.overlay = Some(Overlay::ClientUpdate);
    }

    /// Fetches the offered release, puts it in place of this program and
    /// starts it.
    pub(super) fn apply_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.update.release().cloned() else {
            return;
        };
        if let Some(blocker) = self.restart_blocker() {
            self.update_failed(release.version, blocker.into());
            cx.notify();
            return;
        }
        self.update = UpdateState::Downloading(release.version.clone());
        cx.notify();
        let fetch = release.clone();
        let downloading = cx.background_spawn(async move {
            let exe = std::env::current_exe()
                .map_err(|error| format!("cannot find this program: {error}"))?;
            let staging = self_update::staging_dir(&exe, std::process::id());
            let new = self_update::download(&fetch, &staging).inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&staging);
            })?;
            Ok::<_, String>((exe, staging, new))
        });
        cx.spawn_in(window, async move |this, cx| {
            let downloaded = downloading.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(message) = downloaded.and_then(|(exe, staging, new)| {
                    let installed = this.install(&release, &exe, &new, cx);
                    let _ = std::fs::remove_dir_all(&staging);
                    installed
                }) {
                    this.update_failed(release.version.clone(), message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Swaps in the downloaded program and restarts into it, unless work
    /// begun during the download would be lost; puts the old program back
    /// when the new one does not start.
    fn install(
        &mut self,
        release: &ClientRelease,
        exe: &std::path::Path,
        new: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(blocker) = self.restart_blocker() {
            return Err(blocker.into());
        }
        self_update::swap_exe(exe, new)?;
        // Why saved before the start: the new run reads the notes as it
        // opens.
        self.settings.update_notes = Some(crate::settings::UpdateNotes {
            version: release.version.to_string(),
            body: release.notes.clone(),
        });
        self.save_settings();
        if let Err(message) = self_update::relaunch(exe) {
            self.settings.update_notes = None;
            self.save_settings();
            return Err(match self_update::restore_exe(exe) {
                Ok(()) => message,
                Err(rollback) => format!("{message}; {rollback}"),
            });
        }
        cx.quit();
        Ok(())
    }

    /// Opens the card offering to update `machine`'s herdr, unless another
    /// card is open. Why `asked`: a failed connection offers it by itself
    /// on every retry, so once put off only the user's click brings it back.
    pub(super) fn offer_server_update(&mut self, machine: usize, reason: String, asked: bool) {
        if self.overlay.is_some() || (!asked && self.declined_server_updates.contains(&machine)) {
            return;
        }
        self.overlay = Some(Overlay::ServerUpdate(ServerUpdate {
            machine,
            reason,
            run: ServerUpdateRun::NotStarted,
        }));
    }

    /// Runs `herdr update --handoff` where `machine`'s server runs, then
    /// checks with a fresh connection that the server changed.
    pub(super) fn run_server_update(
        &mut self,
        machine: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_server_update_run(machine, ServerUpdateRun::Running);
        let link = &self.links[machine];
        // Why taken now: a reconnect during the update would report the
        // new server's version.
        let before = link.server_version.clone();
        let target = link.target.clone();
        let session = link.session.clone();
        let mut command = target.update_command();
        let size = {
            let (cols, rows) = self.terminal.read(cx).grid().unwrap_or((100, 30));
            herdr::protocol::ClientSurfaceSize { cols, rows }
        };
        let cell_px = self.terminal.read(cx).cell_px();
        let running = cx.background_spawn(async move {
            match command.output() {
                Ok(output) if output.status.success() => {
                    let after = crate::connection::server_version(&target, &session, size, cell_px);
                    server_update_outcome(
                        before.as_deref(),
                        after.as_deref().map_err(String::as_str),
                    )
                }
                Ok(output) => Err(update_failure(&output.stdout, &output.stderr)),
                Err(error) => Err(format!("could not run herdr update: {error}")),
            }
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = running.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_server_update_run(machine, ServerUpdateRun::Done(result));
                this.reconnect_now(machine, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_server_update_run(&mut self, machine: usize, run: ServerUpdateRun) {
        if let Some(Overlay::ServerUpdate(update)) = self.overlay.as_mut() {
            if update.machine == machine {
                update.run = run;
            }
        }
    }
}
