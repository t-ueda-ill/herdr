use std::path::Path;

use super::*;
use crate::agent_usage::{AccountInfo, UsageWindow};
use crate::upload::test_support::TempDir;

const OLD_ROLLOUT: &str = concat!(
    r#"{"type":"session_meta","payload":{"id":"old","creator_account_id":"acct-old"}}"#,
    "\n",
    r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":99.0,"window_minutes":300,"resets_at":1}}}}"#,
    "\n"
);

const NEW_ROLLOUT: &str = concat!(
    r#"{"type":"session_meta","payload":{"id":"new","base_instructions":"be brief","creator_account_id":"acct-9f3a21bc"}}"#,
    "\n",
    r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":31.0,"window_minutes":300,"resets_at":1796301952},"secondary":{"used_percent":5.0,"window_minutes":10080,"resets_at":1796888752}}}}"#,
    "\n",
    r#"{"type":"response_item","payload":{"type":"message","content":"token_count"}}"#,
    "\n"
);

/// Two-space indents, as Claude writes it, with another account's id in a
/// block before `oauthAccount`.
const CLAUDE_JSON: &str = r#"{
  "numStartups": 3,
  "cachedArtifactRoster": {
    "accountUuid": "someone-else",
    "emailAddress": "else@example.com"
  },
  "oauthAccount": {
    "accountUuid": "u-1",
    "emailAddress": "me@example.com",
    "ccOnboardingFlags": {},
    "displayName": "Me"
  }
}
"#;

/// A whole statusline input, as a line that cannot cut out the limits writes it.
const CLAUDE_STATUSLINE_INPUT: &str = r#"{"session_id":"s-1","model":{"display_name":"Opus"},"workspace":{"current_dir":"/w"},"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":1796301952},"seven_day":{"used_percentage":18,"resets_at":1796888752}}}
"#;

const CLAUDE_LIMITS_ONLY: &str = r#"{"five_hour":{"used_percentage":42,"resets_at":1796301952},"seven_day":{"used_percentage":18,"resets_at":1796888752}}"#;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn set_modified(path: &Path, at: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn fixture_home(label: &str) -> TempDir {
    let home = TempDir::new(label);
    let old = home.join(".codex/sessions/2026/12/07/rollout-2026-12-07T10-00-00-old.jsonl");
    let new = home.join(".codex/sessions/2026/12/08/rollout-2026-12-08T10-00-00-new.jsonl");
    write(&old, OLD_ROLLOUT);
    write(&new, NEW_ROLLOUT);
    // Why set the times: the newest file wins by modification time, and a
    // file a test writes later must be newer than both.
    let now = std::time::SystemTime::now();
    set_modified(&old, now - std::time::Duration::from_secs(3600));
    set_modified(&new, now - std::time::Duration::from_secs(1800));
    write(&home.join(".claude.json"), CLAUDE_JSON);
    write(&home.join(CLAUDE_USAGE_FILE), CLAUDE_STATUSLINE_INPUT);
    home
}

fn expected(mode: ReadMode) -> PlaceRead {
    let usage = mode == ReadMode::Usage;
    PlaceRead {
        claude: AgentRead {
            account: Some(AccountInfo {
                id: "u-1".into(),
                email: Some("me@example.com".into()),
            }),
            windows: usage.then(|| {
                vec![
                    UsageWindow {
                        minutes: 300,
                        used_percent: 42,
                        resets_at: 1796301952,
                    },
                    UsageWindow {
                        minutes: 10080,
                        used_percent: 18,
                        resets_at: 1796888752,
                    },
                ]
            }),
        },
        codex: AgentRead {
            account: Some(AccountInfo {
                id: "acct-9f3a21bc".into(),
                email: None,
            }),
            windows: usage.then(|| {
                vec![
                    UsageWindow {
                        minutes: 300,
                        used_percent: 31,
                        resets_at: 1796301952,
                    },
                    UsageWindow {
                        minutes: 10080,
                        used_percent: 5,
                        resets_at: 1796888752,
                    },
                ]
            }),
        },
    }
}

#[test]
fn the_host_read_finds_the_accounts_and_the_newest_usage() {
    let home = fixture_home("usage-host");

    let read = read_host(home.path(), |_| None, ReadMode::Usage, false);
    assert_eq!(read, expected(ReadMode::Usage));
    assert_eq!(
        read_host(home.path(), |_| None, ReadMode::Identity, false),
        expected(ReadMode::Identity)
    );
}

