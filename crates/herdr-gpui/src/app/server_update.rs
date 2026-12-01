//! What a machine's `herdr update --handoff --json` said, as the card shows
//! it. Why the CLI's report and not a status read afterwards: only the CLI
//! knows how each session's handoff ended, and a status read races the
//! reconnects that start servers.

use herdr::update_report::{SessionOutcome, SessionUpdate, UpdateReport, UpdateStatus};

/// How a run of `herdr update --handoff --json` ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UpdateAnswer {
    Finished(Result<(), String>),
    /// The machine's herdr predates `--json`; run the update without it.
    NoReport,
}

/// What a session's server told this window about itself on connecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum KnownServer {
    Runs(String),
    /// It turned the window away, so it runs another herdr.
    Incompatible,
    /// It has not answered since the window opened.
    Unknown,
}

/// What a link knows of its server: the version from its welcome while
/// `connected`, whether the server turned it away, or nothing.
pub(super) fn known_server(
    version: Option<&str>,
    connected: bool,
    incompatible: bool,
) -> KnownServer {
    match version {
        _ if incompatible => KnownServer::Incompatible,
        Some(version) if connected => KnownServer::Runs(version.to_owned()),
        _ => KnownServer::Unknown,
    }
}

/// What the update's output says. `after_marker`: whether the ready marker
/// comes before the report. `known` holds each session this window shows on
/// the machine, with the version its server reported on connecting.
pub(super) fn read_update(
    output: &std::process::Output,
    after_marker: bool,
    known: &[(String, KnownServer)],
) -> UpdateAnswer {
    let mut stdout = output.stdout.as_slice();
    if after_marker && crate::connection::skip_to_ready_marker(&mut stdout).is_err() {
        stdout = &[];
    }
    // Why the last line: the report is the only line herdr prints on stdout,
    // but a shell profile without the marker may print before it.
    let report = String::from_utf8_lossy(stdout)
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str::<UpdateReport>(line).ok());
    match report {
        Some(report) => UpdateAnswer::Finished(report_outcome(&report, known)),
        None if refuses_json(output) => UpdateAnswer::NoReport,
        None => UpdateAnswer::Finished(Err(super::overlay::update_failure(
            &output.stdout,
            &output.stderr,
        ))),
    }
}

/// Whether an older herdr turned `--json` away before doing anything.
fn refuses_json(output: &std::process::Output) -> bool {
    !output.status.success()
        && String::from_utf8_lossy(&output.stderr)
            .lines()
            .any(|line| line.trim() == "unknown update option: --json")
}

/// The card's outcome for `report`.
pub(super) fn report_outcome(
    report: &UpdateReport,
    known: &[(String, KnownServer)],
) -> Result<(), String> {
    let version = report.version.as_deref().unwrap_or("the installed herdr");
    match report.status {
        UpdateStatus::Updated if !report.live_handoff => Err(format!(
            "herdr {version} was installed. Restart the server on that machine to use it."
        )),
        UpdateStatus::Updated => {
            let failures: Vec<String> = report
                .sessions
                .iter()
                .filter(|session| session.outcome.failed())
                .map(session_failure)
                .collect();
            if failures.is_empty() {
                Ok(())
            } else {
                Err(failures.join("\n"))
            }
        }
        // Why the versions from connecting: a current install leaves the
        // servers as they are, and the report then names none of them.
        UpdateStatus::UpToDate => {
            let stale: Vec<String> = known
                .iter()
                .filter_map(|(session, server)| match server {
                    KnownServer::Runs(running) if Some(running.as_str()) == report.version.as_deref() => None,
                    KnownServer::Runs(_) | KnownServer::Incompatible if report.live_handoff => Some(format!(
                        "{session}: run herdr --session {} server live-handoff --import-exe \"$(command -v herdr)\" on that machine to switch to herdr {version}.",
                        crate::connection::shell_word(session)
                    )),
                    KnownServer::Runs(_) | KnownServer::Incompatible => Some(format!(
                        "{session}: Restart its server on that machine to use herdr {version}."
                    )),
                    KnownServer::Unknown => Some(format!(
                        "{session}: run herdr --session {} status server on that machine to check whether it runs herdr {version}.",
                        crate::connection::shell_word(session)
                    )),
                })
                .collect();
            if stale.is_empty() {
                Ok(())
            } else {
                Err(stale.join("\n"))
            }
        }
        UpdateStatus::Deferred => Err(format!(
            "herdr {version} was not installed, since a running session had to stop first."
        )),
        UpdateStatus::Managed => Err(format!(
            "This herdr was installed by a package manager. Run {} on that machine, then reconnect.",
            report.install_command.as_deref().unwrap_or("its package manager's update")
        )),
        UpdateStatus::Failed => Err(report
            .error
            .clone()
            .unwrap_or_else(|| "herdr update failed".into())),
        UpdateStatus::Other => Err(
            "herdr update ended in a way this window does not know. Run herdr status server on that machine to check."
                .into(),
        ),
    }
}

