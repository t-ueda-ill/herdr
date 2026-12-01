//! Cards over the window: the server's announcements and release notes,
//! agent integrations, and the list of every action and its key.

use super::*;
use crate::self_update::UpdateState;
use herdr::api::schema::{IntegrationInfo, IntegrationState, IntegrationTarget};

/// A card shown over the window until it is closed.
#[derive(Clone, Debug)]
pub(super) enum Overlay {
    /// A product announcement or release notes, dismissed on the server.
    Notice {
        title: String,
        body: String,
        dismiss: Dismiss,
    },
    /// Agent integrations; `None` while the list is read.
    Integrations(Option<Vec<IntegrationInfo>>),
    /// Every action with its key.
    Help,
    /// A newer herdr-gpui; what it shows follows `HerdrApp::update`.
    ClientUpdate,
    /// A machine whose herdr has a newer release or does not match this
    /// window.
    ServerUpdate(ServerUpdate),
}

/// The card offering to update one machine's herdr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServerUpdate {
    pub(super) machine: usize,
    pub(super) reason: String,
}

/// Each machine's server update, kept apart from the card so that closing
/// the card does not lose a run still going. Why by target: the update is
/// for the whole machine, whichever session a link shows.
#[derive(Debug, Default)]
pub(super) struct ServerUpdateJobs(
    HashMap<crate::connection::Target, ServerUpdateRun>,
    std::collections::HashSet<crate::connection::Target>,
    HashMap<crate::connection::Target, std::time::Instant>,
);

/// How long the links of a machine wait for its update before they connect
/// anyway. Why a limit: `herdr update` itself is not cut off, since stopping
/// it while it installs is worse, and a stalled ssh would keep it going.
pub(super) const SERVER_UPDATE_HOLD: std::time::Duration = std::time::Duration::from_secs(15 * 60);

impl ServerUpdateJobs {
    pub(super) fn run(&self, target: &crate::connection::Target) -> ServerUpdateRun {
        self.0
            .get(target)
            .cloned()
            .unwrap_or(ServerUpdateRun::NotStarted)
    }

    pub(super) fn any_running(&self) -> bool {
        self.0.values().any(|run| *run == ServerUpdateRun::Running)
    }

    /// Marks `target`'s update running from `now`; false while one already
    /// runs.
    pub(super) fn start(
        &mut self,
        target: &crate::connection::Target,
        now: std::time::Instant,
    ) -> bool {
        if self.run(target) == ServerUpdateRun::Running {
            return false;
        }
        self.0.insert(target.clone(), ServerUpdateRun::Running);
        self.2.insert(target.clone(), now);
        true
    }

    /// Whether links to `target` must not connect at `now`. Why: the bridge
    /// starts a server when none listens, which would hide a failed handoff.
    pub(super) fn holds_connections(
        &self,
        target: &crate::connection::Target,
        now: std::time::Instant,
    ) -> bool {
        self.run(target) == ServerUpdateRun::Running
            && self
                .2
                .get(target)
                .is_some_and(|started| now.saturating_duration_since(*started) < SERVER_UPDATE_HOLD)
    }

    /// Records how `target`'s update ended at `now`. Why a success past the
    /// hold is not one: the links had reconnected by then, and a bridge may
    /// have started the very server the check then saw.
    pub(super) fn finish(
        &mut self,
        target: &crate::connection::Target,
        result: Result<(), String>,
        now: std::time::Instant,
    ) {
        let outlasted = self
            .2
            .get(target)
            .is_some_and(|started| now.saturating_duration_since(*started) >= SERVER_UPDATE_HOLD);
        let result = match result {
            Ok(()) if outlasted => Err(format!(
                "The update took over {} minutes, and this window reconnected meanwhile, so it cannot tell whether the handoff worked. Run herdr status server on that machine to check.",
                SERVER_UPDATE_HOLD.as_secs() / 60
            )),
            result => result,
        };
        self.0.insert(target.clone(), ServerUpdateRun::Done(result));
    }

    /// Stops `target`'s update from opening by itself again. Why by target:
    /// the other sessions on that machine would offer the same update.
    pub(super) fn decline(&mut self, target: &crate::connection::Target) {
        self.1.insert(target.clone());
    }

    pub(super) fn declined(&self, target: &crate::connection::Target) -> bool {
        self.1.contains(target)
    }