#[test]
fn the_host_read_without_agent_files_finds_nothing() {
    let home = TempDir::new("usage-empty");

    assert_eq!(
        read_host(home.path(), |_| None, ReadMode::Usage, false),
        PlaceRead::default()
    );
}

#[cfg(unix)]
fn run_script(home: &Path, mode: ReadMode) -> String {
    run_script_with(home, &[mode.arg()])
}

#[cfg(unix)]
fn run_script_with(home: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(USAGE_SCRIPT)
        .arg("sh")
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[cfg(unix)]
#[test]
fn the_remote_script_reads_what_the_host_read_does() {
    let home = fixture_home("usage-script");

    for mode in [ReadMode::Usage, ReadMode::Identity] {
        let output = run_script(home.path(), mode);
        assert_eq!(
            parse_script_output(&output, mode),
            expected(mode),
            "{output}"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_remote_script_succeeds_with_no_agent_files() {
    let home = TempDir::new("usage-script-empty");

    let output = run_script(home.path(), ReadMode::Usage);
    assert_eq!(
        parse_script_output(&output, ReadMode::Usage),
        PlaceRead::default()
    );
}

#[test]
fn unknown_or_broken_lines_in_the_output_are_ignored() {
    let output = "noise\nclaude-account {not json\nclaude-limits nope\ncodex-account \"x\":\"y\"\n";

    assert_eq!(
        parse_script_output(output, ReadMode::Usage),
        PlaceRead::default()
    );
}

#[test]
fn a_usage_file_with_only_the_limits_reads_the_same() {
    let home = fixture_home("usage-limits-only");
    write(&home.join(CLAUDE_USAGE_FILE), CLAUDE_LIMITS_ONLY);

    assert_eq!(
        read_host(home.path(), |_| None, ReadMode::Usage, false),
        expected(ReadMode::Usage)
    );
}

#[cfg(unix)]
#[test]
fn the_remote_script_reads_a_file_with_only_the_limits() {
    let home = fixture_home("usage-script-limits-only");
    write(&home.join(CLAUDE_USAGE_FILE), CLAUDE_LIMITS_ONLY);

    let output = run_script(home.path(), ReadMode::Usage);
    assert_eq!(
        parse_script_output(&output, ReadMode::Usage),
        expected(ReadMode::Usage)
    );
}

/// A login for the account of the newest session; the claims hold the email
/// once, and the token fields hold nothing a test reads.
fn auth_json(account_id: &str) -> String {
    use base64::Engine as _;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(r#"{"email":"coder@example.com","sub":"s"}"#);
    format!(
        "{{\n  \"auth_mode\": \"chatgpt\",\n  \"tokens\": {{\n    \"access_token\": \"secret-access\",\n    \"account_id\": \"{account_id}\",\n    \"id_token\": \"header.{claims}.signature\",\n    \"refresh_token\": \"secret-refresh\"\n  }}\n}}\n"
    )
}

fn with_codex_email(mut read: PlaceRead) -> PlaceRead {
    if let Some(account) = read.codex.account.as_mut() {
        account.email = Some("coder@example.com".into());
    }
    read
}

#[test]
fn codex_login_email_is_read_only_when_asked_and_only_for_that_account() {
    let home = fixture_home("usage-codex-email");
    write(&home.join(".codex/auth.json"), &auth_json("acct-9f3a21bc"));

    for mode in [ReadMode::Usage, ReadMode::Identity] {
        assert_eq!(
            read_host(home.path(), |_| None, mode, false),
            expected(mode)
        );
        assert_eq!(
            read_host(home.path(), |_| None, mode, true),
            with_codex_email(expected(mode))
        );
    }

    write(&home.join(".codex/auth.json"), &auth_json("acct-other"));
    assert_eq!(
        read_host(home.path(), |_| None, ReadMode::Usage, true),
        expected(ReadMode::Usage)
    );
}

#[cfg(unix)]
#[test]
fn the_remote_script_prints_the_codex_login_email_but_no_token() {
    let home = fixture_home("usage-script-codex-email");
    write(&home.join(".codex/auth.json"), &auth_json("acct-9f3a21bc"));

    let plain = run_script_with(home.path(), &[ReadMode::Usage.arg()]);
    assert_eq!(
        parse_script_output(&plain, ReadMode::Usage),
        expected(ReadMode::Usage)
    );

    let output = run_script_with(home.path(), &[ReadMode::Usage.arg(), CODEX_EMAIL_ARG]);
    assert!(
        !output.contains("secret") && !output.contains("signature"),
        "{output}"
    );
    assert_eq!(
        parse_script_output(&output, ReadMode::Usage),
        with_codex_email(expected(ReadMode::Usage))
    );
}

#[test]
fn a_resumed_session_in_an_old_date_folder_is_the_newest() {
    let home = fixture_home("usage-resumed");
    let resumed = home.join(".codex/sessions/2026/11/01/rollout-2026-11-01T10-00-00-resumed.jsonl");
    write(
        &resumed,
        &NEW_ROLLOUT.replace("acct-9f3a21bc", "acct-resumed"),
    );

    let read = read_host(home.path(), |_| None, ReadMode::Identity, false);
    assert_eq!(
        read.codex.account.map(|account| account.id).as_deref(),
        Some("acct-resumed")
    );
}

#[cfg(unix)]
#[test]
fn the_remote_script_finds_a_resumed_session_in_an_old_date_folder() {
    let home = fixture_home("usage-script-resumed");
    let resumed = home.join(".codex/sessions/2026/11/01/rollout-2026-11-01T10-00-00-resumed.jsonl");
    write(
        &resumed,
        &NEW_ROLLOUT.replace("acct-9f3a21bc", "acct-resumed"),
    );

    let output = run_script(home.path(), ReadMode::Identity);
    let read = parse_script_output(&output, ReadMode::Identity);
    assert_eq!(
        read.codex.account.map(|account| account.id).as_deref(),
        Some("acct-resumed")
    );
}

#[test]
fn a_read_keeps_the_usage_only_of_the_agents_it_reads_for() {
    let read =
        expected(ReadMode::Usage).with_windows_of(&[crate::agent_usage::UsageAgent::Codex].into());

    assert_eq!(read.claude.windows, None);
    assert_eq!(
        read.claude.account,
        expected(ReadMode::Usage).claude.account
    );
    assert_eq!(read.codex, expected(ReadMode::Usage).codex);
}

/// Limits events with no limits after the last that has them, as Codex
/// writes when a reply carries none.
fn rollout_with_empty_limits_last() -> String {
    let empty = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#;
    let mut text = NEW_ROLLOUT.to_owned();
    for _ in 0..6 {
        text.push_str(empty);
        text.push('\n');
    }
    text
}

#[test]
fn the_host_read_finds_limits_before_events_without_them() {
    let home = fixture_home("usage-empty-limits");
    write(
        &home.join(".codex/sessions/2026/12/08/rollout-2026-12-08T10-00-00-new.jsonl"),
        &rollout_with_empty_limits_last(),
    );

    assert_eq!(
        read_host(home.path(), |_| None, ReadMode::Usage, false),
        expected(ReadMode::Usage)
    );
}

#[cfg(unix)]
#[test]
fn the_remote_script_finds_limits_before_events_without_them() {
    let home = fixture_home("usage-script-empty-limits");
    write(
        &home.join(".codex/sessions/2026/12/08/rollout-2026-12-08T10-00-00-new.jsonl"),
        &rollout_with_empty_limits_last(),
    );

    let output = run_script(home.path(), ReadMode::Usage);
    assert_eq!(
        parse_script_output(&output, ReadMode::Usage),
        expected(ReadMode::Usage)
    );
}

#[cfg(unix)]
#[test]
fn the_remote_script_finds_the_newest_of_many_recent_sessions() {
    let home = fixture_home("usage-script-many");
    let day = home.join(".codex/sessions/2026/12/06");
    let older = std::time::SystemTime::now() - std::time::Duration::from_secs(2400);
    for index in 0..300 {
        let path = day.join(format!(
            "rollout-2026-12-06T10-00-00-{index:04}-{}.jsonl",
            "x".repeat(200)
        ));
        write(&path, &NEW_ROLLOUT.replace("acct-9f3a21bc", "acct-older"));
        set_modified(&path, older);
    }

    let output = run_script(home.path(), ReadMode::Identity);
    assert_eq!(
        parse_script_output(&output, ReadMode::Identity),
        expected(ReadMode::Identity)
    );
}
