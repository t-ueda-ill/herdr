//! The host-side argv of the overlay pane that edits a file inside a pane's
//! environment. The overlay is interactive, so unlike [`super::exec`] it uses a
//! tty and may prompt (an ssh password, for example).

use crate::container::launch::BASH_OR_SH_PROBE;
use crate::container::ContainerShell;
use crate::ssh_host::launch::{shell_quote, ssh_command_argv};

use super::exec::PaneEnvironment;

/// Run by a POSIX shell with the file as `$1`. Why `eval` and not a plain
/// `${EDITOR:-vi} "$1"`: zsh does not split an unquoted expansion, so
/// `EDITOR='code --wait'` would be one command name there.
/// Why `\$edit_file`: the path must reach the editor as data, never as shell text.
pub(crate) const EDITOR_SCRIPT: &str = r#"edit_file=$1; eval "${EDITOR:-vi} \"\$edit_file\"""#;

/// Same, with the directory to start in as `$1` and the file as `$2`.
const SSH_INNER_SCRIPT: &str =
    r#"[ -n "$1" ] && cd -- "$1" 2>/dev/null; edit_file=$2; eval "${EDITOR:-vi} \"\$edit_file\"""#;

/// Runs under `sh` whatever the account's login shell is, so it needs no
/// knowledge of fish or csh syntax. `$1` is the directory, `$2` the file.
///
/// The user's `EDITOR` lives in their login environment: a sh-family shell
/// runs the whole script itself (`-l` reads the profile files); any other
/// shell only reports `EDITOR`, which the POSIX `sh` then uses.
/// Why not `-i`: an interactive shell would read `.bashrc`-style files that may
/// print banners or start a multiplexer.
const SSH_WRAPPER: &str = r#"
case "${SHELL##*/}" in
  sh|bash|zsh|dash|ash|ksh|mksh|yash)
    exec "$SHELL" -l -c "$0" sh "$1" "$2" ;;
esac
if [ -n "$SHELL" ]; then
  EDITOR=$("$SHELL" -l -c 'printf "%s" "$EDITOR"' </dev/null 2>/dev/null)
  export EDITOR
fi
exec sh -c "$0" sh "$1" "$2"
"#;

/// Runs under `sh` inside a container whose configured shell cannot run POSIX
/// scripts (fish). `$0` is the editor script, `$1` the shell, `$2` `1` when the
/// pane uses a login shell, `$3` the file.
/// Why not run the script in that shell: `docker exec` does not inherit the
/// pane shell's environment, so only the shell's own startup files know `EDITOR`.
const CONTAINER_FALLBACK_WRAPPER: &str = r#"
if [ "$2" = 1 ]; then
  reported=$("$1" -l -c 'printf "%s" "$EDITOR"' </dev/null 2>/dev/null)
else
  reported=$("$1" -c 'printf "%s" "$EDITOR"' </dev/null 2>/dev/null)
fi
if [ -n "$reported" ]; then
  EDITOR=$reported
  export EDITOR
fi
exec sh -c "$0" sh "$3"
"#;

/// The body of [`OPEN_SCRIPT`], as a literal so the ssh variant can prefix it.
macro_rules! open_script_body {
    () => {
        r#"open_file=$1; open_line=$2; open_mode=$3
takes_line() {
  case "${1##*/}" in
    vi|less|more) "$1" --version </dev/null >/dev/null 2>&1 ;;
    vim|nvim|view|nano|emacs|emacsclient|micro|kak|joe|mg|ne|most) return 0 ;;
    *) return 1 ;;
  esac
}
at_line() { [ -n "$open_line" ] && takes_line "$1"; }
ascii_locale() {
  if command -v locale >/dev/null 2>&1; then
    case $(locale charmap 2>/dev/null) in
      ANSI_X3.4-*|US-ASCII|ASCII|646) return 0 ;;
      *) return 1 ;;
    esac
  fi
  case ${LC_ALL:-${LC_CTYPE:-${LANG-}}} in ''|C|POSIX) return 0 ;; *) return 1 ;; esac
}
if [ "$open_mode" = pager ]; then
  open_pager=$PAGER
  if [ -z "$open_pager" ]; then
    if command -v less >/dev/null 2>&1; then open_pager=less
    elif command -v more >/dev/null 2>&1; then open_pager=more
    else open_pager=cat; fi
  fi
  open_program=${open_pager%% *}
  open_wait=1
  case "${open_program##*/}" in
    less)
      open_wait=
      if [ -z "${LESSCHARSET-}${LESSCHARDEF-}" ] && ascii_locale; then
        LESSCHARSET=utf-8; export LESSCHARSET
      fi
      if "$open_program" --version </dev/null >/dev/null 2>&1; then open_pager="$open_pager -+F"; fi ;;
  esac
  if at_line "$open_program"; then eval "$open_pager \"+\$open_line\" \"\$open_file\""
  else eval "$open_pager \"\$open_file\""; fi
  if [ -n "$open_wait" ]; then printf '\n[press Enter] '; read open_line || :; fi
