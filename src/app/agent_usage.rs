//! Which agent accounts run where, and the poll that reads their usage
//! (`crate::agent_usage`).
//!
//! The app thread only decides what to read; the reads run on a blocking
//! worker, so a slow ssh host never stalls the event loop, and they never
//! run inside render or detection.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant};

use crate::agent_usage::read::{PlaceRead, ReadMode};
use crate::agent_usage::{UsageAgent, UsagePlace, UsageRow};
use crate::offhost::PaneEnvironment;
use crate::server::client_shell::{running_off_host_shell, RunningOffHostShell};

use super::App;

const POLL_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
pub(crate) struct AgentUsagePoll {
    /// `None` while no agent herdr reads runs, so an idle server never
    /// wakes for this.
    next_at: Option<Instant>,
    /// Agents by terminal at the last loop turn. One not seen before, even
    /// in a terminal that ran another agent, is read at once instead of at
    /// the next poll.
    agents_seen: HashSet<(crate::terminal::TerminalId, UsageAgent)>,
    pub(crate) in_flight: HashSet<UsagePlace>,
    /// Reads the poll would start. Why tests never start them: they would
    /// read the real `$HOME` and ssh hosts.
    #[cfg(test)]
    pub(crate) started: Vec<(UsagePlace, ReadMode, BTreeSet<UsageAgent>)>,
}

/// A place with an agent herdr reads usage for.
pub(crate) struct UsagePlaceInfo {
    pub(crate) agents: BTreeSet<UsageAgent>,
    /// Agents working or waiting on input here: their files change now.
    pub(crate) active: BTreeSet<UsageAgent>,
    /// How to run a command there; `None` on this host.
    pub(crate) environment: Option<PaneEnvironment>,
}

/// The destination with its user, and the ssh config file, as `ssh` gets
/// them. Why not `canonical`: it drops the user.
pub(crate) fn ssh_login(launch: &crate::ssh_host::SshLaunch) -> String {
    match &launch.config {
        Some(config) => format!("{} -F {}", launch.host, config.display()),
        None => launch.host.clone(),
    }
}

fn unix_now() -> i64 {
    crate::protocol::usage_now()
}

impl App {
    /// The panes running an agent herdr reads usage for. Panes on protected
    /// ssh hosts are left out, as `pane.file.read` refuses them.
    fn usage_panes(&self) -> Vec<(UsageAgent, bool, usize, crate::layout::PaneId)> {
        let mut panes = Vec::new();
        for (ws_idx, workspace) in self.state.workspaces.iter().enumerate() {
            for tab in &workspace.tabs {
                for (pane_id, pane) in &tab.panes {
                    let Some(terminal) = self.state.terminals.get(&pane.attached_terminal_id)
                    else {
                        continue;
                    };
                    let Some(agent) = terminal
                        .effective_known_agent()
                        .and_then(UsageAgent::from_agent)
                    else {
                        continue;
                    };
                    if super::api::protected_hosts::terminal_is_protected(terminal) {
                        continue;
                    }
                    let active = matches!(
                        terminal.state,
                        crate::detect::AgentState::Working | crate::detect::AgentState::Blocked
                    );
                    panes.push((agent, active, ws_idx, *pane_id));
                }
            }
        }
        panes
    }

