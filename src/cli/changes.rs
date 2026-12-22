use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command};

use crate::api::schema::{ChangesDiffParams, ChangesListParams, Method, Request};

/// The arguments that name a work tree, shared by both commands.
fn with_subject(command: Command) -> Command {
    command
        .arg(
            Arg::new("task")
                .long("task")
                .value_name("TASK_ID")
                .help("Compare with the work tree as it was when this task was sent"),
        )
        .arg(
            Arg::new("pane")
                .long("pane")
                .value_name("PANE_ID")
                .help("Compare with where the pane's branch left the default branch"),
        )
        .group(
            ArgGroup::new("subject")
                .args(["task", "pane"])
                .required(true),
        )
        .arg(
            Arg::new("trust")
                .long("trust-repository")
                .action(ArgAction::SetTrue)
                .help("Read a repository that belongs to another user"),
        )
}

fn point(name: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .value_name("ID")
        .required(true)
        .help("From the changes list answer")
}

pub(crate) fn command() -> Command {
    Command::new("changes")
        .about("Read what an agent changed, committed or not")
        .subcommand_required(true)
        .subcommand(with_subject(
            Command::new("list")
                .about("List changed files as JSON")
                .after_help("since tells what base is: task_start, branch_start, or head."),
        ))
        .subcommand(with_subject(
            Command::new("diff")
                .about("Show one changed file between base and now as JSON")
                .arg(point("base"))
                .arg(point("now"))
                .arg(
                    Arg::new("old_path")
                        .long("old-path")
                        .value_name("PATH")
                        .help("old_path of a renamed file"),
                )
                .arg(Arg::new("path").value_name("PATH").required(true)),
        ))
}

fn value(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.get_one::<String>(name).cloned()
}

fn parse(args: &[String]) -> Result<Method, clap::Error> {
    let matches = command()
        .bin_name("herdr changes")
        .try_get_matches_from(std::iter::once("changes".to_string()).chain(args.iter().cloned()))?;
    let Some((name, matches)) = matches.subcommand() else {
        return Err(command().error(
            clap::error::ErrorKind::MissingSubcommand,
            "missing changes command",
        ));
    };
    let task_id = value(matches, "task");
    let pane_id = value(matches, "pane");
    let trust_repository = matches.get_flag("trust");
    Ok(match name {
        "diff" => Method::ChangesDiff(ChangesDiffParams {
            task_id,
            pane_id,
            base: value(matches, "base").unwrap_or_default(),
            now: value(matches, "now").unwrap_or_default(),
            path: value(matches, "path").unwrap_or_default(),
            old_path: value(matches, "old_path"),
            trust_repository,
        }),
        _ => Method::ChangesList(ChangesListParams {
            task_id,
            pane_id,
            trust_repository,
        }),
    })
}

pub(super) fn run_changes_command(args: &[String]) -> std::io::Result<i32> {
    match parse(args) {
        Ok(method) => super::print_response(&super::send_request(&Request {
            id: "cli:changes".into(),
            method,
        })?),
        Err(error) => super::print_clap_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Method, clap::Error> {
        parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn list_names_a_task_or_a_pane() {
        assert_eq!(
            parse_args(&["list", "--task", "t_1"]).unwrap(),
            Method::ChangesList(ChangesListParams {
                task_id: Some("t_1".into()),
                ..Default::default()
            })
        );
        assert_eq!(
            parse_args(&["list", "--pane", "w1:p2", "--trust-repository"]).unwrap(),
            Method::ChangesList(ChangesListParams {
                pane_id: Some("w1:p2".into()),
                trust_repository: true,
                ..Default::default()
            })
        );
        assert!(parse_args(&["list"]).is_err());
        assert!(parse_args(&["list", "--task", "t_1", "--pane", "w1:p2"]).is_err());
    }

    #[test]
    fn diff_needs_both_points_and_a_path() {
        assert_eq!(
            parse_args(&[
                "diff",
                "--task",
                "t_1",
                "--base",
                "aa",
                "--now",
                "bb",
                "--old-path",
                "old.rs",
                "new.rs",
            ])
            .unwrap(),
            Method::ChangesDiff(ChangesDiffParams {
                task_id: Some("t_1".into()),
                base: "aa".into(),
                now: "bb".into(),
                path: "new.rs".into(),
                old_path: Some("old.rs".into()),
                ..Default::default()
            })
        );
        assert!(parse_args(&["diff", "--task", "t_1", "--base", "aa", "new.rs"]).is_err());
    }
}