/// One line for a session the update left without the installed herdr.
fn session_failure(session: &SessionUpdate) -> String {
    let what = match session.outcome {
        SessionOutcome::RestartDeferred => "the server keeps running the old herdr",
        SessionOutcome::Stopped => "the server was stopped",
        SessionOutcome::FailedHandoffOldServerKept => {
            "the handoff failed, and the old server keeps running"
        }
        SessionOutcome::FailedHandoffOldServerStopped => {
            "the handoff failed, and the old server stopped"
        }
        SessionOutcome::FailedHandoffNoServer => "the handoff failed, and no server runs",
        SessionOutcome::FailedHandoffUnknown | SessionOutcome::Other => {
            "the handoff did not finish as expected"
        }
        SessionOutcome::CompatibleServerKept | SessionOutcome::LiveHandoffComplete => "updated",
    };
    let mut line = format!("{}: {what}", session.session);
    if let Some(error) = &session.error {
        line.push_str(&format!(" ({error})"));
    }
    line.push('.');
    if let Some(command) = &session.recovery_command {
        line.push_str(&format!(" Run {command} on that machine."));
    }
    line
}

/// The outcome of the update rerun without `--json` for an older herdr.
pub(super) fn unreported_outcome(output: &std::process::Output) -> Result<(), String> {
    if output.status.success() {
        Err("This herdr does not report how the update went. Run herdr status server on that machine to check.".into())
    } else {
        Err(super::overlay::update_failure(
            &output.stdout,
            &output.stderr,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(code: i32, stdout: &str, stderr: &str) -> std::process::Output {
        #[cfg(unix)]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        };
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code as u32)
        };
        std::process::Output {
            status,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    fn report(status: UpdateStatus, sessions: Vec<SessionUpdate>) -> UpdateReport {
        UpdateReport {
            status,
            version: Some("0.9.518".into()),
            install_command: None,
            live_handoff: true,
            sessions,
            error: None,
        }
    }

    fn session(name: &str, outcome: SessionOutcome, recovery: Option<&str>) -> SessionUpdate {
        SessionUpdate {
            session: name.into(),
            previous_version: Some("0.9.517".into()),
            outcome,
            error: None,
            recovery_command: recovery.map(str::to_owned),
        }
    }

    fn json(report: &UpdateReport) -> String {
        serde_json::to_string(report).unwrap()
    }

    #[test]
    fn an_update_that_handed_off_every_session_succeeds() {
        let done = report(
            UpdateStatus::Updated,
            vec![session("work", SessionOutcome::LiveHandoffComplete, None)],
        );
        assert_eq!(report_outcome(&done, &[]), Ok(()));
    }

    #[test]
    fn a_failed_handoff_names_the_session_and_the_command_that_finishes_it() {
        let mut stuck = session(
            "work",
            SessionOutcome::FailedHandoffOldServerKept,
            Some("herdr --session work server live-handoff --import-exe '/x'"),
        );
        stuck.error = Some("timed out".into());
        let done = report(
            UpdateStatus::Updated,
            vec![
                session("calm", SessionOutcome::LiveHandoffComplete, None),
                stuck,
            ],
        );
        let Err(why) = report_outcome(&done, &[]) else {
            panic!("one session still runs the old server");
        };
        assert!(why.contains("work"), "{why}");
        assert!(why.contains("timed out"), "{why}");
        assert!(
            why.contains("herdr --session work server live-handoff --import-exe '/x'"),
            "{why}"
        );
        assert!(!why.contains("calm"), "{why}");
    }

    #[test]
    fn an_update_that_could_not_hand_off_asks_for_a_restart() {
        let mut done = report(UpdateStatus::Updated, Vec::new());
        done.live_handoff = false;
        let Err(why) = report_outcome(&done, &[]) else {
            panic!("the server still runs the old herdr");
        };
        assert!(why.contains("0.9.518"), "{why}");
    }

    #[test]
    fn a_current_install_succeeds_only_when_the_servers_run_it() {
        let current = report(UpdateStatus::UpToDate, Vec::new());
        assert_eq!(
            report_outcome(
                &current,
                &[("work".into(), KnownServer::Runs("0.9.518".into()))]
            ),
            Ok(())
        );
        let Err(why) = report_outcome(
            &current,
            &[
                ("work".into(), KnownServer::Runs("0.9.518".into())),
                ("a b".into(), KnownServer::Runs("0.9.517".into())),
            ],
        ) else {
            panic!("a server still runs an older herdr");
        };
        assert!(
            why.contains(
                "herdr --session 'a b' server live-handoff --import-exe \"$(command -v herdr)\""
            ),
            "{why}: the old server's own path may be gone after the install"
        );
        assert!(!why.contains("--session work"), "{why}");
        let Err(why) = report_outcome(&current, &[("work".into(), KnownServer::Incompatible)])
        else {
            panic!("a server that turned the window away runs another herdr");
        };
        assert!(why.contains("server live-handoff"), "{why}");
        let Err(why) = report_outcome(&current, &[("work".into(), KnownServer::Unknown)]) else {
            panic!("a server that never answered may run an older herdr");
        };
        assert!(why.contains("status server"), "{why}");
        let mut no_handoff = current.clone();
        no_handoff.live_handoff = false;
        let Err(why) = report_outcome(
            &no_handoff,
            &[("work".into(), KnownServer::Runs("0.9.517".into()))],
        ) else {
            panic!("a server still runs an older herdr");
        };
        assert!(!why.contains("live-handoff"), "{why}");
        assert!(why.contains("Restart"), "{why}");
    }

    #[test]
    fn only_a_live_connection_vouches_for_the_server_version() {
        assert_eq!(
            known_server(Some("0.9.517"), true, false),
            KnownServer::Runs("0.9.517".into())
        );
        assert_eq!(
            known_server(Some("0.9.517"), false, false),
            KnownServer::Unknown,
            "a link that went down keeps the version of a server that may be gone"
        );
        assert_eq!(known_server(None, false, true), KnownServer::Incompatible);
        assert_eq!(known_server(None, false, false), KnownServer::Unknown);
    }

    #[test]
    fn an_update_put_off_for_a_running_session_says_nothing_was_installed() {
        let Err(why) = report_outcome(&report(UpdateStatus::Deferred, Vec::new()), &[]) else {
            panic!("the new herdr was not installed");
        };
        assert!(why.contains("not installed"), "{why}");
    }

    #[test]
    fn a_package_manager_install_shows_its_own_command() {
        let mut managed = report(UpdateStatus::Managed, Vec::new());
        managed.install_command = Some("brew upgrade herdr".into());
        let Err(why) = report_outcome(&managed, &[]) else {
            panic!("nothing was updated");
        };
        assert!(why.contains("brew upgrade herdr"), "{why}");
    }

    #[test]
    fn a_failed_update_says_why() {
        let mut failed = report(UpdateStatus::Failed, Vec::new());
        failed.error = Some("download failed".into());
        let Err(why) = report_outcome(&failed, &[]) else {
            panic!("the update failed");
        };
        assert!(why.contains("download failed"), "{why}");
        assert!(report_outcome(&report(UpdateStatus::Other, Vec::new()), &[]).is_err());
    }

    #[test]
    fn the_report_is_read_after_the_marker_even_when_the_update_failed() {
        let mut failed = report(UpdateStatus::Failed, Vec::new());
        failed.error = Some("download failed".into());
        let printed = format!(
            "Welcome to dev\n\n{}\n{}\n",
            crate::connection::READY_MARKER,
            json(&failed)
        );
        let UpdateAnswer::Finished(Err(why)) = read_update(
            &output(1, &printed, "update failed: download failed\n"),
            true,
            &[],
        ) else {
            panic!("the report says the update failed");
        };
        assert!(why.contains("download failed"), "{why}");
        assert_eq!(
            read_update(
                &output(0, &json(&report(UpdateStatus::Updated, Vec::new())), ""),
                false,
                &[]
            ),
            UpdateAnswer::Finished(Ok(()))
        );
    }

    #[test]
    fn an_older_herdr_that_refuses_json_is_asked_again_without_it() {
        assert_eq!(
            read_update(
                &output(
                    2,
                    "",
                    "unknown update option: --json\nusage: herdr update [--handoff]\n"
                ),
                false,
                &[]
            ),
            UpdateAnswer::NoReport
        );
    }

    #[test]
    fn output_without_a_report_fails_by_its_last_line() {
        assert_eq!(
            read_update(&output(127, "", "sh: herdr: not found\n"), false, &[]),
            UpdateAnswer::Finished(Err("sh: herdr: not found".into()))
        );
    }

    #[test]
    fn an_update_without_a_report_cannot_count_as_a_success() {
        let Err(why) = unreported_outcome(&output(0, "installed 0.9.518\n", "")) else {
            panic!("an older herdr does not say how the handoff went");
        };
        assert!(why.contains("herdr status server"), "{why}");
        assert_eq!(
            unreported_outcome(&output(1, "", "update failed: offline\n")),
            Err("update failed: offline".into())
        );
    }
}