    fn pane_off_host_shell(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> Option<Option<RunningOffHostShell<'_>>> {
        let runtime =
            self.state
                .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id)?;
        let terminal_id = self.state.workspaces.get(ws_idx)?.terminal_id(pane_id)?;
        Some(running_off_host_shell(self, runtime, terminal_id))
    }

    /// Where the pane's shell runs. Cheap: the client snapshot asks for every
    /// agent pane.
    pub(crate) fn pane_usage_place(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> Option<UsagePlace> {
        Some(match self.pane_off_host_shell(ws_idx, pane_id)? {
            None => UsagePlace::Host,
            Some(RunningOffHostShell::Ssh(launch)) => UsagePlace::Ssh {
                host: launch.canonical.clone(),
                login: ssh_login(launch),
            },
            Some(RunningOffHostShell::Container(launch)) => UsagePlace::Container {
                name: launch.canonical.clone(),
                instance: match &launch.user {
                    Some(user) => format!("{} -u {user}", launch.id),
                    None => launch.id.clone(),
                },
                ssh_host: launch.ssh.as_ref().map(|ssh| ssh.canonical.clone()),
                ssh_login: launch.ssh.as_ref().map(ssh_login),
            },
        })
    }

    /// How to run a command where the pane's shell runs; `None` on this host.
    pub(super) fn pane_environment(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> Option<PaneEnvironment> {
        match self.pane_off_host_shell(ws_idx, pane_id)?? {
            RunningOffHostShell::Ssh(launch) => Some(PaneEnvironment::Ssh(launch.clone())),
            RunningOffHostShell::Container(launch) => {
                Some(PaneEnvironment::Container(Box::new(launch.clone())))
            }
        }
    }

    /// The places to poll, each with its agents and one way to reach it.
    pub(crate) fn usage_places(&self) -> BTreeMap<UsagePlace, UsagePlaceInfo> {
        let mut places: BTreeMap<UsagePlace, UsagePlaceInfo> = BTreeMap::new();
        for (agent, active, ws_idx, pane_id) in self.usage_panes() {
            let Some(place) = self.pane_usage_place(ws_idx, pane_id) else {
                continue;
            };
            let info = places.entry(place).or_insert_with(|| UsagePlaceInfo {
                agents: BTreeSet::new(),
                active: BTreeSet::new(),
                environment: self.pane_environment(ws_idx, pane_id),
            });
            info.agents.insert(agent);
            if active {
                info.active.insert(agent);
            }
        }
        places
    }

    pub(crate) fn running_usage_agents(&self) -> BTreeSet<(UsageAgent, UsagePlace)> {
        self.usage_panes()
            .into_iter()
            .filter_map(|(agent, _, ws_idx, pane_id)| {
                Some((agent, self.pane_usage_place(ws_idx, pane_id)?))
            })
            .collect()
    }

    pub(crate) fn agent_usage_rows(&self) -> Vec<UsageRow> {
        self.state
            .agent_usage
            .rows(&self.running_usage_agents(), &self.state.agent_usage_labels)
    }

    pub(crate) fn next_agent_usage_deadline(&self) -> Option<Instant> {
        self.agent_usage_poll.next_at
    }

    /// Cheap: no place is worked out, as this runs on every loop turn.
    fn usage_agents_by_terminal(&self) -> HashSet<(crate::terminal::TerminalId, UsageAgent)> {
        self.state
            .terminals
            .iter()
            .filter_map(|(id, terminal)| {
                let agent = terminal
                    .effective_known_agent()
                    .and_then(UsageAgent::from_agent)?;
                Some((id.clone(), agent))
            })
            .collect()
    }

    /// Starts the reads that are due. Never changes what is shown by itself.
    pub(crate) fn handle_agent_usage_tasks(&mut self, now: Instant) {
        let seen = self.usage_agents_by_terminal();
        let agents = seen.len();
        let new_agent = seen
            .iter()
            .any(|pair| !self.agent_usage_poll.agents_seen.contains(pair));
        self.agent_usage_poll.agents_seen = seen;
        let due = self
            .agent_usage_poll
            .next_at
            .is_some_and(|next_at| now >= next_at);
        if !new_agent && !due {
            if agents == 0 {
                self.agent_usage_poll.next_at = None;
            }
            return;
        }
        let places = self.usage_places();
        // Why not `places`: agents only on protected hosts would poll on
        // every loop turn.
        self.agent_usage_poll.next_at = (agents > 0).then_some(now + POLL_INTERVAL);
        for (place, mode, usage_agents, environment) in self.planned_usage_reads(places, unix_now())
        {
            if !self.agent_usage_poll.in_flight.insert(place.clone()) {
                continue;
            }
            #[cfg(test)]
            {
                let _ = environment;
                self.agent_usage_poll
                    .started
                    .push((place, mode, usage_agents));
            }
            #[cfg(not(test))]
            spawn_usage_read(
                self.event_tx.clone(),
                place,
                mode,
                usage_agents,
                self.state.agent_usage_read_codex_email,
                environment,
            );
        }
    }

    /// What to read at each place: usage where the place reads an account
    /// for the others, with the agents it reads usage for, and accounts
    /// alone where only those are due.
    fn planned_usage_reads(
        &self,
        places: BTreeMap<UsagePlace, UsagePlaceInfo>,
        now: i64,
    ) -> Vec<(
        UsagePlace,
        ReadMode,
        BTreeSet<UsageAgent>,
        Option<PaneEnvironment>,
    )> {
        let running: BTreeSet<(UsageAgent, UsagePlace)> = places
            .iter()
            .flat_map(|(place, info)| info.agents.iter().map(|agent| (*agent, place.clone())))
            .collect();
        let active: BTreeSet<(UsageAgent, UsagePlace)> = places
            .iter()
            .flat_map(|(place, info)| info.active.iter().map(|agent| (*agent, place.clone())))
            .collect();
        let readers = self.state.agent_usage.reader_places(&running, &active);
        places
            .into_iter()
            .filter_map(|(place, info)| {
                if !place_supported(&place) {
                    return None;
                }
                let usage_agents: BTreeSet<UsageAgent> = info
                    .agents
                    .iter()
                    .copied()
                    .filter(|agent| readers.contains(&(*agent, place.clone())))
                    .collect();
                let identity_due = info
                    .agents
                    .iter()
                    .any(|agent| self.state.agent_usage.identity_due(*agent, &place, now));
                let mode = if !usage_agents.is_empty() {
                    ReadMode::Usage
                } else if identity_due {
                    ReadMode::Identity
                } else {
                    return None;
                };
                Some((place, mode, usage_agents, info.environment))
            })
            .collect()
    }

    /// Turning it on reads every account again at the next loop turn, so
    /// the names change without waiting for the identities to expire.
    pub(crate) fn set_agent_usage_read_codex_email(&mut self, read: bool) {
        if self.state.agent_usage_read_codex_email == read {
            return;
        }
        self.state.agent_usage_read_codex_email = read;
        self.state.agent_usage.expire_identities();
        if self.agent_usage_poll.next_at.is_some() {
            self.agent_usage_poll.next_at = Some(Instant::now());
        }
    }

    /// Returns true when a shown row can change.
    pub(crate) fn handle_agent_usage_read(&mut self, place: UsagePlace, read: PlaceRead) -> bool {
        self.agent_usage_poll.in_flight.remove(&place);
        let now = unix_now();
        let mut changed = false;
        for agent in UsageAgent::ALL {
            changed |=
                self.state
                    .agent_usage
                    .apply_read(agent, &place, read.for_agent(agent), true, now);
        }
        if changed {
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        changed
    }

    /// Usage a pane's agent sent through `agent.report_usage`. Returns true
    /// when a shown row can change.
    pub(crate) fn apply_reported_usage(
        &mut self,
        place: UsagePlace,
        agent: UsageAgent,
        windows: Vec<crate::agent_usage::UsageWindow>,
    ) -> bool {
        let changed = self
            .state
            .agent_usage
            .apply_windows(agent, &place, windows, unix_now());
        if changed {
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        changed
    }
}

fn place_supported(place: &UsagePlace) -> bool {
    *place == UsagePlace::Host || crate::platform::OFFHOST_FILE_VIEWER_SUPPORTED
}

// Why allow: tests record the reads instead of starting them.
#[cfg_attr(test, allow(dead_code))]
fn spawn_usage_read(
    event_tx: tokio::sync::mpsc::Sender<crate::events::AppEvent>,
    place: UsagePlace,
    mode: ReadMode,
    usage_agents: BTreeSet<UsageAgent>,
    codex_email: bool,
    environment: Option<PaneEnvironment>,
) {
    tokio::task::spawn_blocking(move || {
        let read = match &environment {
            None => match crate::integration::env::home_dir() {
                Ok(home) => crate::agent_usage::read::read_host(
                    &home,
                    |name| std::env::var(name).ok().filter(|value| !value.is_empty()),
                    mode,
                    codex_email,
                ),
                Err(_) => PlaceRead::default(),
            },
            Some(environment) => {
                let deadline = Instant::now() + crate::offhost::exec::POLL_DEADLINE;
                match crate::offhost::exec::run_script_with(
                    &crate::offhost::exec::Programs::system(),
                    environment,
                    crate::agent_usage::read::USAGE_SCRIPT,
                    &if codex_email {
                        vec![mode.arg(), crate::agent_usage::read::CODEX_EMAIL_ARG]
                    } else {
                        vec![mode.arg()]
                    },
                    deadline,
                ) {
                    Ok(stdout) => crate::agent_usage::read::parse_script_output(
                        &String::from_utf8_lossy(&stdout),
                        mode,
                    ),
                    Err(error) => {
                        tracing::debug!(?place, ?error, "agent usage read failed");
                        PlaceRead::default()
                    }
                }
            }
        };
        let read = read.with_windows_of(&usage_agents);
        let _ = event_tx.blocking_send(crate::events::AppEvent::AgentUsageRead { place, read });
    });
}

pub(crate) fn client_shell_usage(
    rows: Vec<UsageRow>,
) -> Vec<crate::protocol::ClientShellAgentUsage> {
    rows.into_iter()
        .map(|row| crate::protocol::ClientShellAgentUsage {
            agent: row.agent.label().to_owned(),
            account_label: row.label,
            windows: row
                .windows
                .into_iter()
                .map(|window| crate::protocol::ClientShellUsageWindow {
                    minutes: window.minutes,
                    used_percent: window.used_percent,
                    resets_at: window.resets_at,
                })
                .collect(),
        })
        .collect()
}
