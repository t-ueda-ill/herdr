//! Updating this window and the machines it shows: the periodic look at
//! the release manifest, the swap and restart, and `herdr update` run
//! where a server lives.

use super::overlay::{update_failure, Overlay, ServerUpdate, ServerUpdateRun};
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
        log::info!(
            "update checks {}",
            if self_update::checks_enabled(
                self.settings.update_check,
                self_update::manifest_override().is_some()
            ) {
                "on"
            } else {
                "off"
            }
        );
        if !self_update::checks_enabled(
            self.settings.update_check,
            self_update::manifest_override().is_some(),
        ) {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            self_update::remove_old(&exe);
            let _ = std::fs::remove_dir_all(self_update::staging_dir(&exe));
        }
        cx.spawn_in(window, async move |this, cx| loop {
            let found = cx.background_spawn(async { self_update::check() }).await;
            if this
                .update(cx, |this, cx| this.on_update_found(found, cx))
                .is_err()
            {
                break;
            }
            cx.background_executor()
                .timer(self_update::CHECK_INTERVAL)
                .await;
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

    /// Fetches the offered release, puts it in place of this program and
    /// starts it.
    pub(super) fn apply_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.update.release().cloned() else {
            return;
        };
        self.update = UpdateState::Downloading(release.version.clone());
        cx.notify();
        let fetch = release.clone();
        let installing = cx.background_spawn(async move {
            let exe = std::env::current_exe()
                .map_err(|error| format!("cannot find this program: {error}"))?;
            let staging = self_update::staging_dir(&exe);
            let new = self_update::download(&fetch, &staging)?;
            self_update::swap_exe(&exe, &new)?;
            let _ = std::fs::remove_dir_all(&staging);
            Ok::<_, String>(exe)
        });
        cx.spawn_in(window, async move |this, cx| {
            let installed = installing.await;
            let _ = this.update(cx, |this, cx| match installed {
                Ok(exe) => {
                    this.settings.update_notes = Some(crate::settings::UpdateNotes {
                        version: release.version.to_string(),
                        body: release.notes.clone(),
                    });
                    this.save_settings();
                    match self_update::relaunch(&exe) {
                        Ok(()) => cx.quit(),
                        Err(message) => {
                            this.update = UpdateState::Failed {
                                version: release.version.clone(),
                                message,
                            };
                            cx.notify();
                        }
                    }
                }
                Err(message) => {
                    this.update = UpdateState::Failed {
                        version: release.version.clone(),
                        message,
                    };
                    this.overlay = Some(Overlay::ClientUpdate);
                    cx.notify();
                }
            });
        })
        .detach();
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
    /// reconnects to it.
    pub(super) fn run_server_update(
        &mut self,
        machine: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_server_update_run(machine, ServerUpdateRun::Running);
        let mut command = self.links[machine].target.update_command();
        let running = cx.background_spawn(async move {
            match command.output() {
                Ok(output) if output.status.success() => Ok(()),
                Ok(output) => Err(update_failure(&output.stdout, &output.stderr)),
                Err(error) => Err(format!("could not run herdr update: {error}")),
            }
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = running.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let updated = result.is_ok();
                this.set_server_update_run(machine, ServerUpdateRun::Done(result));
                if updated {
                    this.reconnect_now(machine, window, cx);
                }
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
