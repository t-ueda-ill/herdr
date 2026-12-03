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

/// Creates the copies folder for the owner alone. Why: a copy keeps the
/// contents of files this user may read elsewhere, and the desktop's umask
/// would leave them readable to others here.
pub fn prepare(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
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
/// space when the file is inside one of its own hosts), in a folder named
/// for the original, keeping the file's own name so the app titles and
/// reads it as the original.
///
/// Why a folder named by a hash rather than the source's folders: making
/// names safe maps `a?.csv` and `a_.csv` to one name, and a desktop that
/// ignores case maps `A.csv` and `a.csv` to one file; two originals would
/// then share a copy and write each other's bytes back. The hash is of the
/// names as written, so it differs for any two originals and stays the
/// same between runs.
pub fn local_path(root: &Path, place: &[&str], source: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for name in place {
        path.push(part(name));
    }
    let mut identity = Vec::new();
    for name in place {
        identity.extend_from_slice(name.as_bytes());
        identity.push(0);
    }
    identity.extend_from_slice(source.as_bytes());
    path.push(format!("{:016x}", fnv1a(&identity)));
    let name = source
        .rsplit(['/', '\\'])
        .find(|name| !name.is_empty())
        .unwrap_or_default();
    path.push(part(name));
    path
}

/// FNV-1a, 64 bits. Why not the standard library's hasher: its output may
/// change between Rust releases, and a kept copy must be found again.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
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

/// Whether the copy was saved since it last matched the original. Why a
/// copy with no recorded match counts as saved: it was left by an earlier
/// run, which keeps only copies with unsent saves; fetching over it would
/// lose them.
pub fn edited(synced: Option<SystemTime>, now: Option<SystemTime>) -> bool {
    match (synced, now) {
        (Some(synced), Some(now)) => now != synced,
        (None, Some(_)) => true,
        (_, None) => false,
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
    fn a_copy_keeps_the_file_name_under_its_place() {
        let root = Path::new("/cache/herdr-gpui/open-with");
        let path = local_path(root, &["box", "w1"], "/home/u/data/a.csv");
        assert!(path.starts_with("/cache/herdr-gpui/open-with/box/w1"));
        assert_eq!(path.file_name(), Some("a.csv".as_ref()));
        let odd = local_path(root, &["WSL: Ubuntu"], r"C:\x\..\a?.csv");
        assert!(odd.starts_with("/cache/herdr-gpui/open-with/WSL_ Ubuntu"));
        assert_eq!(odd.file_name(), Some("a_.csv".as_ref()));
    }

    #[test]
    fn different_originals_never_share_a_copy() {
        let root = Path::new("/cache");
        let lower = |path: PathBuf| path.to_string_lossy().to_lowercase();
        let pairs = [
            ("/data/a?.csv", "/data/a_.csv"),
            ("/d?/a.csv", "/d_/a.csv"),
            ("/data/A.csv", "/data/a.csv"),
            ("/x/y/a.csv", "/x_y/a.csv"),
        ];
        for (a, b) in pairs {
            assert_ne!(
                lower(local_path(root, &["box"], a)),
                lower(local_path(root, &["box"], b)),
                "{a} and {b}, as a desktop that ignores case sees them"
            );
        }
        assert_ne!(
            local_path(root, &["box", "w1"], "/a.csv"),
            local_path(root, &["box", "w2"], "/a.csv")
        );
    }

    #[test]
    fn the_same_original_finds_its_copy_again() {
        let root = Path::new("/cache");
        assert_eq!(
            local_path(root, &["box"], "/data/a.csv"),
            local_path(root, &["box"], "/data/a.csv")
        );
        // Why a fixed value: the folder must not change between runs or
        // builds, or a copy kept with unsent saves would be lost.
        assert_eq!(
            local_path(root, &["box"], "/data/a.csv"),
            Path::new("/cache/box/b114db56c30bcfad/a.csv")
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
        assert!(
            edited(None, Some(t)),
            "a copy left from an earlier run may hold unsent saves"
        );
        assert!(!edited(None, None));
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

    #[cfg(unix)]
    #[test]
    fn the_copies_folder_is_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("herdr-copies-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        prepare(&root).unwrap();
        let mode = std::fs::metadata(&root).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::remove_dir_all(root).unwrap();
    }
}