else
  open_editor=${EDITOR:-vi}
  if at_line "${open_editor%% *}"; then eval "$open_editor \"+\$open_line\" \"\$open_file\""
  else eval "$open_editor \"\$open_file\""; fi
fi"#
    };
}

/// Run by a POSIX shell with the file as `$1`, the line as `$2` (may be
/// empty) and `editor` or `pager` as `$3`. The pager falls back from `PAGER`
/// to `less`, `more`, then `cat`. The overlay closes as soon as its process
/// exits, so every pager but `less` is followed by a wait for Enter: `more`
/// and `cat` end at the last line. GNU `less` gets `-+F` so a `LESS=-F` from
/// the user's profile does not quit on a short file; BusyBox `less` never
/// quits by itself.
/// In an ASCII locale, common in containers and ssh sessions, `less` would show
/// UTF-8 text as `<E3><81>` and ask whether it is a binary file, so it is told
/// UTF-8. Why `locale charmap` before the variables: a locale that is named but
/// not installed also ends up ASCII. Why not set `LC_ALL`: no UTF-8 locale name
/// exists everywhere, and it would replace the user's other settings.
/// Why `+N` only for named programs: `cat`, `code` and BusyBox's `vi`, `less`
/// and `more` would open a file called `+N`. BusyBox applets refuse
/// `--version`, which tells them from the ones that take a line.
pub(crate) const OPEN_SCRIPT: &str = open_script_body!();

/// [`OPEN_SCRIPT`] after entering the directory in `$1`.
const SSH_OPEN_INNER_SCRIPT: &str = concat!(
    "[ -n \"$1\" ] && cd -- \"$1\" 2>/dev/null; shift\n",
    open_script_body!()
);

/// [`SSH_WRAPPER`] for [`SSH_OPEN_INNER_SCRIPT`]: four arguments, and the
/// login environment's `PAGER` as well as `EDITOR`.
const SSH_OPEN_WRAPPER: &str = r#"
case "${SHELL##*/}" in
  sh|bash|zsh|dash|ash|ksh|mksh|yash)
    exec "$SHELL" -l -c "$0" sh "$1" "$2" "$3" "$4" ;;
esac
if [ -n "$SHELL" ]; then
  EDITOR=$("$SHELL" -l -c 'printf "%s" "$EDITOR"' </dev/null 2>/dev/null)
  PAGER=$("$SHELL" -l -c 'printf "%s" "$PAGER"' </dev/null 2>/dev/null)
  export EDITOR PAGER
fi
exec sh -c "$0" sh "$1" "$2" "$3" "$4"
"#;

/// [`CONTAINER_FALLBACK_WRAPPER`] for [`OPEN_SCRIPT`]: `$3` file, `$4` line,
/// `$5` mode, and the shell's `PAGER` as well as `EDITOR`.
const CONTAINER_OPEN_FALLBACK_WRAPPER: &str = r#"
if [ "$2" = 1 ]; then flag=-l; else flag=; fi
reported=$("$1" $flag -c 'printf "%s" "$EDITOR"' </dev/null 2>/dev/null)
if [ -n "$reported" ]; then EDITOR=$reported; export EDITOR; fi
reported=$("$1" $flag -c 'printf "%s" "$PAGER"' </dev/null 2>/dev/null)
if [ -n "$reported" ]; then PAGER=$reported; export PAGER; fi
exec sh -c "$0" sh "$3" "$4" "$5"
"#;

/// The body of [`RUN_SCRIPT`]. A program the environment lacks is named and
/// waited on, since the overlay closes as soon as its process exits and the
/// request has already answered by then.
macro_rules! run_script_body {
    () => {
        r#"if ! command -v "$1" >/dev/null 2>&1; then
  printf '%s: command not found\n' "$1" >&2
  printf 'Press Enter to close. '
  read -r _ || :
  exit 127
fi
exec "$@""#
    };
}

