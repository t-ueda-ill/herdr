//! The result `herdr update --json` prints on stdout, shared with the
//! desktop client that runs the update on another machine.
//!
//! Why a report instead of the exit status: a failed live handoff leaves the
//! update installed and exits 0, and each running session can end its own
//! way. The client shows these outcomes instead of guessing them from the
//! server's version afterwards.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReport {
    pub status: UpdateStatus,
    /// The herdr version installed when the command ended.
    pub version: Option<String>,
    /// The command a package manager install updates with instead.
    pub install_command: Option<String>,
    /// Whether this machine can hand running panes to a new server.
    pub live_handoff: bool,
    pub sessions: Vec<SessionUpdate>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    Updated,
    UpToDate,
    /// A newer release was found but not installed, since a running
    /// session had to stop first and nobody agreed.
    Deferred,
    /// A package manager owns the install, which refuses `herdr update`.
    Managed,
    Failed,
    /// A status from a newer herdr.
    #[serde(other)]
    Other,
}

/// How one running session or server came through the update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUpdate {
    pub session: String,
    /// The version the server ran before the update.
    pub previous_version: Option<String>,
    pub outcome: SessionOutcome,
    /// Why the handoff failed, when it did.
    pub error: Option<String>,
    /// What to run on that machine to finish the update by hand.
    pub recovery_command: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionOutcome {
    CompatibleServerKept,
    RestartDeferred,
    Stopped,
    LiveHandoffComplete,
    FailedHandoffOldServerKept,
    FailedHandoffOldServerStopped,
    FailedHandoffNoServer,
    FailedHandoffUnknown,
    /// An outcome from a newer herdr.
    #[serde(other)]
    Other,
}

impl SessionOutcome {
    /// Whether the session does not run the installed herdr with its panes.
    pub fn failed(self) -> bool {
        !matches!(self, Self::CompatibleServerKept | Self::LiveHandoffComplete)
    }
}

/// What a finished `herdr update` did, before it becomes a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRun {
    pub version: String,
    /// `Updated`, `UpToDate` or `Deferred`.
    pub status: UpdateStatus,
    pub sessions: Vec<SessionUpdate>,
}

/// The report for a run that ended with `result`. `install_command` is how
/// this install updates; `live_handoff` whether this machine can hand off.
pub fn report(
    result: Result<UpdateRun, String>,
    install_command: &str,
    live_handoff: bool,
) -> UpdateReport {
    let base = UpdateReport {
        status: UpdateStatus::Failed,
        version: None,
        install_command: None,
        live_handoff,
        sessions: Vec::new(),
        error: None,
    };
    match result {
        Ok(run) => UpdateReport {
            status: run.status,
            version: Some(run.version),
            sessions: run.sessions,
            ..base
        },
        // Why by the message: `self_update` refuses managed installs with
        // this prefix, which `herdr update` already prints apart.
        Err(error) if error.starts_with(MANAGED_PREFIX) => UpdateReport {
            status: UpdateStatus::Managed,
            install_command: Some(install_command.to_owned()),
            error: Some(error),
            ..base
        },
        Err(error) => UpdateReport {
            error: Some(error),
            ..base
        },
    }
}

/// How `herdr update` starts its refusal of a package manager install.
pub const MANAGED_PREFIX: &str = "self-update is disabled";

#[cfg(test)]
mod tests {
    use super::*;

    fn handed_off() -> SessionUpdate {
        SessionUpdate {
            session: "work".into(),
            previous_version: Some("0.9.517".into()),
            outcome: SessionOutcome::LiveHandoffComplete,
            error: None,
            recovery_command: None,
        }
    }

    #[test]
    fn the_report_names_each_field_and_outcome_in_snake_case() {
        let report = report(
            Ok(UpdateRun {
                version: "0.9.518".into(),
                status: UpdateStatus::Updated,
                sessions: vec![handed_off()],
            }),
            "herdr update",
            true,
        );
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({
                "status": "updated",
                "version": "0.9.518",
                "install_command": null,
                "live_handoff": true,
                "sessions": [{
                    "session": "work",
                    "previous_version": "0.9.517",
                    "outcome": "live_handoff_complete",
                    "error": null,
                    "recovery_command": null,
                }],
                "error": null,
            })
        );
    }

    #[test]
    fn a_current_install_reports_its_version_without_sessions() {
        let report = report(
            Ok(UpdateRun {
                version: "0.9.518".into(),
                status: UpdateStatus::UpToDate,
                sessions: Vec::new(),
            }),
            "herdr update",
            false,
        );
        assert_eq!(report.status, UpdateStatus::UpToDate);
        assert_eq!(report.version.as_deref(), Some("0.9.518"));
        assert!(!report.live_handoff);
    }

    #[test]
    fn a_package_manager_install_reports_its_own_command() {
        let report = report(
            Err("self-update is disabled for Homebrew installs; run `brew upgrade herdr`".into()),
            "brew update && brew upgrade herdr",
            true,
        );
        assert_eq!(report.status, UpdateStatus::Managed);
        assert_eq!(
            report.install_command.as_deref(),
            Some("brew update && brew upgrade herdr")
        );
        assert!(report.error.is_some());
    }

    #[test]
    fn an_update_put_off_for_a_running_session_is_not_reported_current() {
        let report = report(
            Ok(UpdateRun {
                version: "0.9.517".into(),
                status: UpdateStatus::Deferred,
                sessions: Vec::new(),
            }),
            "herdr update",
            true,
        );
        assert_eq!(report.status, UpdateStatus::Deferred);
        assert_eq!(report.version.as_deref(), Some("0.9.517"));
    }

    #[test]
    fn an_error_reports_a_failure_with_its_reason() {
        let report = report(Err("download failed".into()), "herdr update", true);
        assert_eq!(report.status, UpdateStatus::Failed);
        assert_eq!(report.error.as_deref(), Some("download failed"));
        assert_eq!(report.install_command, None);
        assert!(report.sessions.is_empty());
    }

    #[test]
    fn values_from_a_newer_herdr_still_read() {
        let session: SessionUpdate = serde_json::from_value(serde_json::json!({
            "session": "work",
            "previous_version": null,
            "outcome": "something_new",
            "error": null,
            "recovery_command": null,
        }))
        .unwrap();
        assert_eq!(session.outcome, SessionOutcome::Other);
    }

    #[test]
    fn only_sessions_left_without_the_installed_herdr_and_their_panes_failed() {
        for outcome in [
            SessionOutcome::CompatibleServerKept,
            SessionOutcome::LiveHandoffComplete,
        ] {
            assert!(!outcome.failed(), "{outcome:?}");
        }
        for outcome in [
            SessionOutcome::RestartDeferred,
            SessionOutcome::Stopped,
            SessionOutcome::FailedHandoffOldServerKept,
            SessionOutcome::FailedHandoffOldServerStopped,
            SessionOutcome::FailedHandoffNoServer,
            SessionOutcome::FailedHandoffUnknown,
            SessionOutcome::Other,
        ] {
            assert!(outcome.failed(), "{outcome:?}");
        }
    }
}
