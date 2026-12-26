//! Checks a repository names for itself in `.herdr/verify.toml`: what they
//! are, which ones the user allowed, and how each run stands. Pure
//! bookkeeping; `exec` runs the commands and `place` finds the file.

pub(crate) mod exec;
pub(crate) mod place;
pub(crate) mod send_back;
#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::schema::{ChangedFile, Location, VerifyCheck, VerifyInfo, VerifyState};
use crate::tasks::TaskId;
use crate::terminal::TerminalId;

pub(crate) const DEFINITION_PATH: &str = ".herdr/verify.toml";
pub(crate) const MAX_DEFINITION_BYTES: u64 = 64 * 1024;
const MAX_CHECKS: usize = 20;
const MAX_GUARDS: usize = 50;
const DEFAULT_TIMEOUT_MINUTES: u64 = 10;
const MAX_TIMEOUT_MINUTES: u64 = 240;
/// Why a limit: a check can use every core, and the agents need some.
pub(crate) const MAX_RUNNING: usize = 4;
pub(crate) const FINISHED_RUNS_KEPT: usize = 200;
/// Allowed definitions kept over all repositories.
const APPROVALS_KEPT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Check {
    pub(crate) name: String,
    pub(crate) run: String,
    pub(crate) timeout_minutes: u64,
}

