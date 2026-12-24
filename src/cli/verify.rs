use std::time::Duration;

use clap::{Arg, ArgAction, ArgGroup, Command};

use crate::api::schema::{
    EmptyParams, Method, Request, VerifyInfo, VerifyRunParams, VerifyStanding, VerifyState,
    VerifyStatus, VerifyStatusParams, VerifyTarget,
};

const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
struct Operation {
    method: Method,
    /// Wait until the run ends.
    wait: bool,
}

fn run_id() -> Arg {
    Arg::new("verify_id").value_name("VERIFY_ID").required(true)
}

pub(crate) fn command() -> Command {
    Command::new("verify")
        .about("Run the checks of .herdr/verify.toml where an agent works")
        .subcommand_required(true)
        .subcommand(
            Command::new("run")
                .about("Start the checks and print the run as JSON")
                .after_help(
                    "New or changed commands wait until the user allows them in Herdr.\n\
                     With --wait, exits with 0 only when the run passed.",
                )
                .arg(
                    Arg::new("task")
                        .long("task")
                        .value_name("TASK_ID")
                        .help("Run where this task ran"),
                )
                .arg(
                    Arg::new("pane")
                        .long("pane")
                        .value_name("PANE_ID")
                        .help("Run in the work tree this pane is in"),
                )
                .group(
                    ArgGroup::new("subject")
                        .args(["task", "pane"])
                        .required(true),
                )
                .arg(
                    Arg::new("wait")
                        .long("wait")
                        .action(ArgAction::SetTrue)
                        .help("Wait until the run ends"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Print whether the last result still holds as JSON")
                .after_help("Exits with 0 only when the last run passed and no file changed since.")
                .arg(
                    Arg::new("task")
                        .long("task")
                        .value_name("TASK_ID")
                        .help("Look where this task ran"),
                )
                .arg(
                    Arg::new("pane")
                        .long("pane")
                        .value_name("PANE_ID")
                        .help("Look at the work tree this pane is in"),
                )
                .group(
                    ArgGroup::new("subject")
                        .args(["task", "pane"])
                        .required(true),
                ),
        )
        .subcommand(
            Command::new("get")
                .about("Print one run with what its checks wrote")
                .arg(run_id()),
        )
        .subcommand(Command::new("list").about("Print the runs, oldest first"))
        .subcommand(Command::new("cancel").about("Stop a run").arg(run_id()))
}

fn parse(args: &[String]) -> Result<Operation, clap::Error> {
    let matches = command()
        .bin_name("herdr verify")
        .try_get_matches_from(std::iter::once("verify".to_string()).chain(args.iter().cloned()))?;
    let Some((name, matches)) = matches.subcommand() else {
        return Err(command().error(
            clap::error::ErrorKind::MissingSubcommand,
            "missing verify command",
        ));
    };
    let value = |name: &str| matches.get_one::<String>(name).cloned();
    let target = || VerifyTarget {
        verify_id: value("verify_id").unwrap_or_default(),
    };
    Ok(match name {
        "run" => Operation {
            method: Method::VerifyRun(VerifyRunParams {
                task_id: value("task"),
                pane_id: value("pane"),
            }),
            wait: matches.get_flag("wait"),
        },
        "status" => Operation {
            method: Method::VerifyStatus(VerifyStatusParams {
                task_id: value("task"),
                pane_id: value("pane"),
            }),
            wait: false,
        },
        "get" => Operation {
            method: Method::VerifyGet(target()),
            wait: false,
        },
        "cancel" => Operation {
            method: Method::VerifyCancel(target()),
            wait: false,
        },
        _ => Operation {
            method: Method::VerifyList(EmptyParams {}),
            wait: false,
        },
    })
}

fn send(method: Method) -> std::io::Result<serde_json::Value> {
    super::send_request(&Request {
        id: "cli:verify".into(),
        method,
    })
}

fn run_of(response: &serde_json::Value) -> Option<VerifyInfo> {
    serde_json::from_value(response["result"]["verify"].clone()).ok()
}

/// The last run passed, and the files are as it saw them.
fn holds(response: &serde_json::Value) -> bool {
    serde_json::from_value::<VerifyStatus>(response["result"]["status"].clone()).is_ok_and(
        |status| {
            status.standing == VerifyStanding::Current
                && status
                    .verify
                    .is_some_and(|run| run.state == VerifyState::Passed)
        },
    )
}

/// Asks until the run ends. Why not one long request: a run can wait for the
/// user for hours.
fn wait(mut response: serde_json::Value) -> std::io::Result<i32> {
    let mut told = false;
    while let Some(run) = run_of(&response).filter(|run| !run.state.is_finished()) {
        if run.state == VerifyState::Waiting && !told {
            told = true;
            eprintln!(
                "{} waits until the user allows its commands in Herdr",
                run.verify_id
            );
        }
        std::thread::sleep(POLL);
        response = send(Method::VerifyGet(VerifyTarget {
            verify_id: run.verify_id,
        }))?;
    }
    let printed = super::print_response(&response)?;
    let passed = run_of(&response).is_some_and(|run| run.state == VerifyState::Passed);
    Ok(if printed == 0 && !passed { 1 } else { printed })
}

pub(super) fn run_verify_command(args: &[String]) -> std::io::Result<i32> {
    match parse(args) {
        Ok(operation) => {
            let asks_status = matches!(operation.method, Method::VerifyStatus(_));
            let response = send(operation.method)?;
            if asks_status {
                let printed = super::print_response(&response)?;
                Ok(if printed == 0 && !holds(&response) {
                    1
                } else {
                    printed
                })
            } else if operation.wait {
                wait(response)
            } else {
                super::print_response(&response)
            }
        }
        Err(error) => super::print_clap_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Operation, clap::Error> {
        parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn run_names_a_task_or_a_pane() {
        assert_eq!(
            parse_args(&["run", "--task", "t_1", "--wait"]).unwrap(),
            Operation {
                method: Method::VerifyRun(VerifyRunParams {
                    task_id: Some("t_1".into()),
                    pane_id: None,
                }),
                wait: true,
            }
        );
        assert!(parse_args(&["run"]).is_err());
        assert!(parse_args(&["run", "--task", "t_1", "--pane", "w1:p1"]).is_err());
    }

    #[test]
    fn only_a_passed_run_of_the_same_files_holds() {
        let holds = |standing: &str, state: &str| {
            super::holds(&serde_json::json!({"result": {"status": {
                "standing": standing,
                "guards_since": "head",
                "guards_changed": ["justfile"],
                "verify": {
                    "verify_id": "v_1", "state": state, "top": "/a", "definition": "aa",
                    "location": {"id": "local", "kind": "host"}, "checks": [], "created_at_ms": 1,
                },
            }}}))
        };

        assert!(holds("current", "passed"));
        assert!(!holds("current", "failed"));
        assert!(!holds("outdated", "passed"));
        assert!(!super::holds(&serde_json::json!({"result": {"status": {
            "standing": "none", "guards_since": "head",
        }}})));
    }

    #[test]
    fn there_is_no_command_to_allow_checks() {
        assert!(parse_args(&["allow", "v_1"]).is_err());
    }
}