/// Runs its arguments as the program and its arguments, as data: for
/// `pane.directory.open_file_with`.
const RUN_SCRIPT: &str = run_script_body!();

/// [`RUN_SCRIPT`] after entering the directory in `$1`.
const SSH_RUN_INNER_SCRIPT: &str = concat!(
    "[ -n \"$1\" ] && cd -- \"$1\" 2>/dev/null; shift\n",
    run_script_body!()
);

/// [`SSH_WRAPPER`] for [`SSH_RUN_INNER_SCRIPT`]: any number of arguments.
/// Why the login shell for sh-family accounts: the program is often in a
/// directory only the profile adds to `PATH` (`~/.local/bin`).
const SSH_RUN_WRAPPER: &str = r#"
case "${SHELL##*/}" in
  sh|bash|zsh|dash|ash|ksh|mksh|yash)
    exec "$SHELL" -l -c "$0" sh "$@" ;;
esac
exec sh -c "$0" sh "$@"
"#;

/// [`CONTAINER_FALLBACK_WRAPPER`] for [`RUN_SCRIPT`]: the shell (`$1`) and
/// login mode (`$2`) are not needed, since nothing is read from them.
const CONTAINER_RUN_FALLBACK_WRAPPER: &str = r#"
shift 2
exec sh -c "$0" sh "$@"
"#;

/// The scripts one kind of overlay runs, by transport.
struct Opener<'a> {
    script: &'a str,
    ssh_inner: &'a str,
    ssh_wrapper: &'a str,
    container_wrapper: &'a str,
    /// Positional arguments after the directory (ssh) or the shell (fallback).
    args: Vec<&'a str>,
}

/// Shells whose `-c` accepts the POSIX scripts above.
fn is_sh_family(shell: &str) -> bool {
    let name = shell.rsplit('/').next().unwrap_or(shell);
    matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" | "mksh" | "yash"
    )
}

/// `cwd` is the pane's own directory, so relative paths in `$EDITOR`'s
/// config and git discovery behave as they do in the pane.
///
/// Containers use the pane's login mode. An ssh pane is `ssh -t host` with no
/// command, which sshd answers with a login shell, so the editor always gets
/// one too.
pub(crate) fn editor_argv(
    env: &PaneEnvironment,
    cwd: Option<&str>,
    login: bool,
    path: &str,
) -> Vec<String> {
    overlay_argv(
        env,
        cwd,
        login,
        Opener {
            script: EDITOR_SCRIPT,
            ssh_inner: SSH_INNER_SCRIPT,
            ssh_wrapper: SSH_WRAPPER,
            container_wrapper: CONTAINER_FALLBACK_WRAPPER,
            args: vec![path],
        },
    )
}

/// Like [`editor_argv`], at `line` and in the editor or the pager.
pub(crate) fn open_argv(
    env: &PaneEnvironment,
    cwd: Option<&str>,
    login: bool,
    path: &str,
    line: Option<std::num::NonZeroU32>,
    mode: crate::api::schema::OpenFileMode,
) -> Vec<String> {
    let line = line.map(|line| line.to_string()).unwrap_or_default();
    let mode = match mode {
        crate::api::schema::OpenFileMode::Editor => "editor",
        crate::api::schema::OpenFileMode::Pager => "pager",
    };
    overlay_argv(
        env,
        cwd,
        login,
        Opener {
            script: OPEN_SCRIPT,
            ssh_inner: SSH_OPEN_INNER_SCRIPT,
            ssh_wrapper: SSH_OPEN_WRAPPER,
            container_wrapper: CONTAINER_OPEN_FALLBACK_WRAPPER,
            args: vec![path, &line, mode],
        },
    )
}

/// Like [`editor_argv`], running `argv` (the program first) instead of an
/// editor.
pub(crate) fn run_argv(
    env: &PaneEnvironment,
    cwd: Option<&str>,
    login: bool,
    argv: &[String],
) -> Vec<String> {
    overlay_argv(
        env,
        cwd,
        login,
        Opener {
            script: RUN_SCRIPT,
            ssh_inner: SSH_RUN_INNER_SCRIPT,
            ssh_wrapper: SSH_RUN_WRAPPER,
            container_wrapper: CONTAINER_RUN_FALLBACK_WRAPPER,
            args: argv.iter().map(String::as_str).collect(),
        },
    )
}

