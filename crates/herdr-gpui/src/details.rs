//! The details band under the files tree: what the server reports of the
//! selected path, in the TUI's default layout.

use herdr::api::schema::{DirectoryEntryKind, FileStat};

/// `12.3 KiB`, in steps of 1024.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `rwxr-xr-x`, with `s` and `t` for the setuid, setgid and sticky bits.
pub fn mode_string(mode: u32) -> String {
    let bit = |mask: u32, ch: char| if mode & mask != 0 { ch } else { '-' };
    let exec = |run: u32, special: u32, set: char| match (mode & run != 0, mode & special != 0) {
        (true, true) => set,
        (false, true) => set.to_ascii_uppercase(),
        (true, false) => 'x',
        (false, false) => '-',
    };
    [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        exec(0o100, 0o4000, 's'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        exec(0o010, 0o2000, 's'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        exec(0o001, 0o1000, 't'),
    ]
    .iter()
    .collect()
}

/// `YYYY-MM-DD HH:MM UTC` from milliseconds since the epoch. Why UTC: the
/// window carries no time zone data, and a wrong local hour misleads more
/// than a marked UTC one.
pub fn utc_minute(millis: u64) -> String {
    let seconds = millis / 1000;
    let days = (seconds / 86_400) as i64;
    let minute_of_day = (seconds % 86_400) / 60;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        minute_of_day / 60,
        minute_of_day % 60
    )
}

fn git_word(code: &str) -> Option<&'static str> {
    // Why before the first letter: porcelain spells an unmerged path as
    // these pairs, and `AA` or `DD` would otherwise read as added or deleted.
    if matches!(code, "AA" | "DD" | "AU" | "UA" | "DU" | "UD" | "UU") {
        return Some("conflicted");
    }
    match code.chars().find(|c| *c != ' ')? {
        '?' => Some("untracked"),
        'A' => Some("added"),
        'D' => Some("deleted"),
        'R' => Some("renamed"),
        'U' => Some("conflicted"),
        'M' | 'T' => Some("modified"),
        _ => None,
    }
}

/// The band's lines for `stat`, with the path's Git state when known.
pub fn lines(stat: &FileStat, git: Option<&str>) -> Vec<String> {
    let name = stat
        .path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(&stat.path)
        .to_owned();
    let mut facts = Vec::new();
    let directory = stat.kind == Some(DirectoryEntryKind::Dir);
    let first = match (&stat.kind, &stat.link_target) {
        (Some(DirectoryEntryKind::Symlink), Some(target)) => format!("{name} → {target}"),
        _ if directory => format!("{name}/"),
        _ => name,
    };
    if directory {
        if let Some(children) = stat.children {
            facts.push(format!(
                "{children}{} entries",
                if stat.children_limited { "+" } else { "" }
            ));
        }
    } else if let Some(size) = stat.size {
        facts.push(human_size(size));
    }
    if let Some(mtime) = stat.mtime {
        facts.push(utc_minute(mtime));
    }
    if let Some(mode) = stat.mode {
        facts.push(match &stat.owner {
            Some(owner) => format!("{} {owner}", mode_string(mode)),
            None => mode_string(mode),
        });
    }
    let mut lines = vec![first];
    if !facts.is_empty() {
        lines.push(facts.join(" · "));
    }
    if let Some(word) = git.and_then(git_word) {
        lines.push(format!("Git: {word}"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_modes_and_times_read_as_the_tui_shows_them() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(12_595), "12.3 KiB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
        assert_eq!(mode_string(0o4755), "rwsr-xr-x");
        assert_eq!(mode_string(0o1777), "rwxrwxrwt");
        assert_eq!(utc_minute(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_minute(1_700_000_000_000), "2023-11-14 22:13 UTC");
    }

    #[test]
    fn unmerged_codes_read_as_conflicted_before_their_first_letter() {
        for code in ["AA", "DD", "AU", "UA", "DU", "UD", "UU"] {
            assert_eq!(git_word(code), Some("conflicted"), "{code}");
        }
        assert_eq!(git_word("A "), Some("added"));
        assert_eq!(git_word(" D"), Some("deleted"));
        assert_eq!(git_word(" M"), Some("modified"));
        assert_eq!(git_word("??"), Some("untracked"));
    }

    #[test]
    fn a_file_shows_its_size_time_mode_and_git_state() {
        let stat = FileStat {
            path: "/r/src/main.rs".into(),
            kind: Some(DirectoryEntryKind::File),
            size: Some(2048),
            mtime: Some(0),
            mode: Some(0o644),
            owner: Some("dev".into()),
            ..FileStat::default()
        };
        assert_eq!(
            lines(&stat, Some(" M")),
            [
                "main.rs",
                "2.0 KiB · 1970-01-01 00:00 UTC · rw-r--r-- dev",
                "Git: modified"
            ]
        );
    }

    #[test]
    fn a_folder_counts_its_entries_and_a_link_names_its_target() {
        let folder = FileStat {
            path: "/r/src/".into(),
            kind: Some(DirectoryEntryKind::Dir),
            children: Some(500),
            children_limited: true,
            ..FileStat::default()
        };
        assert_eq!(lines(&folder, None), ["src/", "500+ entries"]);
        let link = FileStat {
            path: "/r/latest".into(),
            kind: Some(DirectoryEntryKind::Symlink),
            link_target: Some("v2".into()),
            ..FileStat::default()
        };
        assert_eq!(lines(&link, Some("??"))[0], "latest → v2");
        assert_eq!(lines(&link, Some("??"))[1], "Git: untracked");
    }
}
