use super::marks::{MarkStore, SessionKey};
use super::*;

const NOW: u64 = 1_798_761_600_000; // 2027-01-01T00:00:00Z

fn claude(turn: &str, agents: &str) -> Session {
    let output = format!(
        "{agents}claude-file /h/.claude/projects/-w/abc-1.jsonl\n\
         title {{\"type\":\"ai-title\",\"aiTitle\":\"Fix login\"}}\n\
         prompt {{\"type\":\"last-prompt\",\"lastPrompt\":\"go on\"}}\n\
         turn {turn} \"timestamp\":\"2026-12-31T23:00:00.500Z\",\"cwd\":\"/w\",\"gitBranch\":\"main\",\"entrypoint\":\"cli\"\n\
         end\n"
    );
    parse(&output, &[], NOW).unwrap().remove(0)
}

fn codex(turn: &str, at: &str, running: bool) -> Session {
    let running = if running { "codex-running\n" } else { "" };
    let output = format!(
        "{running}codex-file /h/.codex/sessions/2026/12/31/rollout-x.jsonl\n\
         meta \"id\":\"01a2\",\"cwd\":\"/w\",\"branch\":\"dev\"\n\
         turn {turn} \"timestamp\":\"{at}\"\n\
         codex-first {{\"session_id\":\"01a2\",\"ts\":1,\"text\":\"tidy the tables\"}}\n\
         codex-last {{\"session_id\":\"01a2\",\"ts\":2,\"text\":\"and the index\"}}\n\
         end\n"
    );
    parse(&output, &[], NOW).unwrap().remove(0)
}

const NO_AGENTS: &str = "claude-agents []\n";

#[test]
fn a_claude_session_has_what_its_record_tells() {
    let session = claude("answered", NO_AGENTS);

    assert_eq!(session.id, "abc-1");
    assert_eq!(session.title, "Fix login");
    assert_eq!(session.last_active_ms, NOW - 3_600_000 + 500);
    assert_eq!(session.cwd.as_deref(), Some("/w"));
    assert_eq!(session.branch.as_deref(), Some("main"));
    assert_eq!(session.last_prompt.as_deref(), Some("go on"));
    assert_eq!(session.state, AgentSessionState::Ended);
    assert_eq!(session.command().unwrap(), ["claude", "--resume", "abc-1"]);
}

#[test]
fn a_claude_session_without_a_process_in_the_middle_of_a_turn_is_lost() {
    assert_eq!(claude("tool", NO_AGENTS).state, AgentSessionState::Lost);
    assert_eq!(claude("asked", NO_AGENTS).state, AgentSessionState::Lost);
}

#[test]
fn a_claude_session_is_not_called_lost_when_nothing_tells_its_process() {
    assert_eq!(claude("tool", "").state, AgentSessionState::Ended);
}

#[test]
fn a_stop_by_the_user_and_an_error_are_told_apart() {
    assert_eq!(
        claude("interrupted", "").state,
        AgentSessionState::Interrupted
    );
    assert_eq!(claude("error", "").state, AgentSessionState::Failed);
}

#[test]
fn a_running_claude_session_has_the_state_claude_reports() {
    let state = |status: &str| {
        claude(
            "tool",
            &format!(
                "claude-agents [{{\"sessionId\":\"abc-1\",\"pid\":7,\"status\":\"{status}\"}}]\n"
            ),
        )
    };
    assert_eq!(state("busy").state, AgentSessionState::Working);
    assert_eq!(state("waiting").state, AgentSessionState::Waiting);
    assert_eq!(state("idle").state, AgentSessionState::Ended);
    assert_eq!(state("idle").running, Some(true));
}

#[test]
fn a_background_claude_session_is_attached_to() {
    let session = claude(
        "answered",
        "claude-agents [{\"id\":\"1a2b\",\"sessionId\":\"abc-1\",\"state\":\"blocked\"}]\n",
    );
    assert_eq!(session.state, AgentSessionState::Waiting);
    assert_eq!(session.running, Some(false));
    assert_eq!(session.command().unwrap(), ["claude", "attach", "1a2b"]);
}

#[test]
fn a_codex_session_takes_its_words_from_the_history() {
    let session = codex("answered", "2026-12-31T23:00:00Z", true);
    assert_eq!(session.id, "01a2");
    assert_eq!(session.title, "tidy the tables");
    assert_eq!(session.last_prompt.as_deref(), Some("and the index"));
    assert_eq!(session.branch.as_deref(), Some("dev"));
    assert_eq!(session.state, AgentSessionState::Ended);
    assert_eq!(session.command().unwrap(), ["codex", "resume", "01a2"]);
}

