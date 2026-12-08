use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::*;

fn window(minutes: u32, used_percent: u8, resets_at: i64) -> UsageWindow {
    UsageWindow {
        minutes,
        used_percent,
        resets_at,
    }
}

fn ssh(host: &str) -> UsagePlace {
    UsagePlace::Ssh {
        host: host.into(),
        login: host.into(),
    }
}

fn account(id: &str, email: Option<&str>) -> AccountInfo {
    AccountInfo {
        id: id.into(),
        email: email.map(str::to_owned),
    }
}

fn running(entries: &[(UsageAgent, UsagePlace)]) -> BTreeSet<(UsageAgent, UsagePlace)> {
    entries.iter().cloned().collect()
}

#[test]
fn claude_statusline_rate_limits_become_5h_and_1w_windows() {
    let rate_limits = json!({
        "five_hour": { "used_percentage": 42.4, "resets_at": 1796301952 },
        "seven_day": { "used_percentage": 17.6, "resets_at": "2026-12-11T09:00:00Z" },
    });

    assert_eq!(
        claude_windows(&rate_limits),
        vec![
            window(FIVE_HOURS_MINUTES, 42, 1796301952),
            window(ONE_WEEK_MINUTES, 18, 1796979600),
        ]
    );
}

#[test]
fn a_window_with_a_bad_percent_or_time_is_left_out() {
    let rate_limits = json!({
        "five_hour": { "used_percentage": -3, "resets_at": 1 },
        "seven_day": { "used_percentage": 5, "resets_at": "tomorrow" },
    });

    assert!(claude_windows(&rate_limits).is_empty());
}

#[test]
fn an_overrun_limit_shows_as_100_percent() {
    assert_eq!(percent(104.2), Some(100));
    assert_eq!(percent(f64::NAN), None);
}

#[test]
fn codex_windows_come_from_the_newest_token_count_by_window_length() {
    let tail = [
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":10.0,"window_minutes":300,"resets_at":100}}}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":5.0,"window_minutes":10080,"resets_at":900},"secondary":{"used_percent":31.0,"window_minutes":300,"resets_at":200}}}}"#,
        r#"{"type":"response_item","payload":{"type":"message"}}"#,
    ]
    .join("\n");

    let mut windows = codex_windows_from_tail(&tail).unwrap();
    windows.sort_by_key(|window| window.minutes);
    assert_eq!(
        windows,
        vec![
            window(FIVE_HOURS_MINUTES, 31, 200),
            window(ONE_WEEK_MINUTES, 5, 900)
        ]
    );
}

#[test]
fn codex_token_counts_for_other_limits_or_without_limits_are_skipped() {
    let tail = [
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":12.0,"window_minutes":300,"resets_at":100}}}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"other","primary":{"used_percent":90.0,"window_minutes":300,"resets_at":100}}}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_cou"#,
    ]
    .join("\n");

    assert_eq!(
        codex_windows_from_tail(&tail),
        Some(vec![window(FIVE_HOURS_MINUTES, 12, 100)])
    );
}