fn overlay_argv(
    env: &PaneEnvironment,
    cwd: Option<&str>,
    login: bool,
    opener: Opener<'_>,
) -> Vec<String> {
    let args = || opener.args.iter().map(|arg| (*arg).to_owned());
    match env {
        PaneEnvironment::Container(launch) => {
            let mut docker = vec!["exec".to_owned(), "-it".to_owned()];
            if let Some(user) = &launch.user {
                docker.extend(["-u".to_owned(), user.clone()]);
            }
            if let Some(cwd) = cwd {
                docker.extend(["-w".to_owned(), cwd.to_owned()]);
            }
            docker.push(launch.id.clone());
            let strs = |parts: &[&str]| -> Vec<String> {
                parts.iter().map(|part| (*part).to_owned()).collect()
            };
            match &launch.shell {
                ContainerShell::Explicit(shell) if is_sh_family(shell) => {
                    docker.push(shell.clone());
                    docker.extend(login.then(|| "-l".to_owned()));
                    docker.extend(strs(&["-c", opener.script, "sh"]));
                    docker.extend(args());
                }
                // Why a wrapper: a fish label's `-c` cannot run the POSIX script.
                ContainerShell::Explicit(shell) => {
                    docker.extend(strs(&["sh", "-c", opener.container_wrapper, opener.script]));
                    docker.extend([shell.clone(), if login { "1" } else { "0" }.to_owned()]);
                    docker.extend(args());
                }
                ContainerShell::BashOrSh => {
                    docker.extend(strs(&["sh", "-c", BASH_OR_SH_PROBE, "sh"]));
                    docker.extend(login.then(|| "-l".to_owned()));
                    docker.extend(strs(&["-c", opener.script, "sh"]));
                    docker.extend(args());
                }
            }
            match &launch.ssh {
                None => std::iter::once("docker".to_owned()).chain(docker).collect(),
                Some(ssh) => {
                    // Why one quoted string: ssh joins its arguments with spaces
                    // for the remote login shell, which would re-split the script.
                    let command = std::iter::once("docker".to_owned())
                        .chain(docker.iter().map(|arg| shell_quote(arg)))
                        .collect::<Vec<_>>()
                        .join(" ");
                    lossy(ssh_command_argv(ssh, command.into()))
                }
            }
        }
        PaneEnvironment::Ssh(launch) => {
            // `sh -c WRAPPER INNER CWD ARGS…`: `$0` of the wrapper is the inner script.
            let command = ["sh", "-c", opener.ssh_wrapper, opener.ssh_inner]
                .into_iter()
                .chain([cwd.unwrap_or("")])
                .chain(opener.args.iter().copied())
                .map(shell_quote)
                .collect::<Vec<_>>()
                .join(" ");
            lossy(ssh_command_argv(launch, command.into()))
        }
    }
}