#[test]
fn a_codex_session_that_ask_ai_started_is_left_out() {
    let ask = crate::assist::ask_line(
        std::path::Path::new("/tmp/herdr-assist-0c3af40d78ad2661161269cd34b12763/context.md"),
        "w1:p1",
    );
    let output = format!(
        "codex-file /s/rollout-x.jsonl\nmeta \"id\":\"01a2\",\"cwd\":\"/w\"\n\
         turn answered \"timestamp\":\"2026-12-31T23:00:00Z\"\n\
         codex-first {{\"session_id\":\"01a2\",\"ts\":1,\"text\":\"{ask}\"}}\nend\n"
    );
    assert_eq!(parse(&output, &[], NOW), Some(Vec::new()));
}

#[test]
fn an_open_codex_turn_is_lost_once_no_codex_runs_or_it_is_long_quiet() {
    let recent = "2026-12-31T23:59:00Z";
    assert_eq!(
        codex("asked", recent, true).state,
        AgentSessionState::Working
    );
    assert_eq!(codex("asked", recent, false).state, AgentSessionState::Lost);
    assert_eq!(
        codex("asked", "2026-12-30T00:00:00Z", true).state,
        AgentSessionState::Lost
    );
}

#[test]
fn a_session_is_called_running_only_where_something_tells() {
    let recent = "2026-12-31T23:59:00Z";
    assert_eq!(claude("answered", NO_AGENTS).running, Some(false));
    assert_eq!(claude("answered", "").running, None);
    assert_eq!(codex("asked", recent, true).running, Some(true));
    assert_eq!(codex("asked", "2026-12-31T23:00:00Z", true).running, None);
    assert_eq!(codex("answered", recent, true).running, None);
    assert_eq!(codex("answered", recent, false).running, Some(false));
}

#[test]
fn the_latest_session_comes_first() {
    let record = |id: &str, at: &str| {
        format!(
            "claude-file /p/{id}.jsonl\ntitle {{\"aiTitle\":\"{id}\"}}\nturn answered \"timestamp\":\"{at}\"\n"
        )
    };
    let output = [
        record("old", "2026-12-01T00:00:00Z"),
        record("new", "2026-12-31T00:00:00Z"),
        record("mid", "2026-12-15T00:00:00Z"),
        "end\n".into(),
    ]
    .concat();
    let ids: Vec<_> = parse(&output, &[], NOW)
        .unwrap()
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert_eq!(ids, ["new", "mid", "old"]);
}

#[test]
fn a_session_that_is_asked_for_is_kept_behind_many_newer_ones() {
    let mut output: String = (0..MAX_SESSIONS)
        .map(|at| format!("claude-file /p/n{at}.jsonl\ntitle {{\"aiTitle\":\"n\"}}\nturn answered \"timestamp\":\"2026-12-31T00:00:00Z\"\n"))
        .collect();
    output += "claude-file /p/old.jsonl\ntitle {\"aiTitle\":\"o\"}\nturn answered \"timestamp\":\"2026-12-01T00:00:00Z\"\nend\n";
    let has_old = |asked: &[String]| {
        let sessions = parse(&output, asked, NOW).unwrap();
        sessions.iter().any(|session| session.id == "old")
    };
    assert!(!has_old(&[]));
    assert!(has_old(&["old".into()]));
}

#[test]
fn a_resumed_codex_session_shows_its_newest_file() {
    let file = |at: &str, turn: &str| {
        format!("codex-file /s/rollout-{at}.jsonl\nmeta \"id\":\"01a2\",\"cwd\":\"/w\"\nturn {turn} \"timestamp\":\"{at}\"\n")
    };
    let output = file("2026-12-30T00:00:00Z", "answered")
        + &file("2026-12-31T00:00:00Z", "interrupted")
        + "codex-first {\"session_id\":\"01a2\",\"ts\":1,\"text\":\"tidy\"}\nend\n";
    let sessions = parse(&output, &[], NOW).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].state, AgentSessionState::Interrupted);
}

#[test]
fn output_that_was_cut_off_is_not_a_listing() {
    assert!(parse("claude-agents []\n", &[], NOW).is_none());
    assert_eq!(parse("end\n", &[], NOW), Some(Vec::new()));
}