#[test]
fn codex_account_comes_from_session_meta_or_the_remote_fragment() {
    let meta =
        r#"{"type":"session_meta","payload":{"id":"s","creator_account_id":"acct-9f3a21bc"}}"#;
    assert_eq!(codex_account(meta), Some(account("acct-9f3a21bc", None)));
    assert_eq!(
        codex_account(r#""creator_account_id":"acct-9f3a21bc""#),
        Some(account("acct-9f3a21bc", None))
    );
    assert_eq!(codex_account(r#""creator_account_id":"""#), None);
}

#[test]
fn claude_account_needs_an_account_uuid() {
    let oauth = json!({ "accountUuid": "u-1", "emailAddress": "me@example.com" });
    assert_eq!(
        claude_account(&oauth),
        Some(account("u-1", Some("me@example.com")))
    );
    assert_eq!(claude_account(&json!({ "emailAddress": "x@y" })), None);
}

#[test]
fn one_account_on_several_places_is_read_at_one_place_and_shown_once() {
    let mut table = AgentUsageTable::default();
    let places = [UsagePlace::Host, ssh("coding"), ssh("build")];
    for place in &places {
        table.record_identity(UsageAgent::Codex, place, Some(account("a", None)), 0);
    }
    let running = running(&places.map(|place| (UsageAgent::Codex, place)));

    assert_eq!(
        table.reader_places(&running, &BTreeSet::new()),
        [(UsageAgent::Codex, UsagePlace::Host)]
            .into_iter()
            .collect()
    );

    table.apply_windows(
        UsageAgent::Codex,
        &UsagePlace::Host,
        vec![window(300, 40, 9)],
        1,
    );
    let rows = table.rows(&running, &BTreeMap::new());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].places.len(), 3);
}

#[test]
fn different_accounts_are_read_and_shown_separately() {
    let mut table = AgentUsageTable::default();
    table.record_identity(
        UsageAgent::Claude,
        &UsagePlace::Host,
        Some(account("u-1", Some("me@example.com"))),
        0,
    );
    table.record_identity(
        UsageAgent::Claude,
        &ssh("coding"),
        Some(account("u-2", Some("work@example.com"))),
        0,
    );
    table.apply_windows(
        UsageAgent::Claude,
        &UsagePlace::Host,
        vec![window(300, 42, 9)],
        1,
    );
    table.apply_windows(
        UsageAgent::Claude,
        &ssh("coding"),
        vec![window(300, 30, 9)],
        1,
    );
    let running = running(&[
        (UsageAgent::Claude, UsagePlace::Host),
        (UsageAgent::Claude, ssh("coding")),
    ]);

    assert_eq!(table.reader_places(&running, &BTreeSet::new()).len(), 2);
    let labels: Vec<_> = table
        .rows(&running, &BTreeMap::new())
        .into_iter()
        .map(|row| (row.label, row.windows[0].used_percent))
        .collect();
    assert_eq!(labels, vec![("me".into(), 42), ("work".into(), 30)]);
}

#[test]
fn without_a_host_the_first_remote_place_reads_the_account() {
    let mut table = AgentUsageTable::default();
    for host in ["b-host", "a-host"] {
        table.record_identity(UsageAgent::Codex, &ssh(host), Some(account("a", None)), 0);
    }
    let running = running(&[
        (UsageAgent::Codex, ssh("b-host")),
        (UsageAgent::Codex, ssh("a-host")),
    ]);

    assert_eq!(
        table.reader_places(&running, &BTreeSet::new()),
        [(UsageAgent::Codex, ssh("a-host"))].into_iter().collect()
    );
}

#[test]
fn usage_read_before_the_account_is_known_moves_to_that_account() {
    let mut table = AgentUsageTable::default();
    let place = ssh("coding");
    table.apply_windows(UsageAgent::Codex, &place, vec![window(300, 7, 9)], 1);
    table.record_identity(
        UsageAgent::Codex,
        &place,
        Some(account("acct-9f3a21bc", None)),
        2,
    );

    let rows = table.rows(&running(&[(UsageAgent::Codex, place)]), &BTreeMap::new());
    assert_eq!(rows[0].label, "9f3a21");
    assert_eq!(rows[0].account_id.as_deref(), Some("acct-9f3a21bc"));
    assert_eq!(rows[0].windows, vec![window(300, 7, 9)]);
}

#[test]
fn a_configured_label_wins_and_every_label_fits_six_cells() {
    let mut table = AgentUsageTable::default();
    table.record_identity(
        UsageAgent::Claude,
        &UsagePlace::Host,
        Some(account("u-1", Some("someone.long@example.com"))),
        0,
    );
    table.apply_windows(
        UsageAgent::Claude,
        &UsagePlace::Host,
        vec![window(300, 1, 9)],
        1,
    );
    let running = running(&[(UsageAgent::Claude, UsagePlace::Host)]);

    assert_eq!(table.rows(&running, &BTreeMap::new())[0].label, "someon");
    let labels = BTreeMap::from([("u-1".to_owned(), "private".to_owned())]);
    assert_eq!(table.rows(&running, &labels)[0].label, "privat");
}

#[test]
fn an_unknown_account_is_named_after_its_place() {
    let mut table = AgentUsageTable::default();
    table.apply_windows(
        UsageAgent::Claude,
        &ssh("coding"),
        vec![window(300, 1, 9)],
        1,
    );

    let rows = table.rows(
        &running(&[(UsageAgent::Claude, ssh("coding"))]),
        &BTreeMap::new(),
    );
    assert_eq!(rows[0].label, "coding");
    assert_eq!(rows[0].account_id, None);
}

#[test]
fn accounts_without_a_running_agent_or_without_usage_show_no_row() {
    let mut table = AgentUsageTable::default();
    table.apply_windows(
        UsageAgent::Codex,
        &UsagePlace::Host,
        vec![window(300, 1, 9)],
        1,
    );

    assert!(table.rows(&BTreeSet::new(), &BTreeMap::new()).is_empty());
    assert!(table
        .rows(
            &running(&[(UsageAgent::Claude, UsagePlace::Host)]),
            &BTreeMap::new()
        )
        .is_empty());
}

#[test]
fn the_same_windows_again_do_not_count_as_a_change() {
    let mut table = AgentUsageTable::default();
    let windows = vec![window(300, 1, 9), window(10080, 2, 99)];

    assert!(table.apply_windows(UsageAgent::Codex, &UsagePlace::Host, windows.clone(), 1));
    assert!(!table.apply_windows(UsageAgent::Codex, &UsagePlace::Host, windows, 2));
}

#[test]
fn an_identity_is_read_again_after_ten_minutes() {
    let mut table = AgentUsageTable::default();
    assert!(table.identity_due(UsageAgent::Codex, &UsagePlace::Host, 0));
    table.record_identity(UsageAgent::Codex, &UsagePlace::Host, None, 0);

    assert!(!table.identity_due(UsageAgent::Codex, &UsagePlace::Host, IDENTITY_TTL_SECS - 1));
    assert!(table.identity_due(UsageAgent::Codex, &UsagePlace::Host, IDENTITY_TTL_SECS));
}

#[test]
fn a_statusline_input_gives_its_rate_limits_and_other_text_gives_none() {
    let input = r#"{"session_id":"s","rate_limits":{"five_hour":{"used_percentage":42.4,"resets_at":1796301952}}}"#;

    assert_eq!(
        claude_statusline_windows(input),
        vec![UsageWindow {
            minutes: 300,
            used_percent: 42,
            resets_at: 1796301952,
        }]
    );
    assert!(claude_statusline_windows(r#"{"session_id":"s"}"#).is_empty());
    assert!(claude_statusline_windows("not json").is_empty());
}

#[test]
fn an_older_read_never_replaces_newer_usage() {
    let mut table = AgentUsageTable::default();
    let host = UsagePlace::Host;
    let claude = UsageAgent::Claude;
    table.apply_windows(
        claude,
        &host,
        vec![window(300, 40, 20_000), window(10_080, 10, 90_000)],
        1,
    );

    // A stale file from the window before, then the same window with less use.
    assert!(!table.apply_windows(claude, &host, vec![window(300, 90, 2_000)], 2));
    assert!(!table.apply_windows(claude, &host, vec![window(300, 35, 20_030)], 3));
    // The next window, and more use in the same one.
    assert!(table.apply_windows(claude, &host, vec![window(10_080, 12, 90_000)], 4));
    assert!(table.apply_windows(claude, &host, vec![window(300, 5, 38_000)], 5));

    let key = table.key_for(claude, &host);
    assert_eq!(
        table.usage[&key].windows,
        vec![window(300, 5, 38_000), window(10_080, 12, 90_000)]
    );
}

#[test]
fn an_email_known_in_any_place_names_the_account() {
    let mut table = AgentUsageTable::default();
    let codex = UsageAgent::Codex;
    for (place, email) in [
        (UsagePlace::Host, None),
        (ssh("a"), None),
        (ssh("b"), Some("coder@example.com")),
        (ssh("c"), None),
    ] {
        table.record_identity(codex, &place, Some(account("acct-1", email)), 1);
    }
    table.apply_windows(codex, &UsagePlace::Host, vec![window(300, 1, 20_000)], 1);
    let running = running(&[(codex, UsagePlace::Host), (codex, ssh("a"))]);

    let rows = table.rows(&running, &BTreeMap::new());
    assert_eq!(rows[0].label, "coder");
}

#[test]
fn usage_read_before_the_account_is_known_merges_with_what_the_account_has() {
    let mut table = AgentUsageTable::default();
    let claude = UsageAgent::Claude;
    let host = UsagePlace::Host;
    table.record_identity(claude, &host, Some(account("u-1", None)), 1);
    table.apply_windows(
        claude,
        &host,
        vec![window(300, 40, 20_000), window(10_080, 10, 90_000)],
        1,
    );
    // A remote place reads an older 5h window before its account is known.
    table.apply_windows(claude, &ssh("a"), vec![window(300, 90, 2_000)], 5);

    table.record_identity(claude, &ssh("a"), Some(account("u-1", None)), 6);

    let key = table.key_for(claude, &host);
    assert_eq!(
        table.usage[&key].windows,
        vec![window(300, 40, 20_000), window(10_080, 10, 90_000)]
    );
}

#[test]
fn after_a_claude_login_changes_the_old_file_is_not_given_to_the_new_account() {
    let mut table = AgentUsageTable::default();
    let claude = UsageAgent::Claude;
    let place = ssh("a");
    let old_file = vec![window(300, 80, 20_000)];
    let read = |id: &str, windows: &Vec<UsageWindow>| AgentRead {
        account: Some(account(id, None)),
        windows: Some(windows.clone()),
    };
    table.apply_read(claude, &place, read("u-a", &old_file), true, 1);

    // The login is now u-b; the file still holds u-a's limits.
    table.apply_read(claude, &place, read("u-b", &old_file), true, 2);
    table.apply_read(claude, &place, read("u-b", &old_file), true, 3);
    let u_b = AccountKey::Known {
        agent: claude,
        id: "u-b".into(),
    };
    assert!(!table.usage.contains_key(&u_b));

    // u-b's statusline writes the file.
    let new_file = vec![window(300, 5, 21_000)];
    table.apply_read(claude, &place, read("u-b", &new_file), true, 4);
    assert_eq!(table.usage[&u_b].windows, new_file);
}

#[test]
fn a_shared_account_is_read_where_its_agent_works_now() {
    let mut table = AgentUsageTable::default();
    let codex = UsageAgent::Codex;
    for place in [UsagePlace::Host, ssh("a"), ssh("b")] {
        table.record_identity(codex, &place, Some(account("acct-1", None)), 1);
    }
    let running = running(&[
        (codex, UsagePlace::Host),
        (codex, ssh("a")),
        (codex, ssh("b")),
    ]);

    assert_eq!(
        table.reader_places(&running, &BTreeSet::new()),
        [(codex, UsagePlace::Host)].into()
    );
    assert_eq!(
        table.reader_places(&running, &[(codex, ssh("b"))].into()),
        [(codex, ssh("b"))].into()
    );
}
