//! Replacing this program with a newer release.
//!
//! The release manifest is read through `herdr::update_manifest`, shared
//! with `herdr update`; this module owns only what a running window needs:
//! the state the card shows, unpacking the download, swapping the program
//! file and starting the new one.

use std::path::{Path, PathBuf};
use std::process::Command;

use herdr::update_manifest::{ClientRelease, Version};

/// How long to wait between two looks at the manifest, the same as the
/// server's own check.
pub const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Where an update of this window stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    /// Nothing newer is known.
    #[default]
    Idle,
    /// A newer release waits for the user.
    Available(ClientRelease),
    /// The release is being fetched and checked.
    Downloading(Version),
    /// The update stopped; the running program is unchanged.
    Failed { version: Version, message: String },
}

impl UpdateState {
    /// The state after a look at the manifest found `release`. A version the
    /// user put off stays quiet, and work already under way is kept.
    pub fn found(&self, release: Option<ClientRelease>, skipped: Option<&str>) -> Self {
        if matches!(self, Self::Downloading(_)) {
            return self.clone();
        }
        match release {
            Some(release) if skipped != Some(release.version.to_string().as_str()) => {
                Self::Available(release)
            }
            _ => Self::Idle,
        }
    }

    /// The release a press on the card would install.
    pub fn release(&self) -> Option<&ClientRelease> {
        match self {
            Self::Available(release) => Some(release),
            _ => None,
        }
    }
}

/// The variable naming another manifest to read, for trying a release
/// before it is published.
pub const MANIFEST_ENV: &str = "HERDR_GPUI_UPDATE_MANIFEST";

/// Whether this build looks for updates at all. Why not debug builds: a
/// developer's build would replace itself with the published one, unless
/// the developer names a manifest on purpose.
pub fn checks_enabled(setting: bool, manifest_override: bool) -> bool {
    setting && (manifest_override || !cfg!(debug_assertions))
}

/// The manifest named by [`MANIFEST_ENV`], if any.
pub fn manifest_override() -> Option<String> {
    std::env::var(MANIFEST_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
}

/// Reads the manifest and picks a newer release for this platform.
pub fn check() -> Result<Option<ClientRelease>, String> {
    let current = Version::current();
    match manifest_override() {
        Some(url) => herdr::update_manifest::fetch_client_release_from(&url, &current),
        None => herdr::update_manifest::fetch_client_release(&current),
    }
}

/// Where the running program moves aside while the new one takes its name.
pub fn old_path(current: &Path) -> PathBuf {
    let mut name = current.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    current.with_file_name(name)
}

/// Puts `new` in place of `current`, keeping `current` beside it until the
/// next start. Why a rename first: Windows refuses to overwrite a running
/// program but lets it be renamed.
pub fn swap_exe(current: &Path, new: &Path) -> Result<(), String> {
    let old = old_path(current);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(current, &old)
        .map_err(|error| format!("could not move {} aside: {error}", current.display()))?;
    if let Err(error) = std::fs::rename(new, current) {
        let _ = std::fs::rename(&old, current);
        return Err(format!("could not put the new program in place: {error}"));
    }
    Ok(())
}

/// Removes the program a previous update moved aside, now that it no
/// longer runs.
pub fn remove_old(current: &Path) {
    let _ = std::fs::remove_file(old_path(current));
}

/// The program file inside an unpacked release.
pub fn exe_name() -> &'static str {
    if cfg!(windows) {
        "herdr-gpui.exe"
    } else {
        "herdr-gpui"
    }
}

/// Fetches `release`, checks it and unpacks it into `dir`; returns the new
/// program file.
pub fn download(release: &ClientRelease, dir: &Path) -> Result<PathBuf, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let archive = dir.join("herdr-gpui.zip");
    herdr::update_manifest::download_verified(&release.url, &release.sha256, &archive)?;
    // Why tar: Windows 10 and later ship a tar that reads zip files, so no
    // archive library is linked in for one file.
    let mut tar = Command::new("tar");
    crate::connection::hide_console(&mut tar);
    let status = tar
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(dir)
        .status()
        .map_err(|error| format!("could not unpack the update: {error}"))?;
    if !status.success() {
        return Err("could not unpack the update".into());
    }
    let exe = dir.join(exe_name());
    if !exe.is_file() {
        return Err(format!("the update has no {}", exe_name()));
    }
    Ok(exe)
}