    /// Forgets a finished run once its card is closed, so the update is
    /// offered afresh; a run still going stays. Why not when the card opens:
    /// a run that ended while its card was closed has not been seen yet.
    pub(super) fn acknowledge(&mut self, target: &crate::connection::Target) {
        if self.run(target) != ServerUpdateRun::Running {
            self.0.remove(target);
        }
    }
}

/// The command that updates a herdr installed by a package manager, which
/// refuses `herdr update`; None for herdr's own install or when unknown.
/// Why it is only shown: the command comes from the server.
pub(super) fn managed_update_command(install_command: Option<&str>) -> Option<String> {
    install_command
        .filter(|command| *command != "herdr update")
        .map(str::to_owned)
}

/// The note beside the machine's name: a newer release, or a server that
/// turned the window away and so sent no snapshot to read it from.
pub(super) fn server_update_note(
    update_available: Option<&str>,
    incompatible: bool,
) -> Option<String> {
    if incompatible {
        return Some("herdr update needed".into());
    }
    update_available.map(|version| format!("herdr {version} available"))
}

/// How the update of a machine's herdr went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ServerUpdateRun {
    NotStarted,
    Running,
    Done(Result<(), String>),
}

/// How a server update ended, judged from the server's status after it:
/// `before` is the version the server ran before, if known. Why not the
/// exit status: `herdr update` succeeds without touching the running server
/// when the installed herdr is already current.
pub(super) fn server_update_outcome(
    before: Option<&str>,
    after: Result<&crate::connection::RunningServer, &str>,
    session: &str,
) -> Result<(), String> {
    let switch = format!(
        "Run herdr --session {} server live-handoff on that machine to switch to the installed herdr.",
        crate::connection::shell_word(session)
    );
    let after = after.map_err(|error| {
        format!("herdr was updated, but the server could not be checked: {error}")
    })?;
    let changed = before.map(|before| before != after.version);
    match (after.outdated, changed) {
        (Some(true), _) | (None, Some(false)) => Err(format!(
            "The server still runs herdr {}. {switch}",
            after.version
        )),
        (Some(false), _) | (None, Some(true)) => Ok(()),
        (None, None) => Err(format!(
            "herdr was updated, but the server did not say whether it runs the installed herdr. {switch}"
        )),
    }
}

/// The machine's update from each session's outcome. Why every session:
/// `herdr update --handoff` hands off each server on the machine, and one
/// can fail while another succeeds.
pub(super) fn server_update_outcomes(
    outcomes: Vec<(String, Result<(), String>)>,
) -> Result<(), String> {
    let several = outcomes.len() > 1;
    let failures: Vec<String> = outcomes
        .into_iter()
        .filter_map(|(session, outcome)| {
            let error = outcome.err()?;
            Some(if several {
                format!("{session}: {error}")
            } else {
                error
            })
        })
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Why a finished `herdr update` failed: its last line on stderr, or on
/// stdout when stderr says nothing.
pub(super) fn update_failure(stdout: &[u8], stderr: &[u8]) -> String {
    let last = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(str::to_owned)
    };
    last(stderr)
        .or_else(|| last(stdout))
        .unwrap_or_else(|| "herdr update failed".into())
}

/// The card to open once another closes: an update found while that card
/// was open, which would otherwise wait for the next check.
pub(super) fn waiting_update_card(update: &UpdateState, checks_on: bool) -> Option<Overlay> {
    (checks_on && update.release().is_some()).then_some(Overlay::ClientUpdate)
}

/// What dismissing a notice tells the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Dismiss {
    Announcement {
        id: String,
        version: String,
    },
    ReleaseNotes {
        version: String,
    },
    /// Notes of a herdr-gpui update, kept by this window alone.
    UpdateNotes {
        version: String,
    },
}

impl Dismiss {
    fn method(&self) -> Option<Method> {
        match self {
            Self::Announcement { id, version } => requests::dismiss_announcement(id, version),
            Self::ReleaseNotes { version } => requests::dismiss_release_notes(version),
            Self::UpdateNotes { .. } => None,
        }
    }
}

