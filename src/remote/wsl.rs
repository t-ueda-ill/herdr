//! `wsl:<distro>` remote targets: a WSL distribution on the same Windows
//! machine, reached through `wsl.exe` instead of ssh. The bridge and setup
//! commands are the same POSIX shell commands an ssh host runs.

use std::process::Command;

const PREFIX: &str = "wsl:";

/// The WSL program. Why the `.exe` name everywhere: inside a WSL distribution
/// the Windows interop exposes it under that name, so one name serves a
/// Windows client and a client running in another distribution alike.
const WSL_PROGRAM: &str = "wsl.exe";

/// The distribution a `wsl:` target names: `Some(None)` for the default
/// distribution (`wsl:`), `Some(Some(name))` for `wsl:name`, and `None` when
/// the target is an ssh destination.
pub(crate) fn wsl_distro(target: &str) -> Option<Option<&str>> {
    let rest = target.strip_prefix(PREFIX)?;
    Some((!rest.is_empty()).then_some(rest))
}

/// Rejects a `wsl:` target whose distribution name could be read as a
/// `wsl.exe` option or carry characters a distribution name never has.
pub(crate) fn validate_wsl_target(target: &str) -> Result<(), String> {
    let Some(Some(name)) = wsl_distro(target) else {
        return Ok(());
    };
    if name.starts_with('-')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("invalid WSL distribution name `{name}`"));
    }
    Ok(())
}

/// A command that runs one POSIX shell command line, appended as its last
/// argument, in the distribution's login shell environment. Why `sh -l`: an
/// ssh command line runs in the user's login shell, which puts
/// `~/.local/bin` on `PATH`; `--exec` alone would skip the profile.
pub(crate) fn wsl_shell_command(distro: Option<&str>) -> Command {
    let mut command = Command::new(WSL_PROGRAM);
    if let Some(distro) = distro {
        command.arg("--distribution").arg(distro);
    }
    command.arg("--exec").arg("sh").arg("-lc");
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn wsl_targets_name_a_distribution_or_the_default() {
        assert_eq!(wsl_distro("wsl:Ubuntu"), Some(Some("Ubuntu")));
        assert_eq!(wsl_distro("wsl:"), Some(None));
        assert_eq!(wsl_distro("devbox"), None);
        assert_eq!(wsl_distro("user@wsl:2222"), None);
    }

    #[test]
    fn distribution_names_cannot_be_options_or_carry_shell_characters() {
        assert!(validate_wsl_target("wsl:Ubuntu-24.04").is_ok());
        assert!(validate_wsl_target("wsl:").is_ok());
        assert!(validate_wsl_target("devbox").is_ok());
        assert!(validate_wsl_target("wsl:-u").is_err());
        assert!(validate_wsl_target("wsl:a b").is_err());
        assert!(validate_wsl_target("wsl:a;b").is_err());
    }

    #[test]
    fn the_shell_command_runs_a_login_shell_in_the_named_distribution() {
        let mut command = wsl_shell_command(Some("Ubuntu"));
        command.arg("herdr remote-client-bridge");
        assert_eq!(command.get_program(), "wsl.exe");
        assert_eq!(
            args(&command),
            [
                "--distribution",
                "Ubuntu",
                "--exec",
                "sh",
                "-lc",
                "herdr remote-client-bridge"
            ]
        );
    }

    #[test]
    fn the_default_distribution_passes_no_name() {
        let command = wsl_shell_command(None);
        assert_eq!(args(&command), ["--exec", "sh", "-lc"]);
    }
}
