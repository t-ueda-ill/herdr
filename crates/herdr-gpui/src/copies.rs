//! Copies of files that no path on this desktop reaches (on an ssh machine,
//! or in a container or ssh host a space runs in), kept so a desktop app
//! can open them: where each copy lives, and when one must go back.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// This desktop's cache folder: `%LOCALAPPDATA%`, `~/Library/Caches`, or
/// `$XDG_CACHE_HOME` (`~/.cache`).
pub fn cache_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    }
    if cfg!(target_os = "macos") {
        return std::env::var_os("HOME").map(|home| Path::new(&home).join("Library/Caches"));
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))
}

/// The folder all copies live under.
pub fn root(cache: &Path) -> PathBuf {
    cache.join("herdr-gpui").join("open-with")
}

/// One path part made safe as a file name on every desktop. Why every
/// desktop, not only this one: the cache is plain files a user may move,
/// and a name that differs per desktop gains nothing.
fn part(text: &str) -> String {
    let safe: String = text
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    match safe.as_str() {
        "" | "." | ".." => "_".to_owned(),
        _ => safe,
    }
}

/// Where the copy of `source` lives: under `place` (the machine, and the
/// space when the file is inside one of its own hosts), then the source's
/// folders, keeping the file's own name so the app titles and reads it as
/// the original.
pub fn local_path(root: &Path, place: &[&str], source: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for name in place {
        path.push(part(name));
    }
    for name in source.split(['/', '\\']).filter(|name| !name.is_empty()) {
        path.push(part(name));
    }
    path
}

/// The name a kept-both copy gets beside the original:
/// `name.conflict-20261202-153000.ext`, the time in UTC.
pub fn conflict_name(name: &str, now: SystemTime) -> String {
    let stamp = utc_stamp(now);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}.conflict-{stamp}.{ext}"),
        _ => format!("{name}.conflict-{stamp}"),
    }
}

fn utc_stamp(now: SystemTime) -> String {
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let days = i64::try_from(seconds / 86_400).unwrap_or_default();
    let rest = seconds % 86_400;
    // Days to a civil date (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// A version of the original, as a stat reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub mtime: Option<u64>,
    pub size: Option<u64>,
}

impl Version {
    /// Whether the original changed since `self` was seen. Why an unknown
    /// time counts as changed: a write back over a change nobody can rule
    /// out would lose it, while a needless question only costs a click.
    pub fn changed_to(&self, now: &Version) -> bool {
        self.mtime.is_none() || self != now
    }
}

/// Whether the copy was saved since it last matched the original.
pub fn edited(synced: Option<SystemTime>, now: Option<SystemTime>) -> bool {
    match (synced, now) {
        (Some(synced), Some(now)) => now != synced,
        _ => false,
    }
}

/// The copy's modification time, `None` when it is gone.
pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_copy_keeps_the_source_folders_and_name_under_its_place() {
        let root = Path::new("/cache/herdr-gpui/open-with");
        assert_eq!(
            local_path(root, &["box", "w1"], "/home/u/data/a.csv"),
            Path::new("/cache/herdr-gpui/open-with/box/w1/home/u/data/a.csv")
        );
        assert_eq!(
            local_path(root, &["WSL: Ubuntu"], r"C:\x\..\a?.csv"),
            Path::new("/cache/herdr-gpui/open-with/WSL_ Ubuntu/C_/x/_/a_.csv")
        );
    }

    #[test]
    fn a_kept_conflict_is_named_by_the_time() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_225_400);
        assert_eq!(conflict_name("a.csv", at), "a.conflict-20261202-153000.csv");
        assert_eq!(
            conflict_name("Makefile", at),
            "Makefile.conflict-20261202-153000"
        );
        assert_eq!(
            conflict_name(".env", SystemTime::UNIX_EPOCH),
            ".env.conflict-19700101-000000"
        );
        assert_eq!(
            utc_stamp(SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "20000229-000000"
        );
    }

    #[test]
    fn writes_back_only_after_a_save_and_asks_when_the_original_moved() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        assert!(!edited(Some(t), Some(t)));
        assert!(edited(Some(t), Some(t + Duration::from_secs(1))));
        assert!(!edited(Some(t), None), "a removed copy is not written back");
        let seen = Version {
            mtime: Some(1),
            size: Some(2),
        };
        assert!(!seen.changed_to(&seen));
        assert!(seen.changed_to(&Version {
            mtime: Some(3),
            size: Some(2)
        }));
        assert!(Version::default().changed_to(&Version::default()));
    }
}