/// The notice a snapshot asks to show, skipping ones closed already.
pub(super) fn notice_for(snapshot: &ClientShellSnapshot, closed: &[Dismiss]) -> Option<Overlay> {
    if let Some(announcement) = &snapshot.product_announcement {
        let dismiss = Dismiss::Announcement {
            id: announcement.id.clone(),
            version: announcement.version.clone(),
        };
        if !closed.contains(&dismiss) {
            return Some(Overlay::Notice {
                title: announcement.title.clone(),
                body: announcement.body.clone(),
                dismiss,
            });
        }
    }
    // Why not notes of an update still waiting: they would open on every
    // start until the update runs, and they show again once it does.
    let notes = snapshot
        .release_notes
        .as_ref()
        .filter(|notes| !notes.preview)?;
    let dismiss = Dismiss::ReleaseNotes {
        version: notes.version.clone(),
    };
    if closed.contains(&dismiss) {
        return None;
    }
    release_notes_card(snapshot)
}

/// The notes of the update this run installed, unless they were closed.
pub(super) fn update_notes_card(
    notes: Option<&crate::settings::UpdateNotes>,
    current: &str,
    seen: &[String],
) -> Option<Overlay> {
    let notes = notes.filter(|notes| notes.version == current)?;
    if seen.contains(&notes.version) {
        return None;
    }
    Some(Overlay::Notice {
        title: format!("What's new in {}", notes.version),
        body: notes.body.clone(),
        dismiss: Dismiss::UpdateNotes {
            version: notes.version.clone(),
        },
    })
}

/// The card of the snapshot's release notes, seen or not.
pub(super) fn release_notes_card(snapshot: &ClientShellSnapshot) -> Option<Overlay> {
    let notes = snapshot.release_notes.as_ref()?;
    Some(Overlay::Notice {
        title: format!("What's new in {}", notes.version),
        body: notes.body.clone(),
        dismiss: Dismiss::ReleaseNotes {
            version: notes.version.clone(),
        },
    })
}

/// How many closed versions the settings keep. Why a bound: one entry per
/// release would grow the file forever, and only recent versions come back.
pub(super) const SEEN_KEPT: usize = 16;

/// Notes the settings say were closed in an earlier run.
pub(super) fn closed_from_seen(seen: &[String]) -> Vec<Dismiss> {
    seen.iter()
        .map(|version| Dismiss::ReleaseNotes {
            version: version.clone(),
        })
        .collect()
}

pub(super) fn remember_seen(seen: &mut Vec<String>, version: &str) {
    seen.retain(|kept| kept != version);
    seen.push(version.to_owned());
    let extra = seen.len().saturating_sub(SEEN_KEPT);
    seen.drain(..extra);
}

