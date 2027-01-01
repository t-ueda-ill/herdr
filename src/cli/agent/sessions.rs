//! `herdr agent sessions`: the sessions agents keep where Herdr has panes.

use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::api::schema::{
    AgentSessionListParams, AgentSessionMarkParams, AgentSessionOpenParams, AgentSessionRow,
    Location, Method, Request,
};

#[derive(Debug, PartialEq)]
pub(crate) enum Operation {
    List {
        location: Option<String>,
        stopped: bool,
        favorites: bool,
    },
    Favorite {
        session: Named,
        favorite: bool,
    },
    Open {
        session: Named,
        focus: bool,
    },
}

/// A session as the user names it.
#[derive(Debug, PartialEq)]
pub(crate) struct Named {
    id: String,
    location: Option<String>,
}

fn location() -> Arg {
    Arg::new("location")
        .long("location")
        .value_name("LOCATION")
        .help("Only sessions kept there: local, ssh:HOST, container:REF, or ssh:HOST/container:REF")
}

fn session() -> Arg {
    Arg::new("session").value_name("SESSION_ID").required(true)
}

fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

pub(crate) fn command() -> Command {
    Command::new("sessions")
        .about("List and open the sessions agents keep where Herdr has panes")
        .subcommand_required(true)
        .subcommand(
            Command::new("list")
                .about("Print the sessions of the last 30 days as JSON, the last active first")
                .arg(location())
                .arg(flag("stopped", "Only sessions that stopped half way"))
                .arg(flag("favorites", "Only favorites")),
        )
        .subcommand(
            Command::new("favorite")
                .about("Mark a session as a favorite")
                .arg(session())
                .arg(location())
                .arg(flag("remove", "Remove the mark")),
        )
        .subcommand(
            Command::new("open")
                .about("Show the pane that has a session, or resume it in a new tab")
                .arg(session())
                .arg(location())
                .arg(flag("no-focus", "Leave the focus where it is")),
        )
}

pub(crate) fn from_matches(matches: &ArgMatches) -> Option<Operation> {
    let (name, matches) = matches.subcommand()?;
    let value = |name: &str| matches.get_one::<String>(name).cloned();
    let named = || Named {
        id: value("session").unwrap_or_default(),
        location: value("location"),
    };
    Some(match name {
        "favorite" => Operation::Favorite {
            session: named(),
            favorite: !matches.get_flag("remove"),
        },
        "open" => Operation::Open {
            session: named(),
            focus: !matches.get_flag("no-focus"),
        },
        _ => Operation::List {
            location: value("location"),
            stopped: matches.get_flag("stopped"),
            favorites: matches.get_flag("favorites"),
        },
    })
}

fn send(method: Method) -> std::io::Result<serde_json::Value> {
    crate::cli::send_request(&Request {
        id: "cli:agent:sessions".into(),
        method,
    })
}

fn rows(response: &serde_json::Value) -> Vec<AgentSessionRow> {
    serde_json::from_value(response["result"]["sessions"].clone()).unwrap_or_default()
}

/// The one session that is meant; the error tells what to add.
fn pick(rows: Vec<AgentSessionRow>, named: &Named) -> Result<AgentSessionRow, String> {
    let mut rows = rows.into_iter().filter(|row| {
        row.session_id == named.id
            && named
                .location
                .as_ref()
                .is_none_or(|location| *location == row.location)
    });
    let Some(row) = rows.next() else {
        return Err(format!("no agent session {}", named.id));
    };
    match rows.next() {
        None => Ok(row),
        Some(other) => Err(format!(
            "{} is kept at {} and {}; add --location",
            named.id, row.location, other.location
        )),
    }
}

fn with_session(
    named: &Named,
    method: impl FnOnce(AgentSessionRow) -> Method,
) -> std::io::Result<i32> {
    let listed = send(Method::AgentSessionsList(AgentSessionListParams::default()))?;
    if listed.get("error").is_some() {
        return crate::cli::print_response(&listed);
    }
    match pick(rows(&listed), named) {
        Ok(row) => crate::cli::print_response(&send(method(row))?),
        Err(message) => {
            eprintln!("{message}");
            Ok(1)
        }
    }
}

pub(super) fn run(operation: Operation) -> std::io::Result<i32> {
    match operation {
        Operation::List {
            location,
            stopped,
            favorites,
        } => {
            let mut response = send(Method::AgentSessionsList(AgentSessionListParams::default()))?;
            if response.get("error").is_none() {
                let kept: Vec<_> = rows(&response)
                    .into_iter()
                    .filter(|row| {
                        location
                            .as_deref()
                            .is_none_or(|filter| Location::id_matches(&row.location, filter))
                            && (!stopped || row.state.is_stopped() && !row.dismissed)
                            && (!favorites || row.favorite)
                    })
                    .collect();
                response["result"]["sessions"] = serde_json::to_value(kept)?;
            }
            crate::cli::print_response(&response)
        }
        Operation::Favorite { session, favorite } => with_session(&session, |row| {
            Method::AgentSessionsMark(AgentSessionMarkParams {
                agent: row.agent,
                session_id: row.session_id,
                location: row.location,
                favorite: Some(favorite),
                dismissed: None,
            })
        }),
        Operation::Open { session, focus } => with_session(&session, |row| {
            Method::AgentSessionsOpen(AgentSessionOpenParams {
                agent: row.agent,
                session_id: row.session_id,
                location: row.location,
                focus,
            })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Option<Operation> {
        let args = std::iter::once("sessions").chain(args.iter().copied());
        from_matches(&command().try_get_matches_from(args).ok()?)
    }

    fn row(id: &str, location: &str) -> AgentSessionRow {
        serde_json::from_value(serde_json::json!({
            "agent": "claude", "session_id": id, "location": location,
            "title": "t", "last_active_at": 1, "state": "ended",
        }))
        .unwrap()
    }

    #[test]
    fn the_commands_read_their_options() {
        let named = || Named {
            id: "a".into(),
            location: None,
        };
        assert_eq!(
            parse(&["favorite", "a", "--remove"]),
            Some(Operation::Favorite {
                session: named(),
                favorite: false
            })
        );
        assert_eq!(
            parse(&["open", "a"]),
            Some(Operation::Open {
                session: named(),
                focus: true
            })
        );
        assert_eq!(
            parse(&["list", "--stopped", "--location", "local"]),
            Some(Operation::List {
                location: Some("local".into()),
                stopped: true,
                favorites: false
            })
        );
        assert_eq!(parse(&["open"]), None);
    }

    #[test]
    fn a_session_kept_in_two_places_needs_its_location() {
        let rows = || vec![row("a", "local"), row("a", "ssh:devbox"), row("b", "local")];
        let named = |id: &str, location: Option<&str>| Named {
            id: id.into(),
            location: location.map(str::to_owned),
        };
        assert!(pick(rows(), &named("a", None))
            .unwrap_err()
            .contains("--location"));
        let picked = pick(rows(), &named("a", Some("ssh:devbox"))).unwrap();
        assert_eq!(picked.location, "ssh:devbox");
        assert!(pick(rows(), &named("b", None)).is_ok());
        assert!(pick(rows(), &named("c", None)).is_err());
    }
}