/// Where downloads are unpacked before the swap: beside the program, so
/// the final rename stays on one file system.
pub fn staging_dir(current: &Path) -> PathBuf {
    current.with_file_name(".herdr-gpui-update")
}

/// Starts the program at `exe` with this run's arguments.
pub fn relaunch(exe: &Path) -> Result<(), String> {
    Command::new(exe)
        .args(std::env::args_os().skip(1))
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not start the new version: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> ClientRelease {
        ClientRelease {
            version: Version::parse(version).unwrap(),
            protocol: Some(22),
            url: "https://example.invalid/g.zip".into(),
            sha256: "f".repeat(64),
            notes: "notes".into(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "herdr-gpui-self-update-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_found_release_is_offered_unless_the_user_put_it_off() {
        let idle = UpdateState::Idle;
        assert_eq!(
            idle.found(Some(release("0.9.518")), None),
            UpdateState::Available(release("0.9.518"))
        );
        assert_eq!(
            idle.found(Some(release("0.9.518")), Some("0.9.518")),
            UpdateState::Idle
        );
        assert_eq!(
            idle.found(Some(release("0.9.519")), Some("0.9.518")),
            UpdateState::Available(release("0.9.519")),
            "a later release than the one put off is offered"
        );
        assert_eq!(idle.found(None, None), UpdateState::Idle);
    }

    #[test]
    fn a_check_during_a_download_leaves_it_alone() {
        let downloading = UpdateState::Downloading(Version::parse("0.9.518").unwrap());
        assert_eq!(downloading.found(None, None), downloading);
    }

    #[test]
    fn a_failed_update_is_offered_again_on_the_next_check() {
        let failed = UpdateState::Failed {
            version: Version::parse("0.9.518").unwrap(),
            message: "download failed".into(),
        };
        assert_eq!(
            failed.found(Some(release("0.9.518")), None),
            UpdateState::Available(release("0.9.518"))
        );
    }

    #[test]
    fn the_swap_puts_the_new_program_in_place_and_keeps_the_old_beside_it() {
        let dir = temp_dir("swap");
        let current = dir.join("herdr-gpui.exe");
        let new = dir.join("new.exe");
        std::fs::write(&current, "old").unwrap();
        std::fs::write(&new, "new").unwrap();

        swap_exe(&current, &new).unwrap();

        assert_eq!(std::fs::read_to_string(&current).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(old_path(&current)).unwrap(), "old");
        assert!(!new.exists());
        remove_old(&current);
        assert!(!old_path(&current).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_swap_puts_the_old_program_back() {
        let dir = temp_dir("swap-fail");
        let current = dir.join("herdr-gpui.exe");
        std::fs::write(&current, "old").unwrap();

        let error = swap_exe(&current, &dir.join("missing.exe")).unwrap_err();

        assert!(error.contains("new program"), "{error}");
        assert_eq!(std::fs::read_to_string(&current).unwrap(), "old");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_swap_replaces_a_program_left_aside_by_an_earlier_update() {
        let dir = temp_dir("swap-again");
        let current = dir.join("herdr-gpui.exe");
        std::fs::write(&current, "second").unwrap();
        std::fs::write(old_path(&current), "first").unwrap();
        let new = dir.join("new.exe");
        std::fs::write(&new, "third").unwrap();

        swap_exe(&current, &new).unwrap();

        assert_eq!(std::fs::read_to_string(&current).unwrap(), "third");
        assert_eq!(
            std::fs::read_to_string(old_path(&current)).unwrap(),
            "second"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_old_program_and_the_staging_folder_sit_beside_the_program() {
        let current = Path::new("/apps/herdr/herdr-gpui.exe");
        assert_eq!(
            old_path(current),
            Path::new("/apps/herdr/herdr-gpui.exe.old")
        );
        assert_eq!(
            staging_dir(current),
            Path::new("/apps/herdr/.herdr-gpui-update")
        );
    }

    #[test]
    fn checks_follow_the_setting_and_run_in_debug_builds_only_for_a_named_manifest() {
        assert!(!checks_enabled(false, false));
        assert!(!checks_enabled(false, true), "the setting wins");
        assert_eq!(checks_enabled(true, false), !cfg!(debug_assertions));
        assert!(checks_enabled(true, true));
    }
}