fn target_name(target: IntegrationTarget) -> String {
    serde_json::to_value(target)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

use herdr::protocol::ClientShellSnapshot;

impl HerdrApp {
    /// Shows the snapshot's notice, unless another card is open.
    pub(super) fn show_notice(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            self.overlay = notice_for(snapshot, &self.closed_notices);
        }
    }

    pub(super) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        let overlay = self.overlay.take();
        match &overlay {
            Some(Overlay::ClientUpdate) => self.put_off_update(),
            // Why after a run too: a server the update did not change would
            // otherwise offer it again on every retry.
            Some(Overlay::ServerUpdate(update)) => {
                let target = &self.links[update.machine].target;
                self.server_updates.decline(target);
                self.server_updates.acknowledge(target);
            }
            _ => {}
        }
        if let Some(Overlay::Notice { dismiss, .. }) = overlay {
            if let Some(method) = dismiss.method() {
                self.request(method, Pending::Ignore);
            }
            // Why kept here as well as on the server: the snapshot carries
            // the latest notes whether or not they were seen, and every
            // machine this window shows would open them on each start.
            match &dismiss {
                Dismiss::ReleaseNotes { version } => {
                    remember_seen(&mut self.settings.seen_release_notes, version);
                    self.save_settings();
                }
                Dismiss::UpdateNotes { version } => {
                    remember_seen(&mut self.settings.seen_release_notes, version);
                    self.settings.update_notes = None;
                    self.save_settings();
                    // Why the server's too: a server updated to the same
                    // release would open the same notes again.
                    self.closed_notices.push(Dismiss::ReleaseNotes {
                        version: version.clone(),
                    });
                }
                Dismiss::Announcement { .. } => {}
            }
            self.closed_notices.push(dismiss);
        }
        if self.overlay.is_none() {
            self.overlay = waiting_update_card(&self.update, self.settings.update_check);
        }
        cx.notify();
    }

    pub(super) fn open_release_notes(&mut self, cx: &mut Context<Self>) {
        match self.model.snapshot.as_ref().and_then(release_notes_card) {
            Some(card) => self.overlay = Some(card),
            None => self.model.status = "no release notes on this machine".into(),
        }
        cx.notify();
    }

    pub(super) fn open_integrations(&mut self, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::Integrations(None));
        if let Some(method) = requests::list_integrations() {
            self.request(method, Pending::Integrations);
        }
        cx.notify();
    }

    pub(super) fn install_integration(
        &mut self,
        target: IntegrationTarget,
        cx: &mut Context<Self>,
    ) {
        if let Some(method) = requests::install_integration(&target_name(target)) {
            self.request(method, Pending::IntegrationInstalled);
            self.model.status = format!("installing the {} integration…", target_name(target));
        }
        cx.notify();
    }

    pub(super) fn open_help(&mut self, _: &OpenHelp, _: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::Help);
        cx.notify();
    }

    /// Tints the terminal for a moment, then repaints it plain.
    pub(super) fn ring_bell(&mut self, cx: &mut Context<Self>) {
        const BELL: std::time::Duration = std::time::Duration::from_millis(250);
        self.bell_until = Some(std::time::Instant::now() + BELL);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BELL).await;
            let _ = this.update(cx, |this, cx| {
                this.bell_until = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// The notifications in the top right corner; a click on one about a
    /// pane shows that pane.
    pub(super) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toasts.shown.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .when(
                    self.settings.toast_corner == crate::settings::Corner::TopRight,
                    |this| this.top(px(40.)),
                )
                .when(
                    self.settings.toast_corner == crate::settings::Corner::BottomRight,
                    |this| this.bottom(px(32.)),
                )
                .right(px(12.))
                .w(px(340.))
                .flex()
                .flex_col()
                .gap_2()
                .children(self.toasts.shown.iter().enumerate().map(|(index, toast)| {
                    let machine = toast.machine;
                    let pane = toast.pane_id.clone();
                    div()
                        .id(("toast", index))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::accent()))
                        .cursor_pointer()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(color::text()))
                                .child(toast.title.clone()),
                        )
                        .children(toast.body.clone().map(|body| {
                            div().text_xs().text_color(rgb(color::muted())).child(body)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if index < this.toasts.shown.len() {
                                this.toasts.shown.remove(index);
                            }
                            if let Some(pane) = pane.clone() {
                                if this.switch_machine(machine, cx) {
                                    this.model.main = Some(MainTab::Terminals);
                                    this.request(requests::focus_pane(&pane), Pending::Ignore);
                                }
                            }
                            cx.notify();
                        }))
                })),
        )
    }

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let overlay = self.overlay.as_ref()?;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .bg(rgb(color::selected()))
                .hover(|this| this.bg(rgb(color::hover())))
                .child(label)
        };
        let muted = |text: String| {
            div()
                .text_sm()
                .text_color(rgb(color::muted()))
                .child(text)
                .into_any_element()
        };
        let (title, body): (String, AnyElement) = match overlay {
            Overlay::ClientUpdate => match &self.update {
                UpdateState::Idle => return None,
                UpdateState::Available(release) => (
                    format!("herdr-gpui {} is available", release.version),
                    div()
                        .id("update-notes")
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .child(gpui_component::text::TextView::markdown(
                            "update-notes",
                            release.notes.clone(),
                        ))
                        .into_any_element(),
                ),
                UpdateState::Downloading(version) => (
                    format!("Updating herdr-gpui to {version}…"),
                    muted(
                        "The window restarts when the new version is in place. Panes keep running on their machines."
                            .into(),
                    ),
                ),
                UpdateState::Blocked { release, reason } => (
                    format!("herdr-gpui {} is available", release.version),
                    muted(format!("To restart, {reason}.")),
                ),
                UpdateState::Failed { version, message } => (
                    format!("herdr-gpui {version} was not installed"),
                    muted(format!("{message}. This version keeps running.")),
                ),
            },
            Overlay::ServerUpdate(update) => (
                format!("Update herdr on {}", self.links[update.machine].label),
                match &self.server_updates.run(&self.links[update.machine].target) {
                    ServerUpdateRun::NotStarted => match self.managed_update(update.machine) {
                        Some(command) => muted(format!(
                            "This herdr was installed by a package manager. Run {command} on that machine, then reconnect."
                        )),
                        None => muted(update.reason.clone()),
                    },
                    ServerUpdateRun::Running => muted("Running herdr update --handoff…".into()),
                    ServerUpdateRun::Done(Ok(())) => {
                        muted("Updated. The window reconnects to the new server.".into())
                    }
                    ServerUpdateRun::Done(Err(error)) => muted(error.clone()),
                },
            ),
            Overlay::Notice { title, body, .. } => (
                title.clone(),
                div()
                    .id("notice-body")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(gpui_component::text::TextView::markdown(
                        "notice",
                        body.clone(),
                    ))
                    .into_any_element(),
            ),
            Overlay::Integrations(None) => (
                "Agent integrations".into(),
                div()
                    .text_color(rgb(color::muted()))
                    .child("reading…")
                    .into_any_element(),
            ),
            Overlay::Integrations(Some(items)) => (
                "Agent integrations".into(),
                div()
                    .id("integrations")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let target = item.target;
                        let (state, tone) = match item.state {
                            IntegrationState::Current => ("installed", color::done()),
                            IntegrationState::Outdated => ("update available", color::working()),
                            IntegrationState::NotInstalled => ("not installed", color::muted()),
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(160.)).text_sm().child(item.label.clone()))
                            .child(div().flex_1().text_xs().text_color(rgb(tone)).child(state))
                            .when(
                                item.available && item.state != IntegrationState::Current,
                                |this| {
                                    this.child(
                                        div()
                                            .id(("install", index))
                                            .px_2()
                                            .rounded_md()
                                            .text_xs()
                                            .cursor_pointer()
                                            .text_color(rgb(color::accent()))
                                            .hover(|this| this.bg(rgb(color::hover())))
                                            .child("Install")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.install_integration(target, cx)
                                            })),
                                    )
                                },
                            )
                            .when(!item.available, |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(color::muted()))
                                        .child(format!("{} not found", item.command)),
                                )
                            })
                    }))
                    .into_any_element(),
            ),
            Overlay::Help => (
                "Actions and keys".into(),
                div()
                    .id("help")
                    .flex()
                    .flex_col()
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .children(
                        crate::model::palette_entries(None)
                            .into_iter()
                            .map(|entry| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .gap_3()
                                    .py_0p5()
                                    .text_sm()
                                    .child(entry.label)
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(color::muted()))
                                            .child(entry.hint),
                                    )
                            }),
                    )
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(620.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::border()))
                        .child(
                            div()
                                .text_color(rgb(color::text()))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(body)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap_2()
                                .children(self.overlay_actions(overlay, &button, cx)),
                        ),
                ),
        )
    }
}