fn lossy(argv: Vec<std::ffi::OsString>) -> Vec<String> {
    argv.into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{ContainerLaunch, ContainerRef};
    use crate::ssh_host::SshLaunch;

    fn container(shell: ContainerShell, ssh: Option<SshLaunch>) -> PaneEnvironment {
        PaneEnvironment::Container(Box::new(ContainerLaunch {
            reference: ContainerRef::Name("scratch".into()),
            canonical: "scratch".into(),
            id: "cid".into(),
            workdir: Some("/work".into()),
            start_dir: None,
            user: Some("dev".into()),
            shell,
            ssh,
        }))
    }

    fn ssh() -> SshLaunch {
        SshLaunch::new("deploy@devbox".into(), Some("/tmp/ctl-%C".into())).unwrap()
    }

    #[test]
    fn container_editor_enters_as_the_pane_user_in_the_pane_directory_with_a_tty() {
        let argv = editor_argv(
            &container(ContainerShell::BashOrSh, None),
            Some("/srv/app"),
            false,
            "/srv/app/main.rs",
        );

        assert_eq!(
            argv,
            [
                "docker",
                "exec",
                "-it",
                "-u",
                "dev",
                "-w",
                "/srv/app",
                "cid",
                "sh",
                "-c",
                BASH_OR_SH_PROBE,
                "sh",
                "-c",
                EDITOR_SCRIPT,
                "sh",
                "/srv/app/main.rs"
            ]
        );
    }

    #[test]
    fn container_editor_uses_the_labelled_shell_and_the_pane_login_mode() {
        let argv = editor_argv(
            &container(ContainerShell::Explicit("/bin/zsh".into()), None),
            None,
            true,
            "/f",
        );

        assert_eq!(
            argv,
            [
                "docker",
                "exec",
                "-it",
                "-u",
                "dev",
                "cid",
                "/bin/zsh",
                "-l",
                "-c",
                EDITOR_SCRIPT,
                "sh",
                "/f"
            ]
        );
    }

    #[test]
    fn container_editor_asks_a_non_posix_shell_for_editor_through_a_sh_wrapper() {
        let argv = editor_argv(
            &container(ContainerShell::Explicit("/usr/bin/fish".into()), None),
            None,
            true,
            "/f",
        );

        assert_eq!(
            argv,
            [
                "docker",
                "exec",
                "-it",
                "-u",
                "dev",
                "cid",
                "sh",
                "-c",
                CONTAINER_FALLBACK_WRAPPER,
                EDITOR_SCRIPT,
                "/usr/bin/fish",
                "1",
                "/f"
            ]
        );
    }

    /// Runs what `docker exec` would run inside the container, with a fake
    /// shell that answers like fish: it only knows how to print `EDITOR`.
    #[cfg(unix)]
    fn run_container_with_fake_fish(login: bool, inherited_editor: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let tools =
            std::env::temp_dir().join(format!("herdr-cfish-{}-{login}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        let fish = tools.join("fish");
        let expected = if login { "-l -c" } else { "-c" };
        std::fs::write(
            &fish,
            format!(
                "#!/bin/sh\ncase \"$*\" in \"{expected} \"*EDITOR*) printf '%s' \"printf '%s|' FISH-EDITOR\" ;; *) echo fish-ran-script; exit 1 ;; esac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fish, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shell = fish.to_str().unwrap().to_owned();
        let argv = editor_argv(
            &container(ContainerShell::Explicit(shell), None),
            None,
            login,
            "/a b/$(id)",
        );
        let inside = &argv[argv.iter().position(|arg| arg == "cid").unwrap() + 1..];
        let output = std::process::Command::new(&inside[0])
            .args(&inside[1..])
            .env("EDITOR", inherited_editor)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&tools);
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn container_editor_uses_the_editor_a_non_posix_shell_reports_with_the_pane_login_mode() {
        assert_eq!(
            run_container_with_fake_fish(true, "ignored"),
            "FISH-EDITOR|/a b/$(id)|"
        );
        assert_eq!(
            run_container_with_fake_fish(false, "ignored"),
            "FISH-EDITOR|/a b/$(id)|"
        );
    }

    #[cfg(unix)]
    #[test]
    fn container_editor_keeps_the_inherited_editor_when_the_non_posix_shell_reports_none() {
        let tools = std::env::temp_dir().join(format!("herdr-cfish-none-{}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        let fish = tools.join("fish");
        std::fs::write(&fish, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fish, std::fs::Permissions::from_mode(0o755)).unwrap();
        let argv = editor_argv(
            &container(
                ContainerShell::Explicit(fish.to_str().unwrap().into()),
                None,
            ),
            None,
            false,
            "/f",
        );
        let inside = &argv[argv.iter().position(|arg| arg == "cid").unwrap() + 1..];
        let output = std::process::Command::new(&inside[0])
            .args(&inside[1..])
            .env("EDITOR", "printf '%s|' INHERITED")
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&tools);

        assert_eq!(String::from_utf8_lossy(&output.stdout), "INHERITED|/f|");
    }

    #[test]
    fn container_editor_on_an_ssh_host_runs_docker_through_ssh_with_a_tty() {
        let argv = editor_argv(
            &container(ContainerShell::Explicit("/bin/sh".into()), Some(ssh())),
            Some("/w"),
            false,
            "/it's",
        );

        assert_eq!(argv[0], "ssh");
        assert!(argv.iter().any(|arg| arg == "-t"));
        assert!(argv.iter().any(|arg| arg == "RemoteCommand=none"));
        assert_eq!(argv[argv.len() - 2], "deploy@devbox");
        assert_eq!(
            argv.last().unwrap(),
            &format!(
                "docker 'exec' '-it' '-u' 'dev' '-w' '/w' 'cid' '/bin/sh' '-c' '{}' 'sh' '/it'\\''s'",
                EDITOR_SCRIPT.replace('\'', r"'\''")
            )
        );
    }

    #[test]
    fn ssh_editor_uses_the_pane_control_path_and_a_tty_without_batch_mode() {
        let argv = editor_argv(&PaneEnvironment::Ssh(ssh()), Some("/w"), false, "/a b");

        assert_eq!(
            argv[..8],
            [
                "ssh",
                "-C",
                "-S",
                "/tmp/ctl-%C",
                "-o",
                "ControlMaster=auto",
                "-o",
                "ControlPersist=600"
            ]
        );
        assert!(argv.iter().any(|arg| arg == "-t"));
        assert!(!argv.iter().any(|arg| arg.contains("BatchMode")));
    }

    #[test]
    fn ssh_editor_is_the_same_whatever_the_host_shell_mode() {
        let env = PaneEnvironment::Ssh(ssh());

        assert_eq!(
            editor_argv(&env, Some("/w"), true, "/f"),
            editor_argv(&env, Some("/w"), false, "/f")
        );
    }

    #[test]
    fn ssh_editor_command_is_single_quoted_words_a_fish_login_shell_can_read() {
        let argv = editor_argv(&PaneEnvironment::Ssh(ssh()), Some("/w d"), false, "/it's");
        let command = argv.last().unwrap();

        assert!(command.starts_with("'sh' '-c' '"), "{command}");
        assert!(command.ends_with("'/w d' '/it'\\''s'"), "{command}");
    }

    /// Runs the remote command string the way the account's login shell
    /// would, with a chosen `$SHELL` and `$EDITOR`.
    #[cfg(unix)]
    fn run_remote(shell: &str, editor: &str, cwd: Option<&str>, path: &str) -> String {
        let argv = editor_argv(&PaneEnvironment::Ssh(ssh()), cwd, false, path);
        let command = argv.last().unwrap();
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .env("SHELL", shell)
            .env("EDITOR", editor)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn ssh_editor_splits_a_multiword_editor_and_passes_the_path_as_one_argument() {
        let out = run_remote("/bin/sh", "printf '%s|' EDITOR-ARG", None, "/a b/$(id)'x");

        assert_eq!(out, "EDITOR-ARG|/a b/$(id)'x|");
    }

    #[cfg(unix)]
    #[test]
    fn ssh_editor_starts_in_the_pane_directory_and_survives_a_missing_one() {
        let dir = std::env::temp_dir();
        let dir = std::fs::canonicalize(dir).unwrap();

        let there = run_remote("/bin/sh", "pwd -P #", Some(dir.to_str().unwrap()), "/f");
        let gone = run_remote("/bin/sh", "printf ran", Some("/nonexistent-herdr"), "/f");

        assert_eq!(there.trim(), dir.to_str().unwrap());
        assert_eq!(gone, "ran");
    }

    #[cfg(unix)]
    #[test]
    fn ssh_editor_reads_editor_from_a_non_posix_login_shell_and_runs_it_under_sh() {
        let tools = std::env::temp_dir().join(format!("herdr-fish-{}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        let fish = tools.join("fish");
        // Answers the EDITOR query and refuses the POSIX script, like fish.
        std::fs::write(
            &fish,
            "#!/bin/sh\ncase \"$*\" in *EDITOR*) printf '%s' \"printf '%s|' FISH-EDITOR\" ;; *) echo fish-ran-script; exit 1 ;; esac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fish, std::fs::Permissions::from_mode(0o755)).unwrap();

        let out = run_remote(fish.to_str().unwrap(), "ignored", None, "/f");
        let _ = std::fs::remove_dir_all(&tools);

        assert_eq!(out, "FISH-EDITOR|/f|");
    }

    /// Fake `vim` and `less` that print `NAME|arg|…`, and accept `--version`.
    #[cfg(unix)]
    fn fake_tools(name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let tools = std::env::temp_dir().join(format!("herdr-open-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        for tool in ["vim", "less"] {
            let path = tools.join(tool);
            std::fs::write(
                &path,
                format!("#!/bin/sh\nprintf '{tool}|'; printf '%s|' \"$@\"\n"),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        tools
    }

    /// Runs `open_argv`'s ssh command string like the account's login shell.
    #[cfg(unix)]
    fn run_remote_open(
        shell: &str,
        vars: &[(&str, &str)],
        line: Option<u32>,
        mode: crate::api::schema::OpenFileMode,
    ) -> String {
        let argv = open_argv(
            &PaneEnvironment::Ssh(ssh()),
            None,
            false,
            "/a b/$(id)'x",
            line.and_then(std::num::NonZeroU32::new),
            mode,
        );
        let tools = fake_tools("ssh");
        let path = format!(
            "{}:{}",
            tools.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(argv.last().unwrap())
            .env("SHELL", shell)
            .env("PATH", path)
            .env_remove("EDITOR")
            .env_remove("PAGER");
        for (key, value) in vars {
            command.env(key, value);
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn ssh_open_passes_the_line_to_the_editor_or_pager_and_the_path_as_one_argument() {
        use crate::api::schema::OpenFileMode;
        // Absolute: a login shell's profile may reset PATH (Debian does for root).
        let tools = fake_tools("ssh");
        let vim = tools.join("vim").display().to_string();
        let less = tools.join("less").display().to_string();

        let editor = run_remote_open(
            "/bin/sh",
            &[("EDITOR", &vim)],
            Some(9),
            OpenFileMode::Editor,
        );
        let pager = run_remote_open("/bin/sh", &[("PAGER", &less)], None, OpenFileMode::Pager);
        let unknown = run_remote_open(
            "/bin/sh",
            &[("EDITOR", "printf '%s|' ED")],
            Some(9),
            OpenFileMode::Editor,
        );

        assert_eq!(editor, "vim|+9|/a b/$(id)'x|");
        assert_eq!(pager, "less|-+F|/a b/$(id)'x|");
        assert_eq!(unknown, "ED|/a b/$(id)'x|");
    }

    /// The `LESSCHARSET` a fake GNU `less` sees when the open script starts it
    /// with only `vars` set. `charmap` is what `locale charmap` answers; `None`
    /// is a system without `locale`.
    #[cfg(unix)]
    fn pager_charset(name: &str, charmap: Option<&str>, vars: &[(&str, &str)]) -> String {
        pager_charset_with("-c", name, charmap, vars)
    }

    /// [`pager_charset`] with the shell started by `flag` instead of `-c`.
    #[cfg(unix)]
    fn pager_charset_with(
        flag: &str,
        name: &str,
        charmap: Option<&str>,
        vars: &[(&str, &str)],
    ) -> String {
        use std::os::unix::fs::PermissionsExt;
        let tools =
            std::env::temp_dir().join(format!("herdr-charset-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tools);
        std::fs::create_dir_all(&tools).unwrap();
        let tool = |name: &str, body: &str| {
            let path = tools.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool(
            "less",
            "[ \"$1\" = --version ] || printf '%s' \"${LESSCHARSET-unset}\"",
        );
        if let Some(charmap) = charmap {
            tool("locale", &format!("[ \"$1\" = charmap ] && echo {charmap}"));
        }
        let output = std::process::Command::new("/bin/sh")
            .args([flag, OPEN_SCRIPT, "sh", "/f", "", "pager"])
            .env_clear()
            .env("PATH", &tools)
            .envs(vars.iter().copied())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&tools);
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn less_reads_utf8_where_the_locale_is_ascii() {
        for charmap in ["ANSI_X3.4-1968", "US-ASCII", "ASCII", "646"] {
            assert_eq!(
                pager_charset("ascii", Some(charmap), &[]),
                "utf-8",
                "{charmap}"
            );
        }
        // The locale the client sent is not installed there.
        assert_eq!(
            pager_charset("ascii", Some("ANSI_X3.4-1968"), &[("LANG", "ja_JP.UTF-8")]),
            "utf-8"
        );
    }

    #[cfg(unix)]
    #[test]
    fn less_keeps_a_non_ascii_locale_and_the_users_own_charset() {
        for charmap in ["UTF-8", "EUC-JP"] {
            assert_eq!(
                pager_charset("kept", Some(charmap), &[]),
                "unset",
                "{charmap}"
            );
        }
        assert_eq!(
            pager_charset("kept", Some("US-ASCII"), &[("LESSCHARSET", "latin1")]),
            "latin1"
        );
        assert_eq!(
            pager_charset("kept", Some("US-ASCII"), &[("LESSCHARDEF", "8bcccb95.")]),
            "unset"
        );
    }

    #[cfg(unix)]
    #[test]
    fn less_without_the_locale_command_goes_by_the_locale_variables() {
        for (vars, expected) in [
            (&[][..], "utf-8"),
            (&[("LANG", "C")], "utf-8"),
            (&[("LANG", "ja_JP.UTF-8"), ("LC_ALL", "POSIX")], "utf-8"),
            (&[("LANG", "C"), ("LC_CTYPE", "C.UTF-8")], "unset"),
            (&[("LANG", "ja_JP.eucJP")], "unset"),
        ] {
            assert_eq!(pager_charset("nolocale", None, vars), expected, "{vars:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn less_opens_in_a_shell_that_refuses_unset_variables() {
        for charmap in [Some("US-ASCII"), None] {
            assert_eq!(
                pager_charset_with("-uc", "nounset", charmap, &[("PAGER", "less")]),
                "utf-8",
                "{charmap:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn ssh_run_passes_every_argument_as_data_in_the_pane_directory() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let argv = run_argv(
            &PaneEnvironment::Ssh(ssh()),
            dir.to_str(),
            false,
            &[
                "sh".into(),
                "-c".into(),
                "pwd -P; printf '%s|' \"$@\"".into(),
                "x".into(),
                "/a b/$(id)'x".into(),
                "+3".into(),
            ],
        );
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(argv.last().unwrap())
            .env("SHELL", "/bin/sh")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);

        assert_eq!(out, format!("{}\n/a b/$(id)'x|+3|", dir.display()));
    }

    #[cfg(unix)]
    #[test]
    fn ssh_run_names_a_missing_program_and_waits_before_the_overlay_closes() {
        let argv = run_argv(
            &PaneEnvironment::Ssh(ssh()),
            None,
            false,
            &["herdr-no-such-program".into(), "/srv/a.tsv".into()],
        );
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(argv.last().unwrap())
            .env("SHELL", "/bin/sh")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(127));
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            shown.contains("herdr-no-such-program: command not found"),
            "{shown}"
        );
        assert!(shown.contains("Press Enter"), "{shown}");
    }

    #[test]
    fn container_run_keeps_the_arguments_after_the_script() {
        let argv = run_argv(
            &container(ContainerShell::BashOrSh, None),
            Some("/srv"),
            true,
            &["vd".into(), "/srv/a.tsv".into()],
        );

        assert_eq!(
            &argv[..8],
            ["docker", "exec", "-it", "-u", "dev", "-w", "/srv", "cid"]
        );
        assert_eq!(
            &argv[argv.len() - 4..],
            [RUN_SCRIPT, "sh", "vd", "/srv/a.tsv"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn ssh_open_reads_pager_from_a_non_posix_login_shell() {
        let tools = std::env::temp_dir().join(format!("herdr-fish-open-{}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        let fish = tools.join("fish");
        std::fs::write(
            &fish,
            "#!/bin/sh\ncase \"$*\" in *PAGER*) printf '%s' less ;; *EDITOR*) ;; *) echo fish-ran-script; exit 1 ;; esac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fish, std::fs::Permissions::from_mode(0o755)).unwrap();

        let out = run_remote_open(
            fish.to_str().unwrap(),
            &[],
            Some(3),
            crate::api::schema::OpenFileMode::Pager,
        );
        let _ = std::fs::remove_dir_all(&tools);

        assert_eq!(out, "less|-+F|+3|/a b/$(id)'x|");
    }

    #[cfg(unix)]
    #[test]
    fn container_open_asks_a_non_posix_shell_for_pager_and_keeps_the_arguments_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let tools = std::env::temp_dir().join(format!("herdr-cfish-open-{}", std::process::id()));
        std::fs::create_dir_all(&tools).unwrap();
        let fish = tools.join("fish");
        std::fs::write(
            &fish,
            "#!/bin/sh\ncase \"$*\" in \"-l -c \"*PAGER*) printf '%s' less ;; \"-l -c \"*EDITOR*) ;; *) echo fish-ran-script; exit 1 ;; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&fish, std::fs::Permissions::from_mode(0o755)).unwrap();
        let argv = open_argv(
            &container(
                ContainerShell::Explicit(fish.to_str().unwrap().into()),
                None,
            ),
            None,
            true,
            "/a b",
            std::num::NonZeroU32::new(4),
            crate::api::schema::OpenFileMode::Pager,
        );
        let inside = &argv[argv.iter().position(|arg| arg == "cid").unwrap() + 1..];
        let fakes = fake_tools("container");
        let output = std::process::Command::new(&inside[0])
            .args(&inside[1..])
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    fakes.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env_remove("PAGER")
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&tools);

        assert_eq!(String::from_utf8_lossy(&output.stdout), "less|-+F|+4|/a b|");
    }

    #[test]
    fn open_without_a_line_or_with_the_editor_keeps_the_editor_argv_shape() {
        let env = container(ContainerShell::Explicit("bash".into()), None);
        let open = open_argv(
            &env,
            Some("/w"),
            false,
            "/f",
            None,
            crate::api::schema::OpenFileMode::Editor,
        );

        assert_eq!(&open[open.len() - 3..], ["/f", "", "editor"]);
        assert!(open.contains(&OPEN_SCRIPT.to_owned()));
    }
}