impl Check {
    pub(crate) fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_minutes * 60)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Definition {
    pub(crate) sha256: String,
    pub(crate) checks: Vec<Check>,
    /// Files and folders that decide what passing means, from the top.
    #[serde(default)]
    pub(crate) guards: Vec<String>,
    /// Start when an agent stops.
    #[serde(default)]
    pub(crate) auto: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefinitionFile {
    #[serde(default)]
    guards: Vec<String>,
    #[serde(default)]
    auto: bool,
    #[serde(default)]
    check: Vec<CheckEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckEntry {
    name: String,
    run: String,
    timeout_minutes: Option<u64>,
}

/// Why refused: the user allows what the screen shows, and these change or
/// hide what it shows.
fn is_deceptive(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{ad}' | '\u{34f}' | '\u{61c}'
            | '\u{115f}' | '\u{1160}' | '\u{180b}'..='\u{180f}' | '\u{2800}' | '\u{3164}'
            | '\u{ffa0}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0000}'..='\u{e0fff}')
}

/// Why no patterns: a pattern that matches nothing would guard nothing
/// without a word.
fn parse_guard(entry: &str) -> Result<String, String> {
    let guard = entry.trim().trim_end_matches('/');
    let plain = !guard.is_empty()
        && !guard.chars().any(|c| c == '\n' || is_deceptive(c))
        && !guard.contains(['*', '?', '\\'])
        && guard
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."));
    if plain {
        Ok(guard.to_owned())
    } else {
        Err(format!(
            "guard {entry:?} must be a file or folder below the top, without patterns"
        ))
    }
}

impl Definition {
    /// The files among `files` that decide what passing means. The definition
    /// itself is always one of them.
    pub(crate) fn guarded(&self, files: &[ChangedFile]) -> Vec<String> {
        files
            .iter()
            .filter(|file| {
                self.is_guard(&file.path)
                    || file.old_path.as_ref().is_some_and(|old| self.is_guard(old))
            })
            .map(|file| file.path.clone())
            .collect()
    }

    pub(crate) fn is_guard(&self, path: &str) -> bool {
        path == DEFINITION_PATH
            || self.guards.iter().any(|guard| {
                path.strip_prefix(guard.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
    }

    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_DEFINITION_BYTES {
            return Err(format!("larger than {} KiB", MAX_DEFINITION_BYTES / 1024));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_owned())?;
        let file: DefinitionFile =
            toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if file.check.is_empty() {
            return Err("it names no [[check]]".into());
        }
        if file.check.len() > MAX_CHECKS {
            return Err(format!("more than {MAX_CHECKS} checks"));
        }
        if file.guards.len() > MAX_GUARDS {
            return Err(format!("more than {MAX_GUARDS} guards"));
        }
        let guards = file
            .guards
            .iter()
            .map(|entry| parse_guard(entry))
            .collect::<Result<_, _>>()?;
        let mut names = HashSet::new();
        let mut checks = Vec::new();
        for entry in file.check {
            let name = entry.name.trim().to_owned();
            if name.is_empty() || name.contains('\n') || name.chars().any(is_deceptive) {
                return Err("a check needs a plain one-line name".into());
            }
            if entry.run.trim().is_empty() || entry.run.chars().any(is_deceptive) {
                return Err(format!(
                    "check {name:?} needs a command without control or invisible characters"
                ));
            }
            let timeout_minutes = entry.timeout_minutes.unwrap_or(DEFAULT_TIMEOUT_MINUTES);
            if !(1..=MAX_TIMEOUT_MINUTES).contains(&timeout_minutes) {
                return Err(format!(
                    "timeout_minutes of {name:?} must be 1 to {MAX_TIMEOUT_MINUTES}"
                ));
            }
            if !names.insert(name.clone()) {
                return Err(format!("two checks are named {name:?}"));
            }
            checks.push(Check {
                name,
                run: entry.run.trim().to_owned(),
                timeout_minutes,
            });
        }
        Ok(Self {
            sha256: format!("{:x}", Sha256::digest(bytes)),
            checks,
            guards,
            auto: file.auto,
        })
    }
}

/// A work tree and the repository it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub(crate) location: Location,
    pub(crate) top: String,
    /// The Git folder all work trees of the repository share.
    pub(crate) git_dir: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub(crate) struct VerifyId(u64);

impl VerifyId {
    pub(crate) fn public(self) -> String {
        format!("v_{}", self.0)
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        text.strip_prefix("v_")?.parse().ok().map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CheckResult {
    pub(crate) exit_code: Option<i32>,
    pub(crate) timed_out: bool,
    /// Why shared: every save copies the whole table.
    #[serde(with = "shared_text")]
    pub(crate) output: Arc<str>,
    pub(crate) truncated: bool,
}

mod shared_text {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(text: &Arc<str>, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(text)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<str>, D::Error> {
        String::deserialize(from).map(Arc::from)
    }
}

impl CheckResult {
    pub(crate) fn passed(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

/// Who asked for a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Asked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) terminal: Option<TerminalId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) shared_with: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) id: VerifyId,
    pub(crate) state: VerifyState,
    pub(crate) asked: Asked,
    pub(crate) place: Place,
    pub(crate) definition: Definition,
    /// One for each check that ended, in order.
    #[serde(default)]
    pub(crate) results: Vec<CheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    pub(crate) created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) finished_at_ms: Option<u64>,
    /// It passed, but files that decide what passes changed.
    #[serde(default)]
    pub(crate) guards_changed: bool,
    /// It passed, but whether such files changed could not be told.
    #[serde(default)]
    pub(crate) guards_unknown: bool,
    /// Files changed since, as far as Herdr looked.
    #[serde(default)]
    pub(crate) outdated: bool,
    /// The task that handed the failure back to an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sent_back: Option<TaskId>,
}

impl Run {
    /// The check that failed and what it did.
    pub(crate) fn failure(&self) -> Option<(&Check, &CheckResult)> {
        let result = self.results.last().filter(|result| !result.passed())?;
        Some((self.definition.checks.get(self.results.len() - 1)?, result))
    }

    /// `test exited with 1`.
    pub(crate) fn failure_text(&self) -> Option<String> {
        self.failure()
            .map(|(check, result)| match result.exit_code {
                Some(code) => format!("{} exited with {code}", check.name),
                None => format!("{} took too long", check.name),
            })
    }
}

/// Commands the user allowed, for every work tree of one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Approval {
    location: String,
    git_dir: String,
    definition: Definition,
}

impl Approval {
    fn is_for(&self, place: &Place) -> bool {
        self.location == place.location.id && self.git_dir == place.git_dir
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ending {
    pub(crate) state: VerifyState,
    pub(crate) tree: Option<String>,
    pub(crate) reason: Option<String>,
    pub(crate) guards_changed: bool,
    pub(crate) guards_unknown: bool,
}

impl Ending {
    pub(crate) fn stopped(reason: impl Into<String>) -> Self {
        Self {
            state: VerifyState::Stopped,
            tree: None,
            reason: Some(reason.into()),
            guards_changed: false,
            guards_unknown: false,
        }
    }
}

/// What a finished run saw, for a comparison with the files as they are now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Evidence {
    pub(crate) id: VerifyId,
    pub(crate) top: String,
    pub(crate) tree: String,
    /// `sha256` of the definition.
    pub(crate) definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Begun {
    /// This work tree already has a run that waits or runs.
    Existing(VerifyId),
    /// The caller starts the commands.
    Run(VerifyId),
    /// The user has to allow the commands first.
    Waiting(VerifyId),
    /// `MAX_RUNNING` runs are under way.
    Busy,
}

pub(crate) const VERIFY_FILE_VERSION: u32 = 1;

/// Runs and allowed commands, as kept in `verify.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VerifyTable {
    pub(crate) version: u32,
    next_id: u64,
    /// In id order.
    runs: VecDeque<Run>,
    /// The one allowed last comes last.
    approvals: VecDeque<Approval>,
}

impl Default for VerifyTable {
    fn default() -> Self {
        Self {
            version: VERIFY_FILE_VERSION,
            next_id: 1,
            runs: VecDeque::new(),
            approvals: VecDeque::new(),
        }
    }
}

impl VerifyTable {
    /// The table a new server starts with. Why the runs under way end: their
    /// commands stopped with the server that read their output.
    pub(crate) fn restarted(mut self, unix_ms: u64) -> Self {
        for run in &mut self.runs {
            if !run.state.is_finished() {
                run.state = VerifyState::Stopped;
                run.reason = Some("the server stopped before the checks finished".into());
                run.finished_at_ms = Some(unix_ms);
            }
        }
        self
    }

    pub(crate) fn get(&self, id: VerifyId) -> Option<&Run> {
        self.runs.iter().find(|run| run.id == id)
    }

    fn get_mut(&mut self, id: VerifyId) -> Option<&mut Run> {
        self.runs.iter_mut().find(|run| run.id == id)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Run> {
        self.runs.iter()
    }

    fn running(&self) -> usize {
        self.runs
            .iter()
            .filter(|run| run.state == VerifyState::Running)
            .count()
    }

    /// The runs on `location` that saw their files, the newest first.
    pub(crate) fn evidence(&self, location: &str) -> Vec<Evidence> {
        self.runs
            .iter()
            .rev()
            .filter(|run| run.state.is_finished() && run.place.location.id == location)
            .filter_map(|run| {
                Some(Evidence {
                    id: run.id,
                    top: run.place.top.clone(),
                    tree: run.tree.clone()?,
                    definition: run.definition.sha256.clone(),
                })
            })
            .collect()
    }

    /// The run that speaks for a work tree: the one under way, else the last
    /// that saw its files. `is_there` tells whether a run is of that tree.
    pub(crate) fn standing(&self, is_there: impl Fn(&Run) -> bool) -> Option<&Run> {
        let mut last = None;
        for run in self.runs.iter().rev().filter(|run| is_there(run)) {
            if !run.state.is_finished() {
                return Some(run);
            }
            if last.is_none() && run.tree.is_some() {
                last = Some(run);
            }
        }
        last
    }

    /// Keeps what a look at the files told. True when that is news.
    pub(crate) fn set_outdated(&mut self, id: VerifyId, outdated: bool) -> bool {
        self.get_mut(id)
            .is_some_and(|run| std::mem::replace(&mut run.outdated, outdated) != outdated)
    }

    pub(crate) fn set_sent_back(&mut self, id: VerifyId, task: Option<TaskId>) {
        if let Some(run) = self.get_mut(id) {
            run.sent_back = task;
        }
    }

    /// Whether any repository on `location` may start its checks by itself.
    pub(crate) fn has_auto(&self, location: &str) -> bool {
        self.approvals
            .iter()
            .any(|approval| approval.definition.auto && approval.location == location)
    }

    pub(crate) fn is_allowed(&self, place: &Place, definition: &Definition) -> bool {
        self.approvals.iter().any(|approval| {
            approval.is_for(place) && approval.definition.sha256 == definition.sha256
        })
    }

    pub(crate) fn begin(
        &mut self,
        asked: Asked,
        place: Place,
        definition: Definition,
        unix_ms: u64,
    ) -> Begun {
        if let Some(run) = self.runs.iter().find(|run| {
            !run.state.is_finished()
                && run.place.location.id == place.location.id
                && run.place.top == place.top
        }) {
            return Begun::Existing(run.id);
        }
        let allowed = self.is_allowed(&place, &definition);
        if allowed && self.running() >= MAX_RUNNING {
            return Begun::Busy;
        }
        let id = VerifyId(self.next_id);
        self.next_id += 1;
        self.runs.push_back(Run {
            id,
            state: if allowed {
                VerifyState::Running
            } else {
                VerifyState::Waiting
            },
            asked,
            place,
            definition,
            results: Vec::new(),
            tree: None,
            reason: None,
            created_at_ms: unix_ms,
            finished_at_ms: None,
            guards_changed: false,
            guards_unknown: false,
            outdated: false,
            sent_back: None,
        });
        if allowed {
            Begun::Run(id)
        } else {
            Begun::Waiting(id)
        }
    }

    /// The user allowed the commands `definition` names. Why the name: the
    /// screen they answered may show commands that changed since.
    pub(crate) fn allow(
        &mut self,
        id: VerifyId,
        definition: &str,
    ) -> Result<(), (&'static str, String)> {
        let running = self.running();
        let run = self
            .get_mut(id)
            .ok_or_else(|| ("verify_not_found", format!("no run {}", id.public())))?;
        if run.state != VerifyState::Waiting {
            return Err((
                "verify_not_waiting",
                format!("{} does not wait to be allowed", id.public()),
            ));
        }
        if run.definition.sha256 != definition {
            return Err((
                "verify_changed",
                "the commands changed; look at them again".into(),
            ));
        }
        if running >= MAX_RUNNING {
            return Err(busy());
        }
        run.state = VerifyState::Running;
        let approval = Approval {
            location: run.place.location.id.clone(),
            git_dir: run.place.git_dir.clone(),
            definition: run.definition.clone(),
        };
        self.approvals.retain(|kept| *kept != approval);
        self.approvals.push_back(approval);
        while self.approvals.len() > APPROVALS_KEPT {
            self.approvals.pop_front();
        }
        Ok(())
    }

    /// Takes the file as it is after the user allowed it. False when it
    /// changed meanwhile, so the run waits again.
    pub(crate) fn confirm(&mut self, id: VerifyId, place: Place, definition: Definition) -> bool {
        let allowed = self.is_allowed(&place, &definition);
        let Some(run) = self.get_mut(id) else {
            return false;
        };
        if run.state != VerifyState::Running {
            return false;
        }
        run.place = place;
        run.definition = definition;
        if !allowed {
            run.state = VerifyState::Waiting;
        }
        allowed
    }

    pub(crate) fn add_result(&mut self, id: VerifyId, result: CheckResult) {
        if let Some(run) = self.get_mut(id).filter(|run| !run.state.is_finished()) {
            run.results.push(result);
        }
    }

    pub(crate) fn finish(&mut self, id: VerifyId, ending: Ending, unix_ms: u64) {
        let Some(run) = self.get_mut(id).filter(|run| !run.state.is_finished()) else {
            return;
        };
        run.state = ending.state;
        run.tree = ending.tree;
        run.reason = ending.reason;
        run.guards_changed = ending.guards_changed;
        run.guards_unknown = ending.guards_unknown;
        run.finished_at_ms = Some(unix_ms);
        let finished = self
            .runs
            .iter()
            .filter(|run| run.state.is_finished())
            .count();
        for _ in FINISHED_RUNS_KEPT..finished {
            if let Some(oldest) = self.runs.iter().position(|run| run.state.is_finished()) {
                self.runs.remove(oldest);
            }
        }
    }

    /// What the API tells about a run. `pane_id` is where it was asked for.
    pub(crate) fn info(&self, run: &Run, pane_id: Option<String>, output: bool) -> VerifyInfo {
        let known = self
            .approvals
            .iter()
            .rev()
            .find(|approval| approval.is_for(&run.place));
        let is_new = |check: &Check| {
            known.is_some_and(|known| {
                !known
                    .definition
                    .checks
                    .iter()
                    .any(|allowed| allowed.name == check.name && allowed.run == check.run)
            })
        };
        let differs = |part: fn(&Definition, &Definition) -> bool| {
            run.state == VerifyState::Waiting
                && known.is_some_and(|known| part(&known.definition, &run.definition))
        };
        VerifyInfo {
            verify_id: run.id.public(),
            state: run.state,
            task_id: run.asked.task.clone(),
            pane_id,
            location: run.place.location.clone(),
            top: run.place.top.clone(),
            definition: run.definition.sha256.clone(),
            tree: run.tree.clone(),
            shared_with: run.asked.shared_with.clone(),
            checks: run
                .definition
                .checks
                .iter()
                .enumerate()
                .map(|(index, check)| {
                    let result = run.results.get(index);
                    VerifyCheck {
                        name: check.name.clone(),
                        run: check.run.clone(),
                        changed: run.state == VerifyState::Waiting && is_new(check),
                        exit_code: result.and_then(|result| result.exit_code),
                        timed_out: result.is_some_and(|result| result.timed_out),
                        output: result
                            .filter(|_| output)
                            .map(|result| result.output.to_string()),
                        output_truncated: result.is_some_and(|result| result.truncated),
                    }
                })
                .collect(),
            guards: run.definition.guards.clone(),
            guards_changed: differs(|known, now| known.guards != now.guards),
            auto: run.definition.auto,
            auto_changed: differs(|known, now| known.auto != now.auto),
            reason: run.reason.clone(),
            created_at_ms: run.created_at_ms,
            finished_at_ms: run.finished_at_ms,
        }
    }
}

pub(crate) fn busy() -> (&'static str, String) {
    (
        "verify_busy",
        format!("{MAX_RUNNING} runs are under way; retry when one ends"),
    )
}