impl HerdrApp {
    /// The package manager's command for `machine`'s herdr, if it has one.
    fn managed_update(&self, machine: usize) -> Option<String> {
        managed_update_command(
            self.links[machine]
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.update_install_command.as_str()),
        )
    }
}

impl HerdrApp {
    /// The buttons along the card's bottom: its own actions, then Close.
    fn overlay_actions(
        &self,
        overlay: &Overlay,
        button: &dyn Fn(&'static str, &'static str) -> gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let close = |label| {
            button("overlay-close", label)
                .on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx)))
                .into_any_element()
        };
        match overlay {
            Overlay::ClientUpdate if self.update.release().is_some() => vec![
                close("Later").into_any_element(),
                button("update-apply", "Restart to update")
                    .on_click(cx.listener(|this, _, window, cx| this.apply_update(window, cx)))
                    .into_any_element(),
            ],
            Overlay::ServerUpdate(update) if self.managed_update(update.machine).is_none() => {
                let machine = update.machine;
                // Why not "server-update": the badge has that id, and GPUI
                // would share the click between the two.
                let run = |label| {
                    button("server-update-run", label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_server_update(machine, window, cx)
                        }))
                        .into_any_element()
                };
                match self.server_updates.run(&self.links[machine].target) {
                    ServerUpdateRun::NotStarted => vec![close("Later"), run("Update server")],
                    ServerUpdateRun::Done(Err(_)) => vec![close("Close"), run("Update again")],
                    _ => vec![close("Close")],
                }
            }
            _ => vec![close("Close")],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::{ClientShellProductAnnouncement, ClientShellReleaseNotes};

    fn snapshot() -> ClientShellSnapshot {
        crate::model::tests_support::snapshot()
    }

    #[test]
    fn the_notes_of_an_installed_update_show_once_in_the_version_they_describe() {
        let notes = crate::settings::UpdateNotes {
            version: "0.9.518".into(),
            body: "notes".into(),
        };
        let Some(Overlay::Notice { title, dismiss, .. }) =
            update_notes_card(Some(&notes), "0.9.518", &[])
        else {
            panic!("the notes of the running version show");
        };
        assert_eq!(title, "What's new in 0.9.518");
        assert_eq!(
            dismiss,
            Dismiss::UpdateNotes {
                version: "0.9.518".into()
            }
        );
        assert!(dismiss.method().is_none(), "the server is not told");
        assert!(
            update_notes_card(Some(&notes), "0.9.518", &["0.9.518".into()]).is_none(),
            "closed notes stay closed"
        );
        assert!(
            update_notes_card(Some(&notes), "0.9.517", &[]).is_none(),
            "notes wait until their version runs"
        );
        assert!(update_notes_card(None, "0.9.518", &[]).is_none());
    }

    #[test]
    fn a_failed_server_update_is_explained_by_its_last_line() {
        assert_eq!(
            update_failure(
                b"checking\n",
                b"warn\none or more Herdr sessions must stop\n\n"
            ),
            "one or more Herdr sessions must stop"
        );
        assert_eq!(update_failure(b"no binary for x\n", b""), "no binary for x");
        assert_eq!(update_failure(b"", b""), "herdr update failed");
    }

    #[test]
    fn an_update_found_behind_another_card_opens_when_that_card_closes() {
        let release = herdr::update_manifest::ClientRelease {
            version: herdr::update_manifest::Version::parse("0.9.518").unwrap(),
            protocol: None,
            url: "https://example.invalid/g.zip".into(),
            sha256: "f".repeat(64),
            notes: String::new(),
        };
        let waiting = UpdateState::Available(release);
        assert!(matches!(
            waiting_update_card(&waiting, true),
            Some(Overlay::ClientUpdate)
        ));
        assert!(
            waiting_update_card(&waiting, false).is_none(),
            "checks turned off"
        );
        assert!(
            waiting_update_card(&UpdateState::Idle, true).is_none(),
            "put off or none"
        );
    }

    #[test]
    fn a_server_update_counts_only_when_the_server_runs_the_installed_herdr() {
        let server = |version: &str, outdated: Option<bool>| crate::connection::RunningServer {
            version: version.into(),
            outdated,
        };
        let current = server("0.9.518", Some(false));
        assert_eq!(
            server_update_outcome(Some("0.9.517"), Ok(&current), "work"),
            Ok(())
        );
        assert_eq!(
            server_update_outcome(None, Ok(&current), "work"),
            Ok(()),
            "the status itself says the server is current"
        );
        assert_eq!(
            server_update_outcome(Some("0.9.518"), Ok(&current), "work"),
            Ok(()),
            "a session that already ran the installed herdr is current"
        );
        assert_eq!(
            server_update_outcome(Some("0.9.517"), Ok(&server("0.9.518", None)), "work"),
            Ok(()),
            "an older herdr that does not say, but changed its version"
        );
        let Err(stale) = server_update_outcome(None, Ok(&server("0.9.517", Some(true))), "a b")
        else {
            panic!("a server older than the installed herdr is not updated");
        };
        assert!(stale.contains("0.9.517"), "{stale}");
        assert!(
            stale.contains("herdr --session 'a b' server live-handoff"),
            "the suggested command names the window's session: {stale}"
        );
        let Err(same) =
            server_update_outcome(Some("0.9.517"), Ok(&server("0.9.517", None)), "work")
        else {
            panic!("the same server is not an update");
        };
        assert!(
            same.contains("herdr --session work server live-handoff"),
            "{same}"
        );
        let Err(unknown) = server_update_outcome(None, Ok(&server("0.9.518", None)), "work") else {
            panic!("without a version before or a word from the status, success is not known");
        };
        assert!(unknown.contains("live-handoff"), "{unknown}");
        let Err(unreachable) =
            server_update_outcome(Some("0.9.517"), Err("the server is not running"), "work")
        else {
            panic!("a server that is gone after the update is a failure");
        };
        assert!(unreachable.contains("not running"), "{unreachable}");
    }

    #[test]
    fn a_machine_update_succeeds_only_when_every_session_on_it_does() {
        assert_eq!(
            server_update_outcomes(vec![("a".into(), Ok(())), ("b".into(), Ok(()))]),
            Ok(())
        );
        assert_eq!(
            server_update_outcomes(vec![("a".into(), Err("old".into()))]),
            Err("old".into()),
            "one session needs no name"
        );
        let Err(partial) = server_update_outcomes(vec![
            ("a".into(), Ok(())),
            ("b".into(), Err("still old".into())),
        ]) else {
            panic!("a session left behind fails the machine's update");
        };
        assert!(partial.contains("b: still old"), "{partial}");
        assert!(!partial.contains("a:"), "{partial}");
    }

    #[test]
    fn a_running_server_update_outlives_its_card_and_runs_once_per_machine() {
        let dev = crate::connection::Target::Ssh {
            destination: "dev".into(),
        };
        let other = crate::connection::Target::Ssh {
            destination: "other".into(),
        };
        let mut jobs = ServerUpdateJobs::default();
        assert_eq!(jobs.run(&dev), ServerUpdateRun::NotStarted);
        assert!(jobs.start(&dev, std::time::Instant::now()));
        assert!(
            !jobs.start(&dev.clone(), std::time::Instant::now()),
            "another session on the same machine waits for the run"
        );
        assert!(
            jobs.start(&other, std::time::Instant::now()),
            "another machine runs on its own"
        );
        jobs.acknowledge(&dev);
        assert_eq!(
            jobs.run(&dev),
            ServerUpdateRun::Running,
            "closing the card leaves the run"
        );
        assert!(jobs.any_running());
        jobs.finish(&dev, Err("failed".into()), std::time::Instant::now());
        assert_eq!(jobs.run(&dev), ServerUpdateRun::Done(Err("failed".into())));
        assert_eq!(jobs.run(&other), ServerUpdateRun::Running);
        assert_eq!(
            jobs.run(&dev),
            ServerUpdateRun::Done(Err("failed".into())),
            "the result waits for the card that shows it"
        );
        jobs.acknowledge(&dev);
        assert_eq!(
            jobs.run(&dev),
            ServerUpdateRun::NotStarted,
            "a result seen is offered afresh"
        );
        jobs.finish(&other, Ok(()), std::time::Instant::now());
        assert!(!jobs.any_running());
    }

    #[test]
    fn links_wait_for_a_machine_update_for_a_limited_time_only() {
        let dev = crate::connection::Target::Ssh {
            destination: "dev".into(),
        };
        let other = crate::connection::Target::Ssh {
            destination: "other".into(),
        };
        let now = std::time::Instant::now();
        let mut jobs = ServerUpdateJobs::default();
        assert!(!jobs.holds_connections(&dev, now));
        jobs.start(&dev, now);
        assert!(jobs.holds_connections(&dev, now + std::time::Duration::from_secs(60)));
        assert!(!jobs.holds_connections(&other, now));
        assert!(
            !jobs.holds_connections(&dev, now + SERVER_UPDATE_HOLD),
            "an update that hangs does not keep the machine away for good"
        );
        assert_eq!(
            jobs.run(&dev),
            ServerUpdateRun::Running,
            "the update itself goes on"
        );
        jobs.finish(&dev, Ok(()), now);
        assert!(!jobs.holds_connections(&dev, now));
    }

    #[test]
    fn an_update_that_outlasts_the_hold_cannot_count_as_a_success() {
        let dev = crate::connection::Target::Ssh {
            destination: "dev".into(),
        };
        let now = std::time::Instant::now();
        let mut jobs = ServerUpdateJobs::default();
        jobs.start(&dev, now);
        jobs.finish(&dev, Ok(()), now + SERVER_UPDATE_HOLD);
        let ServerUpdateRun::Done(Err(why)) = jobs.run(&dev) else {
            panic!("a reconnect may have started the server it then saw");
        };
        assert!(why.contains("herdr status server"), "{why}");
        jobs.start(&dev, now);
        jobs.finish(&dev, Err("failed".into()), now + SERVER_UPDATE_HOLD);
        assert_eq!(
            jobs.run(&dev),
            ServerUpdateRun::Done(Err("failed".into())),
            "a failure stays as it was"
        );
    }

    #[test]
    fn putting_off_a_server_update_covers_every_session_on_the_machine() {
        let dev = crate::connection::Target::Ssh {
            destination: "dev".into(),
        };
        let mut jobs = ServerUpdateJobs::default();
        assert!(!jobs.declined(&dev));
        jobs.decline(&dev);
        assert!(jobs.declined(&dev.clone()));
        assert!(!jobs.declined(&crate::connection::Target::Ssh {
            destination: "other".into(),
        }));
    }

    #[test]
    fn a_managed_install_is_updated_by_its_own_command() {
        assert_eq!(managed_update_command(Some("herdr update")), None);
        assert_eq!(
            managed_update_command(None),
            None,
            "a server that turned the window away says nothing"
        );
        assert_eq!(
            managed_update_command(Some("brew upgrade herdr")).as_deref(),
            Some("brew upgrade herdr")
        );
    }

    #[test]
    fn the_server_note_shows_a_newer_release_or_a_server_that_turned_the_window_away() {
        assert_eq!(server_update_note(None, false), None);
        assert_eq!(
            server_update_note(Some("0.9.518"), false).as_deref(),
            Some("herdr 0.9.518 available")
        );
        assert_eq!(
            server_update_note(None, true).as_deref(),
            Some("herdr update needed"),
            "a server that refused the window has no snapshot to read"
        );
    }

    #[test]
    fn an_announcement_shows_before_release_notes_and_closed_ones_stay_closed() {
        let mut with = snapshot();
        assert!(notice_for(&with, &[]).is_none());
        with.release_notes = Some(ClientShellReleaseNotes {
            version: "1.2".into(),
            body: "notes".into(),
            preview: false,
        });
        with.product_announcement = Some(ClientShellProductAnnouncement {
            version: "1".into(),
            id: "a".into(),
            title: "Hello".into(),
            body: "body".into(),
            preview: false,
        });
        let Some(Overlay::Notice { title, dismiss, .. }) = notice_for(&with, &[]) else {
            panic!("a notice");
        };
        assert_eq!(title, "Hello");
        let Some(Overlay::Notice { dismiss: next, .. }) = notice_for(&with, &[dismiss]) else {
            panic!("the release notes next");
        };
        assert_eq!(
            next,
            Dismiss::ReleaseNotes {
                version: "1.2".into()
            }
        );
        assert!(notice_for(
            &with,
            &[
                Dismiss::Announcement {
                    id: "a".into(),
                    version: "1".into()
                },
                next
            ]
        )
        .is_none());
    }

    #[test]
    fn release_notes_show_by_themselves_once_per_released_version() {
        let mut with = snapshot();
        with.release_notes = Some(ClientShellReleaseNotes {
            version: "1.2".into(),
            body: "notes".into(),
            preview: false,
        });
        let seen = vec!["1.2".to_owned()];
        assert!(
            notice_for(&with, &closed_from_seen(&seen)).is_none(),
            "a version closed in an earlier run stays closed"
        );
        with.release_notes.as_mut().unwrap().version = "1.3".into();
        assert!(
            notice_for(&with, &closed_from_seen(&seen)).is_some(),
            "the next release shows again"
        );
        with.release_notes.as_mut().unwrap().preview = true;
        assert!(
            notice_for(&with, &[]).is_none(),
            "notes of an update not yet running wait for it"
        );
    }

    #[test]
    fn the_release_notes_open_on_request_even_when_seen() {
        let mut with = snapshot();
        assert!(release_notes_card(&with).is_none());
        with.release_notes = Some(ClientShellReleaseNotes {
            version: "1.2".into(),
            body: "notes".into(),
            preview: true,
        });
        let Some(Overlay::Notice { title, .. }) = release_notes_card(&with) else {
            panic!("the notes");
        };
        assert_eq!(title, "What's new in 1.2");
    }

    #[test]
    fn remembering_a_version_keeps_the_list_short_and_unique() {
        let mut seen = vec!["1.0".to_owned()];
        remember_seen(&mut seen, "1.1");
        remember_seen(&mut seen, "1.1");
        assert_eq!(seen, vec!["1.0", "1.1"]);
        for minor in 2..40 {
            remember_seen(&mut seen, &format!("1.{minor}"));
        }
        assert_eq!(seen.len(), SEEN_KEPT);
        assert_eq!(seen.last().map(String::as_str), Some("1.39"));
    }

    #[test]
    fn integration_targets_are_named_as_the_api_spells_them() {
        assert_eq!(target_name(IntegrationTarget::Claude), "claude");
        assert_eq!(
            target_name(IntegrationTarget::AntigravityCli),
            "antigravity_cli"
        );
    }
}