#[test]
fn text_from_a_place_cannot_drive_the_terminal_or_a_shell() {
    let output = "claude-file /p/abc;rm -rf.jsonl\ntitle {\"aiTitle\":\"bad\"}\nturn answered \"timestamp\":\"2026-12-31T00:00:00Z\"\n\
         claude-file /p/ok.jsonl\ntitle {\"aiTitle\":\"a\\u001b[31m\\nb\"}\nweb {\"bridgeSessionId\":\"x/../y\"}\npr {\"prUrl\":\"javascript:1\"}\nturn answered \"timestamp\":\"2026-12-31T00:00:00Z\"\nend\n";
    let sessions = parse(output, &[], NOW).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title, "a [31m b");
    assert_eq!(sessions[0].web_url, None);
    assert_eq!(sessions[0].pr_url, None);
}

#[test]
fn a_json_string_that_was_cut_keeps_its_start() {
    assert_eq!(
        json_text(r#"{"t":"caf\u00e9 \"x\"","u":1}"#, "t").unwrap(),
        "café \"x\""
    );
    assert_eq!(json_text(r#"{"t":"one \ud83d\ude"#, "t").unwrap(), "one ");
    assert_eq!(json_text(r#"{"t":"one \"#, "t").unwrap(), "one ");
    assert_eq!(
        json_text("{\"t\":\"日本\u{fffd}\u{fffd}", "t").unwrap(),
        "日本"
    );
}

fn key(id: &str) -> SessionKey {
    SessionKey {
        location: "ssh:devbox".into(),
        agent: SessionAgent::Claude,
        id: id.into(),
    }
}

fn scratch() -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!(
            "herdr-session-marks-{}",
            crate::tasks::unguessable_name()
        ))
        .join("agent-sessions.json")
}

#[test]
fn marks_come_back_after_a_restart() {
    let path = scratch();
    MarkStore::open_at(path.clone())
        .change(&key("a"), NOW, |mark| {
            mark.favorite = true;
            mark.title = "Fix login".into();
        })
        .unwrap();
    let marks = MarkStore::open_at(path.clone()).snapshot();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());

    assert!(marks[&key("a")].favorite);
    assert_eq!(marks[&key("a")].title, "Fix login");
}

#[test]
fn a_mark_that_says_nothing_is_dropped() {
    let store = MarkStore::open(false);
    store
        .change(&key("a"), NOW, |mark| mark.favorite = true)
        .unwrap();
    store
        .change(&key("a"), NOW, |mark| mark.favorite = false)
        .unwrap();
    store
        .change(&key("b"), NOW, |mark| mark.dismissed_at = Some(1))
        .unwrap();
    assert!(store.snapshot().is_empty());
}

#[test]
fn a_file_that_cannot_be_used_is_kept() {
    let path = scratch();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let newer = r#"{"version":99,"sessions":[]}"#;
    std::fs::write(&path, newer).unwrap();
    let changed =
        MarkStore::open_at(path.clone()).change(&key("a"), NOW, |mark| mark.favorite = true);
    let left = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());

    assert!(changed.is_err());
    assert_eq!(left, newer);
}

/// The script against files as the agents write them, run by this host's shells.
#[cfg(unix)]
mod script {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct Home(PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Home {
        fn new() -> Self {
            let home = std::env::temp_dir().join(format!(
                "herdr-sessions-{}",
                crate::tasks::unguessable_name()
            ));
            std::fs::create_dir_all(&home).unwrap();
            Self(home)
        }

        fn write(&self, path: &str, content: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        }

        fn claude_answers(&self, json: &str) {
            let path = self.write(
                ".local/bin/claude",
                &format!("#!/bin/sh\ncat <<'X'\n{json}\nX\n"),
            );
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn sessions(&self) -> Vec<Session> {
            self.sessions_with(&[])
        }

        fn sessions_with(&self, ids: &[&str]) -> Vec<Session> {
            let output = std::process::Command::new("sh")
                .args(["-c", READ_SCRIPT, "sh", DAYS])
                .args(ids)
                .env_clear()
                .env("HOME", &self.0)
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stderr), "");
            parse(
                &String::from_utf8_lossy(&output.stdout),
                &ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>(),
                crate::tasks::unix_ms(),
            )
            .unwrap()
        }
    }

    fn said(kind: &str, more: &str) -> String {
        format!(
            r#"{{"parentUuid":null,"isSidechain":false,"type":"{kind}","message":{{"role":"{kind}",{more}}},"uuid":"u","timestamp":"2026-12-31T10:00:00.000Z","cwd":"/w/日本","gitBranch":"main","entrypoint":"cli"}}"#
        ) + "\n"
    }

    fn claude_record(last: &str) -> String {
        let title = r#"{"type":"ai-title","aiTitle":"CSV 取り込み","sessionId":"s"}"#;
        // A tool can print a record of its own.
        let quoted = said(
            "user",
            r#""content":[{"type":"tool_result","content":"{\"type\":\"ai-title\",\"aiTitle\":\"no\"}"}]"#,
        );
        format!("{title}\n{quoted}{last}")
    }

    #[test]
    fn a_claude_record_is_read() {
        let home = Home::new();
        home.write(
            ".claude/projects/-w/s1.jsonl",
            &claude_record(&said(
                "assistant",
                r#""stop_reason":"end_turn","content":[]"#,
            )),
        );
        home.write(
            ".claude/projects/-w/s1/subagents/agent-1.jsonl",
            &claude_record(""),
        );
        let sessions = home.sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "CSV 取り込み");
        assert_eq!(sessions[0].cwd.as_deref(), Some("/w/日本"));
        assert_eq!(sessions[0].state, AgentSessionState::Ended);
    }

    #[test]
    fn a_session_that_moved_is_resumed_where_it_started() {
        let home = Home::new();
        let moved = said("user", r#""content":"go""#).replace("/w/日本", "/w/app");
        let title = r#"{"type":"ai-title","aiTitle":"x"}"#;
        home.write(
            ".claude/projects/-w-app/s1.jsonl",
            &format!(
                "{moved}{title}\n{}",
                moved.replace("/w/app", "/w/app-trees/fix")
            ),
        );
        let session = home.sessions().remove(0);
        assert_eq!(session.cwd.as_deref(), Some("/w/app-trees/fix"));
        assert_eq!(session.start_cwd.as_deref(), Some("/w/app"));
    }

    #[test]
    fn an_old_session_is_read_only_when_it_is_asked_for() {
        let home = Home::new();
        let record = claude_record(&said("assistant", r#""stop_reason":"end_turn""#));
        for id in ["old", "kept"] {
            let path = home.write(&format!(".claude/projects/-w/{id}.jsonl"), &record);
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        assert!(home.sessions().is_empty());
        let sessions = home.sessions_with(&["other", "kept"]);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "kept");
    }

    #[test]
    fn the_last_turn_of_a_claude_record_tells_how_it_stopped() {
        let state = |last: &str| {
            let home = Home::new();
            home.claude_answers("[]");
            home.write(".claude/projects/-w/s1.jsonl", &claude_record(last));
            home.sessions().remove(0).state
        };
        let interrupted = said(
            "user",
            r#""content":[{"type":"text","text":"[Request interrupted by user]"}]"#,
        );
        let leaves = said("user", r#""content":"<command-name>/exit</command-name>""#);
        assert_eq!(
            state(&said("assistant", r#""stop_reason":"tool_use""#)),
            AgentSessionState::Lost
        );
        assert_eq!(
            state(&said("user", r#""content":"please""#)),
            AgentSessionState::Lost
        );
        assert_eq!(state(&interrupted), AgentSessionState::Interrupted);
        assert_eq!(
            state(&(interrupted + &leaves)),
            AgentSessionState::Interrupted
        );
        assert_eq!(
            state(&(said("assistant", r#""stop_reason":"end_turn""#) + &leaves)),
            AgentSessionState::Ended
        );
    }

    #[test]
    fn a_session_is_found_behind_a_big_answer_of_a_tool() {
        let home = Home::new();
        let big = format!(r#""content":"{}""#, "x".repeat(200_000));
        home.write(
            ".claude/projects/-w/s1.jsonl",
            &claude_record(&said("user", &big)),
        );
        assert_eq!(home.sessions()[0].title, "CSV 取り込み");
    }

    #[test]
    fn the_input_of_a_tool_is_not_taken_for_the_session() {
        let home = Home::new();
        let call = said(
            "assistant",
            r#""stop_reason":"tool_use","input":{"cwd":"/other","timestamp":"2020-01-01T00:00:00Z"}"#,
        )
        .replace(r#""gitBranch""#, r#""sessionId":"s","gitBranch""#);
        home.write(".claude/projects/-w/s1.jsonl", &claude_record(&call));
        let session = home.sessions().remove(0);
        assert_eq!(session.cwd.as_deref(), Some("/w/日本"));
        assert!(session.last_active_ms > NOW - 2 * 24 * 3_600_000);
    }

    #[test]
    fn what_ask_ai_started_is_left_out() {
        let home = Home::new();
        let ask = crate::assist::ask_line(
            std::path::Path::new("/tmp/herdr-assist-0c3a/context.md"),
            "w1:p1",
        );
        let first = said("user", &format!(r#""content":"{ask}""#));
        home.write(
            ".claude/projects/-w/s1.jsonl",
            &format!("{first}{}", claude_record("")),
        );
        assert!(home.sessions().is_empty());
    }

    #[test]
    fn records_behind_a_link_are_read() {
        let home = Home::new();
        home.write("moved/-w/s1.jsonl", &claude_record(""));
        std::fs::create_dir_all(home.0.join(".claude")).unwrap();
        std::os::unix::fs::symlink(home.0.join("moved"), home.0.join(".claude/projects")).unwrap();
        assert_eq!(home.sessions().len(), 1);
    }

    #[test]
    fn only_codex_sessions_a_person_started_are_read() {
        let home = Home::new();
        let event = |kind: &str| {
            format!(
                r#"{{"timestamp":"2026-12-31T10:00:00.000Z","ordinal":1,"type":"event_msg","payload":{{"type":"{kind}"}}}}"#
            ) + "\n"
        };
        let meta = |id: &str, origin: &str| {
            format!(
                r#"{{"timestamp":"2026-12-31T09:00:00.000Z","type":"session_meta","payload":{{"session_id":"{id}","id":"{id}","cwd":"/w",{origin},"git":{{"branch":"dev"}}}}}}"#
            ) + "\n"
        };
        for (id, origin) in [
            ("mine", r#""originator":"codex-tui","source":"cli""#),
            ("plugin", r#""originator":"Claude Code","source":"vscode""#),
            (
                "review",
                r#""originator":"codex-tui","source":{"subagent":"review"}"#,
            ),
        ] {
            home.write(
                &format!(".codex/sessions/2026/12/31/rollout-{id}.jsonl"),
                &(meta(id, origin) + &event("task_started") + &event("turn_aborted")),
            );
        }
        let now = crate::tasks::unix_ms() / 1000;
        home.write(
            ".codex/history.jsonl",
            &format!(
                "{{\"session_id\":\"mine\",\"ts\":{now},\"text\":\"first\"}}\n{{\"session_id\":\"mine\",\"ts\":{now},\"text\":\"last\"}}\n"
            ),
        );
        let sessions = home.sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "mine");
        assert_eq!(sessions[0].title, "first");
        assert_eq!(sessions[0].last_prompt.as_deref(), Some("last"));
        assert_eq!(sessions[0].branch.as_deref(), Some("dev"));
        assert_eq!(sessions[0].state, AgentSessionState::Interrupted);
    }

    fn codex_home(events: &[&str], history: &str) -> Home {
        let home = Home::new();
        let mut record = r#"{"timestamp":"2026-12-31T09:00:00.000Z","type":"session_meta","payload":{"session_id":"s-1","id":"s-1","cwd":"/w","originator":"codex-tui","source":"cli"}}"#.to_owned();
        for kind in events {
            record += &format!(
                "\n{{\"timestamp\":\"2026-12-31T10:00:00.000Z\",\"ordinal\":1,\"type\":\"event_msg\",\"payload\":{{\"type\":\"{kind}\"}}}}"
            );
        }
        home.write(
            ".codex/sessions/2026/12/31/rollout-s-1.jsonl",
            &(record + "\n"),
        );
        home.write(".codex/history.jsonl", history);
        home
    }

    #[test]
    fn a_codex_turn_that_failed_is_told_from_one_that_was_answered() {
        let now = crate::tasks::unix_ms() / 1000;
        let history = format!("{{\"session_id\":\"s-1\",\"ts\":{now},\"text\":\"go\"}}\n");
        let state = |events: &[&str]| codex_home(events, &history).sessions().remove(0).state;
        assert_eq!(
            state(&["task_started", "error", "task_complete"]),
            AgentSessionState::Failed
        );
        assert_eq!(
            state(&["error", "task_started", "task_complete"]),
            AgentSessionState::Ended
        );
    }

    #[test]
    fn an_old_codex_session_that_is_asked_for_keeps_its_words() {
        let home = codex_home(
            &["task_complete"],
            "{\"session_id\":\"s-1\",\"ts\":1,\"text\":\"long ago\"}\n",
        );
        assert_eq!(home.sessions_with(&["s-1"])[0].title, "long ago");
    }

    #[test]
    fn an_ask_ai_session_used_again_later_is_still_left_out() {
        let ask =
            crate::assist::ask_line(std::path::Path::new("/tmp/herdr-assist-1/context.md"), "p");
        let now = crate::tasks::unix_ms() / 1000;
        let home = codex_home(
            &["task_complete"],
            &format!(
                "{{\"session_id\":\"s-1\",\"ts\":1,\"text\":\"{ask}\"}}\n{{\"session_id\":\"s-1\",\"ts\":{now},\"text\":\"and now\"}}\n"
            ),
        );
        assert!(home.sessions().is_empty());
    }

    #[test]
    fn a_home_without_agents_has_no_sessions() {
        assert!(Home::new().sessions().is_empty());
    }
}
