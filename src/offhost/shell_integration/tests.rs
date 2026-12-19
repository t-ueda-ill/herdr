use super::*;
use crate::integration::remote_shell::{remote_shell_manual_install, RemoteShell};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("herdr-launcher-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn installed(shell: &str) -> bool {
    Command::new(shell).arg("--version").output().is_ok()
        || Command::new(shell).args(["-c", "exit 0"]).output().is_ok()
}

fn fake_shell(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\necho \"pwd=$(pwd) args=$*\"\n").expect("fake shell");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("chmod");
    path
}

/// Runs the launcher without a terminal and returns stdout.
fn run_launcher(args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut command = Command::new("sh");
    command
        .args(["-c", LAUNCHER, "sh"])
        .args(args)
        .stdin(Stdio::null());
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().expect("sh runs");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn strings(argv: Vec<OsString>) -> Vec<String> {
    argv.into_iter()
        .map(|arg| arg.into_string().expect("utf-8"))
        .collect()
}

#[test]
fn launcher_enters_the_start_dir_before_the_shell_starts() {
    let dir = scratch("enter");
    let shell = fake_shell(&dir, "fake");
    let out = run_launcher(
        &[dir.to_str().unwrap(), shell.to_str().unwrap(), "0", "", ""],
        &[],
    );
    assert_eq!(out.trim(), format!("pwd={} args=", dir.display()));
}

#[test]
fn launcher_stays_where_it_is_when_the_start_dir_is_missing() {
    let dir = scratch("missing");
    let shell = fake_shell(&dir, "fake");
    let out = run_launcher(
        &["/nonexistent/herdr", shell.to_str().unwrap(), "0", "", ""],
        &[],
    );
    let here = std::env::current_dir().unwrap();
    assert_eq!(out.trim(), format!("pwd={} args=", here.display()));
}

#[test]
fn launcher_stays_where_it_is_without_a_start_dir() {
    let dir = scratch("nostart");
    let shell = fake_shell(&dir, "fake");
    let out = run_launcher(&["", shell.to_str().unwrap(), "0", "", ""], &[]);
    let here = std::env::current_dir().unwrap();
    assert_eq!(out.trim(), format!("pwd={} args=", here.display()));
}

#[test]
fn launcher_passes_the_login_flag_to_the_plain_shell() {
    let dir = scratch("login");
    let shell = fake_shell(&dir, "fake");
    let out = run_launcher(&["", shell.to_str().unwrap(), "1", "", ""], &[]);
    assert!(out.trim().ends_with("args=-l"), "{out}");
}

#[test]
fn launcher_runs_the_account_shell_when_none_is_named() {
    let dir = scratch("account");
    let shell = fake_shell(&dir, "fake");
    let out = run_launcher(
        &["", "", "0", "", ""],
        &[("SHELL", shell.to_str().unwrap())],
    );
    assert!(out.contains("args="), "{out}");
}

#[test]
fn launcher_picks_bash_when_bash_or_sh_and_bash_exists() {
    let dir = scratch("probe");
    fake_shell(&dir, "bash");
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let out = run_launcher(&["", "bash-or-sh", "1", "", ""], &[("PATH", &path)]);
    assert!(out.trim().ends_with("args=-l"), "{out}");
}

#[test]
fn launcher_starts_a_plain_shell_when_mktemp_fails() {
    let dir = scratch("mktemp");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    fake_shell(&bin, "bash");
    let mktemp = bin.join("mktemp");
    std::fs::write(&mktemp, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&mktemp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let out = run_launcher(
        &["", "bash", "0", "body", "body"],
        &[("PATH", &path), ("TMPDIR", dir.to_str().unwrap())],
    );
    assert_eq!(
        out.trim(),
        format!("pwd={} args=", std::env::current_dir().unwrap().display())
    );
}

#[test]
fn launcher_starts_a_plain_shell_for_a_shell_it_cannot_integrate_with() {
    let dir = scratch("other");
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let shell = fake_shell(&dir, "ksh");
    let out = run_launcher(
        &["", shell.to_str().unwrap(), "0", "body", "body"],
        &[("TMPDIR", tmp.to_str().unwrap())],
    );
    assert!(out.contains("args="), "{out}");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

#[test]
fn launcher_script_is_valid_posix_sh() {
    for shell in ["sh", "dash", "bash"] {
        if !installed(shell) {
            continue;
        }
        let output = Command::new(shell)
            .args(["-n", "-c", LAUNCHER])
            .output()
            .expect("shell runs");
        assert!(
            output.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn posix_body_is_valid_in_bash_dash_and_zsh() {
    let body = injected_integration_posix();
    for shell in ["bash", "dash", "zsh"] {
        if !installed(shell) {
            continue;
        }
        let output = Command::new(shell)
            .args(["-n", "-c", &body])
            .output()
            .expect("shell runs");
        assert!(
            output.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn fish_body_is_valid_fish() {
    if !installed("fish") {
        return;
    }
    let output = Command::new("fish")
        .args(["-n", "-c", &injected_integration_fish()])
        .output()
        .expect("fish runs");
    assert!(output.status.success());
}

/// Output of an interactive shell started through the launcher on a pty.
/// The pty matters: the reports go to `/dev/tty`, which pipes do not have.
fn run_in_pty(args: &[&str], home: &Path, tmp: &Path, input: &str) -> String {
    run_in_pty_with_script(LAUNCHER, args, home, tmp, input)
}

fn run_in_pty_with_script(
    script: &str,
    args: &[&str],
    home: &Path,
    tmp: &Path,
    input: &str,
) -> String {
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize {
            rows: 24,
            cols: 200,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("pty");
    let mut command = portable_pty::CommandBuilder::new("sh");
    command.args(["-c", script, "sh"]);
    command.args(args);
    command.env_clear();
    command.env("PATH", "/usr/bin:/bin");
    command.env("HOME", home);
    command.env("TMPDIR", tmp);
    command.env("TERM", "dumb");
    command.env("HOSTNAME", "testhost");
    // Only dash and ash read it; it is where a user's sh rc lives.
    command.env("ENV", home.join(".shrc"));
    let mut child = pair.slave.spawn_command(command).expect("spawn");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().expect("reader");
    let mut writer = pair.master.take_writer().expect("writer");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    // The shell reads its input line by line, so each line waits for the
    // prompt before it is typed. Lines that start a program print no prompt;
    // those still go after the pause that used to cover every line.
    let mut out = Vec::new();
    for line in input.lines() {
        let typed_at = out.len();
        let pause = std::time::Instant::now() + Duration::from_millis(300);
        while !ends_at_prompt(&out[typed_at..]) {
            let left = pause.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            match rx.recv_timeout(left.min(Duration::from_millis(10))) {
                Ok(chunk) => out.extend(chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        writer
            .write_all(format!("{line}\n").as_bytes())
            .expect("write");
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => out.extend(chunk),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = child.kill();
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `output` ends with a shell prompt waiting for input, ignoring the
/// OSC reports an integrated prompt prints after its text.
fn ends_at_prompt(output: &[u8]) -> bool {
    let mut text = String::from_utf8_lossy(output).into_owned();
    while let Some(start) = text.rfind("\x1b]") {
        let tail = &text[start..];
        if !(tail.ends_with('\x07') || tail.ends_with("\x1b\\")) {
            break;
        }
        text.truncate(start);
    }
    ["$ ", "# ", "> "]
        .iter()
        .any(|prompt| text.ends_with(prompt))
}

/// Paths carried by OSC 7 reports, in order.
fn osc7_paths(output: &str) -> Vec<String> {
    output
        .split("\x1b]7;file://testhost")
        .skip(1)
        .filter_map(|rest| rest.split('\x07').next())
        .map(str::to_owned)
        .collect()
}

fn pty_report_test(shell: &str, rc_file: &str, rc_body: &str, login: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let root = scratch(&format!("pty-{shell}-{login}"));
    let home = root.join("home");
    let tmp = root.join("tmp");
    let tricky = root.join("a b%41");
    for dir in [&home, &tmp, &tricky] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(home.join(rc_file), rc_body).unwrap();
    let integration = injected_integration_posix();
    let input = format!(
        "cd '{}'\nprintf 'rc=%s\\n' \"$HERDR_TEST_RC\"\nexit",
        tricky.display()
    );
    let out = run_in_pty(
        &[
            root.to_str().unwrap(),
            shell,
            login,
            &integration,
            &injected_integration_fish(),
        ],
        &home,
        &tmp,
        &input,
    );
    let paths = osc7_paths(&out);
    let encoded = format!("{}/a b%2541", root.display());
    assert_eq!(
        paths.first().map(String::as_str),
        Some(root.to_str().unwrap()),
        "start report: {out:?}"
    );
    assert!(paths.contains(&encoded), "{paths:?} in {out:?}");
    assert!(out.contains("rc=yes"), "user rc file was not read: {out:?}");
    assert_eq!(
        std::fs::read_dir(&tmp).unwrap().count(),
        0,
        "the integration directory is removed"
    );
}

#[test]
fn bash_reports_its_directory_after_the_users_rc_file() {
    pty_report_test("bash", ".bashrc", "export HERDR_TEST_RC=yes\n", "0");
}

#[test]
fn login_bash_reads_the_profile_and_reports_its_directory() {
    pty_report_test("bash", ".bash_profile", "export HERDR_TEST_RC=yes\n", "1");
}

#[test]
fn dash_reports_its_directory_after_the_users_env_file() {
    if !installed("dash") {
        return;
    }
    let root = scratch("pty-dash-env");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // Why `ENV` through the launcher environment: the launcher keeps the
    // user's `$ENV` file, so it must still be sourced.
    let envfile = home.join("env");
    std::fs::write(&envfile, "HERDR_TEST_RC=yes\n").unwrap();
    let tmp = root.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let tricky = root.join("a b%41");
    std::fs::create_dir_all(&tricky).unwrap();
    let launcher_env = format!("ENV='{}'; export ENV; ", envfile.display());
    let wrapped = format!("{launcher_env}{LAUNCHER}");
    let integration = injected_integration_posix();
    let pair = (wrapped, integration);
    let out = {
        // Same pty harness, with the launcher text replaced by one that
        // exports `ENV` first.
        run_in_pty_with_script(
            &pair.0,
            &[root.to_str().unwrap(), "dash", "0", &pair.1, ""],
            &home,
            &tmp,
            &format!(
                "cd '{}'\nprintf 'rc=%s\\n' \"$HERDR_TEST_RC\"\nexit",
                tricky.display()
            ),
        )
    };
    let paths = osc7_paths(&out);
    assert_eq!(paths.first().map(String::as_str), root.to_str());
    assert!(
        paths.contains(&format!("{}/a b%2541", root.display())),
        "{out:?}"
    );
    assert!(out.contains("rc=yes"), "{out:?}");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

#[test]
fn bash_keeps_the_users_prompt_command() {
    if !installed("bash") {
        return;
    }
    let root = scratch("pty-bash-pc");
    let home = root.join("home");
    let tmp = root.join("tmp");
    for dir in [&home, &tmp] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        home.join(".bashrc"),
        "PROMPT_COMMAND='echo prompt-command-ran'\n",
    )
    .unwrap();
    let out = run_in_pty(
        &[
            root.to_str().unwrap(),
            "bash",
            "0",
            &injected_integration_posix(),
            "",
        ],
        &home,
        &tmp,
        "true\nexit",
    );
    assert!(out.contains("prompt-command-ran"), "{out:?}");
    assert!(!osc7_paths(&out).is_empty(), "{out:?}");
}

#[test]
fn zsh_reports_its_directory_after_the_users_rc_file() {
    if !installed("zsh") {
        return;
    }
    let root = scratch("pty-zsh");
    let home = root.join("home");
    let tmp = root.join("tmp");
    let tricky = root.join("a b%41");
    for dir in [&home, &tmp, &tricky] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(home.join(".zshrc"), "export HERDR_TEST_RC=yes\n").unwrap();
    let out = run_in_pty(
        &[
            root.to_str().unwrap(),
            "zsh",
            "0",
            &injected_integration_posix(),
            "",
        ],
        &home,
        &tmp,
        &format!(
            "cd '{}'\nprintf 'rc=%s\\n' \"$HERDR_TEST_RC\"\nexit",
            tricky.display()
        ),
    );
    let paths = osc7_paths(&out);
    assert!(
        paths.contains(&format!("{}/a b%2541", root.display())),
        "{out:?}"
    );
    assert!(out.contains("rc=yes"), "{out:?}");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

#[test]
fn fish_reports_its_directory_after_the_users_config() {
    if !installed("fish") {
        return;
    }
    let root = scratch("pty-fish");
    let home = root.join("home");
    let tmp = root.join("tmp");
    let tricky = root.join("a b%41");
    for dir in [&home, &tmp, &tricky] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let out = run_in_pty(
        &[
            root.to_str().unwrap(),
            "fish",
            "0",
            "",
            &injected_integration_fish(),
        ],
        &home,
        &tmp,
        &format!("cd '{}'\nexit", tricky.display()),
    );
    let paths = osc7_paths(&out);
    assert!(
        paths.contains(&format!("{}/a b%2541", root.display())),
        "{out:?}"
    );
}

#[test]
fn launcher_without_integration_starts_the_plain_shell_in_the_start_dir() {
    let argv = strings(launcher_argv(
        Some(Path::new("/srv/app")),
        LauncherShell::BashOrSh,
        true,
        false,
    ));
    assert_eq!(
        argv,
        [
            "sh",
            "-c",
            LAUNCHER,
            "sh",
            "/srv/app",
            "bash-or-sh",
            "1",
            "",
            ""
        ]
    );
}

#[test]
fn launcher_argv_carries_both_integration_bodies_when_enabled() {
    let argv = strings(launcher_argv(None, LauncherShell::Account, false, true));
    assert_eq!(argv[4..7], ["", "", "0"]);
    assert_eq!(argv[7], injected_integration_posix());
    assert_eq!(argv[8], injected_integration_fish());
}

#[test]
fn launcher_argv_names_an_explicit_shell() {
    let argv = strings(launcher_argv(
        None,
        LauncherShell::Explicit("/bin/zsh"),
        false,
        false,
    ));
    assert_eq!(argv[5], "/bin/zsh");
}

#[test]
fn launcher_is_needed_for_integration_or_a_start_dir_only() {
    assert!(needs_launcher(true, None));
    assert!(needs_launcher(false, Some(Path::new("/x"))));
    assert!(!needs_launcher(false, None));
}

/// Starts the fake agents in an interactive shell from the launcher and
/// returns the pty output. `claude` and `cursor-agent` are executables in
/// `$HOME/bin`.
fn run_fake_agents(shell: &str, input: &str) -> String {
    run_fake_agents_with_rc(shell, "", input)
}

fn run_fake_agents_with_rc(shell: &str, rc: &str, input: &str) -> String {
    run_fake_agents_with(shell, rc, "echo \"ran-$0 $*\"\n", input)
}

/// `fake_body` is the shell script behind the fake `claude` and
/// `cursor-agent`.
fn run_fake_agents_with(shell: &str, rc: &str, fake_body: &str, input: &str) -> String {
    run_fake_agents_in(shell, rc, "", fake_body, input)
}

/// The bash under test; tests only, so CI can aim the bash tests at bash 3.2.
fn bash_program() -> String {
    std::env::var("HERDR_TEST_BASH").unwrap_or_else(|_| "bash".to_owned())
}

/// `rc` is the rc of bash, zsh and dash; `fish_config` is config.fish.
fn run_fake_agents_in(
    shell: &str,
    rc: &str,
    fish_config: &str,
    fake_body: &str,
    input: &str,
) -> String {
    let root = scratch(&format!("agents-{shell}"));
    let home = root.join("home");
    let tmp = root.join("tmp");
    let bin = home.join("bin");
    let fish_dir = home.join(".config/fish");
    for dir in [&tmp, &bin, &fish_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for name in ["claude", "cursor-agent"] {
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{fake_body}")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
    for name in [".bashrc", ".zshrc", ".shrc"] {
        std::fs::write(home.join(name), rc).unwrap();
    }
    std::fs::write(fish_dir.join("config.fish"), fish_config).unwrap();
    let program = if shell == "bash" {
        bash_program()
    } else {
        shell.to_owned()
    };
    let set_path = if shell == "fish" {
        "set -x PATH $HOME/bin $PATH"
    } else {
        "PATH=$HOME/bin:$PATH"
    };
    run_in_pty(
        &[
            root.to_str().unwrap(),
            &program,
            "0",
            &injected_integration_posix(),
            &injected_integration_fish(),
        ],
        &home,
        &tmp,
        &format!("{set_path}\n{input}\nexit"),
    )
}

/// An rc prefix that makes a runaway wrapper recursion fail to fork instead
/// of exhausting the machine.
/// Why threads on Linux and processes elsewhere: Linux counts threads against
/// `ulimit -u`, macOS counts processes. Why `/proc` and not whether `ps -L`
/// works: macOS `ps -L` succeeds too, printing its keyword list.
const FORK_GUARD_RC: &str = "if [ -d /proc/self/task ]; then\n\
  __herdr_n=$(ps -u $(id -u) -L -o lwp= | wc -l)\n\
else\n\
  __herdr_n=$(ps -u $(id -u) -o pid= | wc -l)\n\
fi\n\
ulimit -u $(( __herdr_n + 80 )) 2>/dev/null || :\n";

/// `(verb, token, label)` of each agent claim in order; exit has no label.
fn agent_claims(output: &str) -> Vec<(String, String, String)> {
    output
        .split("\x1b]43737;herdr-agent;v=1;")
        .skip(1)
        .filter_map(|rest| rest.split('\x07').next())
        .map(|claim| {
            let mut fields = claim.split(';');
            (
                fields.next().unwrap_or_default().to_owned(),
                fields.next().unwrap_or_default().to_owned(),
                fields.next().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn assert_start_then_exit(output: &str, label: &str) {
    let claims = agent_claims(output);
    assert_eq!(claims.len(), 2, "{output:?}");
    assert_eq!(claims[0].0, "start");
    assert_eq!(claims[0].2, label);
    assert_eq!(claims[1].0, "exit");
    assert_eq!(claims[0].1, claims[1].1, "exit carries the start token");
    assert!(!claims[0].1.is_empty());
}

#[test]
fn bash_announces_a_wrapped_agent_with_its_label_and_still_reports_the_directory() {
    if !installed("bash") {
        return;
    }
    let out = run_fake_agents("bash", "claude");
    assert_start_then_exit(&out, "claude");
    assert!(out.contains("ran-"), "{out:?}");
    assert!(!osc7_paths(&out).is_empty(), "{out:?}");
}

#[test]
fn bash_maps_a_command_that_differs_from_its_label() {
    if !installed("bash") {
        return;
    }
    let out = run_fake_agents("bash", "cursor-agent");
    assert_start_then_exit(&out, "cursor");
}

#[test]
fn dash_announces_a_wrapped_agent_with_its_label_and_still_reports_the_directory() {
    if !installed("dash") {
        return;
    }
    let out = run_fake_agents("dash", "claude");
    assert_start_then_exit(&out, "claude");
    assert!(out.contains("ran-"), "{out:?}");
    assert!(!osc7_paths(&out).is_empty(), "{out:?}");
}

#[test]
fn dash_runs_a_dashed_command_without_announcing_it() {
    if !installed("dash") {
        return;
    }
    let out = run_fake_agents("dash", "cursor-agent");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
    assert!(out.contains("ran-"), "{out:?}");
}

#[test]
fn bash_keeps_the_users_alias_for_a_wrapped_command() {
    if !installed("bash") {
        return;
    }
    let out = run_fake_agents_with_rc(
        "bash",
        "alias claude='$HOME/bin/claude --flag'\n",
        "claude hi",
    );
    assert_start_then_exit(&out, "claude");
    assert!(out.contains("--flag hi"), "{out:?}");
}

fn assert_alias_for_the_wrapped_command_runs_the_real_one(shell: &str, command: &str, label: &str) {
    let rc = format!("{FORK_GUARD_RC}alias {command}='{command} --from-alias'\n");
    let out = run_fake_agents_with(
        shell,
        &rc,
        "echo \"fake $*\"\n",
        &format!("{command} x\necho back-at-prompt-$((1+1))"),
    );
    assert_start_then_exit(&out, label);
    assert!(out.contains("fake --from-alias x"), "{out:?}");
    assert!(out.contains("back-at-prompt-2"), "{out:?}");
}

#[test]
fn bash_runs_the_real_command_when_the_alias_wraps_the_same_name() {
    if !installed("bash") {
        return;
    }
    assert_alias_for_the_wrapped_command_runs_the_real_one("bash", "claude", "claude");
}

#[test]
fn bash_runs_the_real_dashed_command_when_the_alias_wraps_the_same_name() {
    if !installed("bash") {
        return;
    }
    assert_alias_for_the_wrapped_command_runs_the_real_one("bash", "cursor-agent", "cursor");
}

#[test]
fn zsh_runs_the_real_command_when_the_alias_wraps_the_same_name() {
    if !installed("zsh") {
        return;
    }
    assert_alias_for_the_wrapped_command_runs_the_real_one("zsh", "claude", "claude");
}

#[test]
fn zsh_runs_the_real_dashed_command_when_the_alias_wraps_the_same_name() {
    if !installed("zsh") {
        return;
    }
    assert_alias_for_the_wrapped_command_runs_the_real_one("zsh", "cursor-agent", "cursor");
}

#[test]
fn dash_runs_the_real_command_when_the_alias_wraps_the_same_name() {
    if !installed("dash") {
        return;
    }
    assert_alias_for_the_wrapped_command_runs_the_real_one("dash", "claude", "claude");
}

fn assert_a_user_function_for_the_wrapped_command_is_left_alone(shell: &str, command: &str) {
    let rc = format!("{command}() {{ echo user-fn \"$@\"; }}\n");
    let out = run_fake_agents_with(shell, &rc, "echo \"fake $*\"\n", &format!("{command} x"));
    assert!(out.contains("user-fn x"), "{out:?}");
    assert!(!out.contains("fake"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

#[test]
fn bash_leaves_a_function_the_user_defined_for_a_wrapped_command_alone() {
    if !installed("bash") {
        return;
    }
    assert_a_user_function_for_the_wrapped_command_is_left_alone("bash", "claude");
}

#[test]
fn bash_leaves_a_function_the_user_defined_for_a_wrapped_dashed_command_alone() {
    if !installed("bash") {
        return;
    }
    let out = run_fake_agents_with(
        "bash",
        "cursor-agent() { echo user-fn \"$@\"; }\n",
        "echo \"fake $*\"\n",
        "cursor-agent x",
    );
    assert!(out.contains("user-fn x"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

/// No translated locale is installed on the CI images, so a `type` function
/// stands in for bash printing its message in another language.
const TRANSLATED_TYPE_RC: &str =
    "type() { case $1 in -t) builtin type \"$@\" ;; *) echo \"$1 は関数です\" ;; esac; }\n";

#[test]
fn bash_leaves_a_user_function_alone_when_type_prints_a_translated_message() {
    if !installed("bash") {
        return;
    }
    let rc = format!("{TRANSLATED_TYPE_RC}claude() {{ echo user-fn \"$@\"; }}\n");
    let out = run_fake_agents_with("bash", &rc, "echo \"fake $*\"\n", "claude x");
    assert!(out.contains("user-fn x"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

#[test]
fn zsh_leaves_a_user_function_alone_when_type_prints_a_translated_message() {
    if !installed("zsh") {
        return;
    }
    let rc = format!("{TRANSLATED_TYPE_RC}claude() {{ echo user-fn \"$@\"; }}\n");
    let out = run_fake_agents_with("zsh", &rc, "echo \"fake $*\"\n", "claude x");
    assert!(out.contains("user-fn x"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

#[test]
fn zsh_leaves_a_function_the_user_defined_for_a_wrapped_command_alone() {
    if !installed("zsh") {
        return;
    }
    assert_a_user_function_for_the_wrapped_command_is_left_alone("zsh", "claude");
}

#[test]
fn dash_leaves_a_function_the_user_defined_for_a_wrapped_command_alone() {
    if !installed("dash") {
        return;
    }
    assert_a_user_function_for_the_wrapped_command_is_left_alone("dash", "claude");
}

/// The user's rc holds the alias and then the manual integration, so the
/// injected copy that follows finds the alias already removed.
fn assert_the_alias_target_survives_a_second_installation(
    shell: &str,
    flavor: RemoteShell,
    label: &str,
) {
    let rc = format!(
        "{FORK_GUARD_RC}alias claude='claude --from-alias'\n{}",
        remote_shell_manual_install(flavor)
    );
    let out = run_fake_agents_with(shell, &rc, "echo \"fake $*\"\n", "claude x");
    assert_start_then_exit(&out, label);
    assert!(out.contains("fake --from-alias x"), "{out:?}");
}

#[test]
fn bash_keeps_the_alias_target_when_the_integration_is_installed_twice() {
    if !installed("bash") {
        return;
    }
    assert_the_alias_target_survives_a_second_installation("bash", RemoteShell::Bash, "claude");
}

#[test]
fn zsh_keeps_the_alias_target_when_the_integration_is_installed_twice() {
    if !installed("zsh") {
        return;
    }
    assert_the_alias_target_survives_a_second_installation("zsh", RemoteShell::Zsh, "claude");
}

#[test]
fn dash_keeps_the_alias_target_when_the_integration_is_installed_twice() {
    if !installed("dash") {
        return;
    }
    assert_the_alias_target_survives_a_second_installation("dash", RemoteShell::Sh, "claude");
}

#[test]
fn fish_leaves_a_function_the_user_defined_for_a_wrapped_command_alone() {
    if !installed("fish") {
        return;
    }
    let out = run_fake_agents_in(
        "fish",
        "",
        "function claude\n    echo user-fn $argv\nend\n",
        "echo \"fake $*\"\n",
        "claude x",
    );
    assert!(out.contains("user-fn x"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

#[test]
fn fish_leaves_an_alias_the_user_defined_for_a_wrapped_command_alone() {
    if !installed("fish") {
        return;
    }
    let out = run_fake_agents_in(
        "fish",
        "",
        "alias claude='echo alias-ran'\n",
        "echo \"fake $*\"\n",
        "claude x",
    );
    assert!(out.contains("alias-ran x"), "{out:?}");
    assert!(agent_claims(&out).is_empty(), "{out:?}");
}

#[test]
fn fish_announces_a_wrapped_agent_without_a_user_definition() {
    if !installed("fish") {
        return;
    }
    let out = run_fake_agents_in("fish", "", "", "echo \"fake $*\"\n", "claude x");
    assert_start_then_exit(&out, "claude");
    assert!(out.contains("fake x"), "{out:?}");
}

fn assert_ctrl_c_ends_the_claim_and_returns_to_the_prompt(shell: &str) {
    let out = run_fake_agents_with(
        shell,
        "",
        "echo fake-started\nsleep 5\n",
        "claude x\n\x03\necho back-at-prompt-$((1+1))",
    );
    assert_start_then_exit(&out, "claude");
    assert!(out.contains("back-at-prompt-2"), "{out:?}");
}

#[test]
fn bash_announces_exit_and_returns_to_the_prompt_after_ctrl_c() {
    if !installed("bash") {
        return;
    }
    assert_ctrl_c_ends_the_claim_and_returns_to_the_prompt("bash");
}

#[test]
fn zsh_announces_exit_and_returns_to_the_prompt_after_ctrl_c() {
    if !installed("zsh") {
        return;
    }
    assert_ctrl_c_ends_the_claim_and_returns_to_the_prompt("zsh");
}

/// The pty size of `run_in_pty`, so a terminal fed with its output lays the
/// rows out the way the shell saw them.
fn terminal_showing(output: &str) -> crate::ghostty::Terminal {
    let mut terminal = crate::ghostty::Terminal::new(200, 24, 1000).expect("terminal");
    terminal.write(output.as_bytes());
    terminal
}

fn row_texts(terminal: &crate::ghostty::Terminal) -> Vec<String> {
    let rows = terminal.total_rows().expect("rows") as u32;
    (0..rows)
        .map(|row| {
            terminal
                .read_text_screen((0, row), (199, row), false)
                .unwrap_or_default()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// Text of the command output a pane finds at the row that starts with
/// `line`, after showing `output`. Why not the whole row: zsh and fish append
/// their own sign to output that ends without a newline.
fn command_output_at(output: &str, line: &str) -> Option<String> {
    let terminal = terminal_showing(output);
    let row = row_texts(&terminal)
        .iter()
        .position(|text| text.starts_with(line))? as u32;
    // The pane runtime starts a background task, which needs a runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let (start, end) = runtime.block_on(async {
        crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
            200,
            24,
            1_000_000,
            output.as_bytes(),
        )
        .command_output_range(row)
        .ok()
    })?;
    terminal
        .read_text_screen((start.col, start.row), (end.col, end.row), false)
        .ok()
}

/// bash sends the marks from 4.4 on, the first version with `PS0`. macOS
/// ships 3.2 as `/bin/bash`.
fn bash_sends_marks() -> bool {
    Command::new("bash")
        .args([
            "-c",
            "case $BASH_VERSION in [123].*|4.[0123].*) exit 1 ;; esac",
        ])
        .status()
        .is_ok_and(|status| status.success())
}

fn prompt_row_count(terminal: &crate::ghostty::Terminal) -> usize {
    let rows = terminal.total_rows().expect("rows") as u32;
    (0..rows)
        .filter(|row| {
            terminal.screen_row_prompt(*row).ok() == Some(crate::ghostty::RowPrompt::Start)
        })
        .count()
}

fn run_marked_shell(shell: &str, rc_file: &str, rc_body: &str, input: &str) -> String {
    // Why a counter: `scratch` empties the directory it returns, and tests
    // that run as threads of one process would clear each other's files if
    // two of them asked for the same name.
    static INVOCATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let invocation = INVOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = scratch(&format!("pty-marks-{shell}-{invocation}"));
    let home = root.join("home");
    let tmp = root.join("tmp");
    for dir in [&home, &tmp] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(home.join(rc_file), rc_body).unwrap();
    run_in_pty(
        &[
            root.to_str().unwrap(),
            shell,
            "0",
            &injected_integration_posix(),
            &injected_integration_fish(),
        ],
        &home,
        &tmp,
        input,
    )
}

fn assert_each_command_output_is_bounded_by_its_prompts(shell: &str, rc_file: &str, rc_body: &str) {
    let out = run_marked_shell(
        shell,
        rc_file,
        rc_body,
        "printf 'one-a\\none-b\\n'\necho two\nexit",
    );
    let terminal = terminal_showing(&out);

    assert_eq!(
        command_output_at(&out, "one-b").as_deref(),
        Some("one-a\none-b"),
        "{out:?}"
    );
    assert_eq!(
        command_output_at(&out, "two").as_deref(),
        Some("two"),
        "{out:?}"
    );
    assert!(prompt_row_count(&terminal) >= 3, "{out:?}");
}

#[test]
fn bash_marks_bound_the_output_of_each_command() {
    if !bash_sends_marks() {
        return;
    }
    assert_each_command_output_is_bounded_by_its_prompts("bash", ".bashrc", "PS1='$ '\n");
}

#[test]
fn bash_marks_bound_the_output_when_the_user_sets_a_prompt_command_and_ps0() {
    if !bash_sends_marks() {
        return;
    }
    assert_each_command_output_is_bounded_by_its_prompts(
        "bash",
        ".bashrc",
        "PS1='$ '\nPROMPT_COMMAND='true;'\nPS0=''\n",
    );
}

#[test]
fn bash_marks_bound_the_output_when_the_prompt_command_is_an_array() {
    if !bash_sends_marks() {
        return;
    }
    assert_each_command_output_is_bounded_by_its_prompts(
        "bash",
        ".bashrc",
        "PS1='$ '\nPROMPT_COMMAND=(true)\n",
    );
}

#[test]
fn zsh_marks_bound_the_output_of_each_command() {
    if !installed("zsh") {
        return;
    }
    assert_each_command_output_is_bounded_by_its_prompts("zsh", ".zshrc", "PS1='$ '\n");
}

#[test]
fn bash_marks_an_empty_command_line_as_one_more_prompt() {
    if !bash_sends_marks() {
        return;
    }
    let out = run_marked_shell(
        "bash",
        ".bashrc",
        "PS1='$ '\n",
        "echo one\n\necho two\nexit",
    );

    assert_eq!(
        command_output_at(&out, "one").as_deref(),
        Some("one"),
        "{out:?}"
    );
    assert_eq!(
        command_output_at(&out, "two").as_deref(),
        Some("two"),
        "{out:?}"
    );
}

#[test]
fn dash_sends_no_prompt_marks() {
    if !installed("dash") {
        return;
    }
    let out = run_marked_shell("dash", ".shrc", "", "echo one\nexit");

    assert!(!out.contains("\x1b]133;"), "{out:?}");
    assert!(out.contains("one"), "{out:?}");
}

#[test]
fn bash_under_tmux_sends_no_prompt_marks() {
    if !installed("bash") {
        return;
    }
    let out = run_marked_shell(
        "bash",
        ".bashrc",
        "TMUX=/tmp/tmux-0/default,1,0\n",
        "echo one\nexit",
    );

    assert!(!out.contains("]133;"), "{out:?}");
}

#[test]
fn bash_marks_once_when_the_rc_file_already_holds_the_marks() {
    if !bash_sends_marks() {
        return;
    }
    let rc = format!(
        "PS1='$ '\n{}",
        crate::integration::prompt_marks_manual_install(RemoteShell::Bash)
    );
    let out = run_marked_shell("bash", ".bashrc", &rc, "echo one\nexit");

    // One prompt before `echo one`, one before `exit`.
    assert_eq!(out.matches("\x1b]133;A").count(), 2, "{out:?}");
    assert!(!out.contains("\x1b]133;B\x07\x1b]133;B"), "{out:?}");
    assert_eq!(out.matches("\x1b]133;C").count(), 2, "{out:?}");
}

fn assert_commands_typed_ahead_of_the_prompt_reach_the_work_log(
    shell: &str,
    rc_file: &str,
    rc_body: &str,
) {
    let out = run_marked_shell(shell, rc_file, rc_body, "echo one\necho two\nexit");

    let commands = crate::recording::commands_in_output(&out, 200);

    assert_eq!(commands[..2], ["echo one", "echo two"], "{out:?}");
}

#[test]
fn bash_commands_typed_ahead_of_the_prompt_reach_the_work_log() {
    if !bash_sends_marks() {
        return;
    }
    assert_commands_typed_ahead_of_the_prompt_reach_the_work_log("bash", ".bashrc", "PS1='$ '\n");
}

#[test]
fn bash_commands_reach_the_work_log_when_a_prompt_command_rewrites_the_prompt() {
    if !bash_sends_marks() {
        return;
    }
    assert_commands_typed_ahead_of_the_prompt_reach_the_work_log(
        "bash",
        ".bashrc",
        "PROMPT_COMMAND='PS1=\"$ \"'\n",
    );
}

#[test]
fn bash_commands_reach_the_work_log_when_the_prompt_fills_the_row() {
    if !bash_sends_marks() {
        return;
    }
    let prompt = "x".repeat(200);
    assert_commands_typed_ahead_of_the_prompt_reach_the_work_log(
        "bash",
        ".bashrc",
        &format!("TERM=xterm-256color\nPS1='{prompt}'\n"),
    );
}

#[test]
fn zsh_commands_typed_ahead_of_the_prompt_reach_the_work_log() {
    if !installed("zsh") {
        return;
    }
    assert_commands_typed_ahead_of_the_prompt_reach_the_work_log("zsh", ".zshrc", "PS1='$ '\n");
}

#[test]
fn bash_with_nounset_and_no_prompt_shows_no_error() {
    if !bash_sends_marks() {
        return;
    }
    let out = run_marked_shell("bash", ".bashrc", "set -u\nunset PS1\n", "echo one\nexit");

    assert!(!out.contains("unbound variable"), "{out:?}");
}

#[test]
fn bash_with_a_readonly_prompt_and_errexit_still_runs_commands() {
    if !bash_sends_marks() {
        return;
    }
    let out = run_marked_shell(
        "bash",
        ".bashrc",
        "set -e\nreadonly PS1='$ '\n",
        "echo one\nexit",
    );

    assert!(!out.contains("readonly variable"), "{out:?}");
    assert_eq!(
        command_output_at(&out, "one").as_deref(),
        Some("one"),
        "{out:?}"
    );
}

#[test]
fn zsh_with_a_readonly_prompt_shows_no_error() {
    if !installed("zsh") {
        return;
    }
    let out = run_marked_shell("zsh", ".zshrc", "readonly PS1='$ '\n", "echo one\nexit");

    assert!(!out.contains("read-only variable"), "{out:?}");
    assert_eq!(
        command_output_at(&out, "one").as_deref(),
        Some("one"),
        "{out:?}"
    );
}

#[test]
fn bash_shows_a_prompt_that_ends_in_a_backslash_unchanged() {
    if !bash_sends_marks() {
        return;
    }
    let out = run_marked_shell("bash", ".bashrc", "PS1='path\\'\n", "echo one\nexit");

    assert!(out.contains("path\\\x1b]133;B"), "{out:?}");
}

#[test]
fn zsh_shows_a_prompt_that_ends_in_a_percent_sign_unchanged() {
    if !installed("zsh") {
        return;
    }
    let out = run_marked_shell("zsh", ".zshrc", "PS1='100%'\n", "echo one\nexit");

    assert!(out.contains("100%\x1b]133;B"), "{out:?}");
}

#[test]
fn zsh_without_prompt_percent_shows_no_mark_delimiters() {
    if !installed("zsh") {
        return;
    }
    let out = run_marked_shell(
        "zsh",
        ".zshrc",
        "PS1='$ '\nunsetopt PROMPT_PERCENT\n",
        "echo one\nexit",
    );

    assert!(!out.contains("%{"), "{out:?}");
}

fn assert_output_without_a_final_newline_stays_with_its_command(shell: &str, rc_file: &str) {
    let out = run_marked_shell(
        shell,
        rc_file,
        "PS1='$ '\n",
        "echo first\nprintf 'tail-a\\ntail-b'\necho last\nexit",
    );

    let unterminated = command_output_at(&out, "tail-b").unwrap_or_default();
    let lines: Vec<&str> = unterminated.lines().collect();
    assert_eq!(lines.len(), 2, "{out:?}");
    assert_eq!(lines[0], "tail-a", "{out:?}");
    assert!(lines[1].starts_with("tail-b"), "{out:?}");
    assert_eq!(
        command_output_at(&out, "first").as_deref(),
        Some("first"),
        "{out:?}"
    );
    assert_eq!(
        command_output_at(&out, "last").as_deref(),
        Some("last"),
        "{out:?}"
    );
}

#[test]
fn bash_output_without_a_final_newline_stays_with_its_command() {
    if !bash_sends_marks() {
        return;
    }
    assert_output_without_a_final_newline_stays_with_its_command("bash", ".bashrc");
}

#[test]
fn zsh_output_without_a_final_newline_stays_with_its_command() {
    if !installed("zsh") {
        return;
    }
    assert_output_without_a_final_newline_stays_with_its_command("zsh", ".zshrc");
}

#[test]
fn zsh_marks_its_first_prompt() {
    if !installed("zsh") {
        return;
    }
    let out = run_marked_shell("zsh", ".zshrc", "PS1='$ '\n", "echo one\nexit");

    // The first prompt, where `echo one` is typed, bounds its output from above.
    assert_eq!(out.matches("\x1b]133;A").count(), 2, "{out:?}");
    assert_eq!(
        command_output_at(&out, "one").as_deref(),
        Some("one"),
        "{out:?}"
    );
}

#[test]
fn fish_marks_bound_the_output_of_each_command() {
    if !installed("fish") {
        return;
    }
    let out = run_marked_shell("fish", ".profile", "", "echo one\necho two\nexit");

    assert_eq!(
        command_output_at(&out, "one").as_deref(),
        Some("one"),
        "{out:?}"
    );
    assert_eq!(
        command_output_at(&out, "two").as_deref(),
        Some("two"),
        "{out:?}"
    );
}

#[test]
fn bash_before_4_4_sends_no_prompt_marks_and_still_reports_its_directory() {
    if !installed("bash") || bash_sends_marks() {
        return;
    }
    let out = run_marked_shell("bash", ".bashrc", "PS1='$ '\n", "echo one\nexit");

    assert!(!out.contains("\x1b]133;"), "{out:?}");
    assert!(!osc7_paths(&out).is_empty(), "{out:?}");
}

/// Values carried by `herdr-git` branch reports, in order.
fn branch_reports(output: &str) -> Vec<String> {
    output
        .split("\x1b]43737;herdr-git;v=1;")
        .skip(1)
        .filter_map(|rest| rest.split('\x07').next())
        .map(str::to_owned)
        .collect()
}

/// A repo with a nested directory, a linked worktree whose `.git` file
/// points to its git dir by a relative path, a detached checkout, and a
/// directory outside any repo.
struct BranchFixture {
    root: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
}

impl BranchFixture {
    fn new(name: &str) -> Self {
        let root = scratch(name);
        let home = root.join("home");
        let tmp = root.join("tmp");
        for dir in [
            &home,
            &tmp,
            &root.join("repo/.git"),
            &root.join("repo/sub dir"),
            &root.join("repo/.git/worktrees/wt"),
            &root.join("wt"),
            &root.join("detached/.git"),
            &root.join("plain"),
            &root.join("repo/.git/objects"),
            &root.join("repo/.git/refs/heads"),
            &root.join("hostile/.git"),
            &root.join("reftable/.git"),
            &root.join("outer/.git"),
            &root.join("bare.git/objects"),
            &root.join("bare.git/refs"),
            &root.join("repo/nested.git/objects"),
            &root.join("repo/nested.git/refs"),
            &root.join("upper.git/objects"),
            &root.join("upper.git/refs"),
            &root.join("repo/lookalike.git/objects"),
            &root.join("repo/lookalike.git/refs"),
            &root.join("fifo-gitdir"),
            &root.join("fifo"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(root.join("repo/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            root.join("repo/.git/worktrees/wt/HEAD"),
            "ref: refs/heads/feature/wt",
        )
        .unwrap();
        std::fs::write(root.join("wt/.git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
        std::fs::write(
            root.join("detached/.git/HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        // A HEAD no git would write, carrying a terminal title sequence.
        std::fs::write(
            root.join("hostile/.git/HEAD"),
            "ref: refs/heads/x\x1b]0;pwned\x07y\n",
        )
        .unwrap();
        // What a reftable repo keeps on disk for older readers.
        std::fs::write(
            root.join("reftable/.git/HEAD"),
            "ref: refs/heads/.invalid\n",
        )
        .unwrap();
        std::fs::write(root.join("outer/.git/HEAD"), "ref: refs/heads/outer\n").unwrap();
        // Bare repos: one on its own, one inside the `repo` checkout.
        for (dir, branch) in [
            ("bare.git", "bare-branch"),
            ("repo/nested.git", "nested-bare"),
        ] {
            std::fs::write(
                root.join(dir).join("HEAD"),
                format!("ref: refs/heads/{branch}\n"),
            )
            .unwrap();
            std::fs::write(
                root.join(dir).join("config"),
                "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
            )
            .unwrap();
        }
        // A `.git` file pointing at a git dir whose HEAD is a FIFO: reading it
        // would wait for a writer forever.
        std::fs::write(root.join("fifo/.git"), "gitdir: ../fifo-gitdir\n").unwrap();
        let status = Command::new("mkfifo")
            .arg(root.join("fifo-gitdir/HEAD"))
            .status()
            .expect("mkfifo runs");
        assert!(status.success());
        // Git reads section and key names without case, so this is bare.
        std::fs::write(root.join("upper.git/HEAD"), "ref: refs/heads/upper-bare\n").unwrap();
        std::fs::write(root.join("upper.git/config"), "[Core]\n\tBare = TRUE\n").unwrap();
        // Not bare: `true` only in a comment and in another section.
        std::fs::write(
            root.join("repo/lookalike.git/HEAD"),
            "ref: refs/heads/lookalike\n",
        )
        .unwrap();
        std::fs::write(
            root.join("repo/lookalike.git/config"),
            "[core]\n\tbare = false # true for bare repositories\n[other]\n\tbare = true\n",
        )
        .unwrap();
        // `outer/plain` leads out of the outer checkout, `link` into the repo.
        std::os::unix::fs::symlink(root.join("plain"), root.join("outer/plain")).unwrap();
        std::os::unix::fs::symlink(root.join("repo/sub dir"), root.join("link")).unwrap();
        Self { root, home, tmp }
    }

    fn run(&self, shell: &str, input: &str) -> String {
        let posix = injected_integration_posix();
        let fish = injected_integration_fish();
        let (posix, fish) = if shell == "fish" {
            ("", fish.as_str())
        } else {
            (posix.as_str(), "")
        };
        run_in_pty(
            &[self.root.to_str().unwrap(), shell, "0", posix, fish],
            &self.home,
            &self.tmp,
            input,
        )
    }
}

fn branch_report_test(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("branch-{shell}"));
    let out = fixture.run(
        shell,
        "cd 'repo/sub dir'\ncd ../../wt\ncd ../detached\ncd ../plain\nexit",
    );
    let reports = branch_reports(&out);
    let order: Vec<&str> =
        reports
            .iter()
            .map(String::as_str)
            .fold(Vec::new(), |mut seen, report| {
                if seen.last() != Some(&report) {
                    seen.push(report);
                }
                seen
            });
    // The start directory is outside every repo, so the first report is empty.
    assert_eq!(order, ["", "main", "feature/wt", ""], "{out:?}");
    assert!(
        reports.iter().filter(|report| report.is_empty()).count() >= 2,
        "detached and plain both report no branch: {out:?}"
    );
}

#[test]
fn bash_reports_the_branch_of_its_directory() {
    branch_report_test("bash");
}

#[test]
fn dash_reports_the_branch_of_its_directory() {
    branch_report_test("dash");
}

#[test]
fn zsh_reports_the_branch_of_its_directory() {
    branch_report_test("zsh");
}

#[test]
fn fish_reports_the_branch_of_its_directory() {
    branch_report_test("fish");
}

/// A checkout made from the prompt changes `HEAD` without a `cd`.
fn branch_follows_a_checkout_at_the_next_prompt(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("checkout-{shell}"));
    let out = fixture.run(
        shell,
        "cd repo\nprintf 'ref: refs/heads/next\\n' > .git/HEAD\ntrue\nexit",
    );
    let reports = branch_reports(&out);
    assert_eq!(reports.last().map(String::as_str), Some("next"), "{out:?}");
    assert!(reports.iter().any(|report| report == "main"), "{out:?}");
}

#[test]
fn bash_branch_follows_a_checkout_at_the_next_prompt() {
    branch_follows_a_checkout_at_the_next_prompt("bash");
}

#[test]
fn zsh_branch_follows_a_checkout_at_the_next_prompt() {
    branch_follows_a_checkout_at_the_next_prompt("zsh");
}

#[test]
fn fish_branch_follows_a_checkout_at_the_next_prompt() {
    branch_follows_a_checkout_at_the_next_prompt("fish");
}

fn untrusted_head_test(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("untrusted-{shell}"));
    let out = fixture.run(shell, "cd hostile\ncd ../reftable\nexit");

    assert!(!out.contains("pwned"), "{out:?}");
    assert!(
        !branch_reports(&out)
            .iter()
            .any(|report| report.contains(".invalid")),
        "{out:?}"
    );
}

#[test]
fn bash_reports_no_branch_for_an_untrusted_or_reftable_head() {
    untrusted_head_test("bash");
}

#[test]
fn dash_reports_no_branch_for_an_untrusted_or_reftable_head() {
    untrusted_head_test("dash");
}

#[test]
fn fish_reports_no_branch_for_an_untrusted_or_reftable_head() {
    untrusted_head_test("fish");
}

/// `link` points into the repo from outside it; `outer/plain` points out of
/// a checkout. The branch follows where the directory really is.
fn symlinked_directory_test(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("symlink-{shell}"));
    let out = fixture.run(shell, "cd link\nexit");
    assert_eq!(
        osc7_paths(&out).last().map(String::as_str),
        Some(format!("{}/link", fixture.root.display()).as_str()),
        "resolving the symlink must not report the physical path: {out:?}"
    );
    let out = fixture.run(shell, "cd link\ncd ../outer/plain\nexit");
    let reports = branch_reports(&out);

    assert!(reports.iter().any(|report| report == "main"), "{out:?}");
    assert_eq!(reports.last().map(String::as_str), Some(""), "{out:?}");
    assert!(!reports.iter().any(|report| report == "outer"), "{out:?}");
}

#[test]
fn bash_reports_the_branch_where_a_symlinked_directory_really_is() {
    symlinked_directory_test("bash");
}

#[test]
fn dash_reports_the_branch_where_a_symlinked_directory_really_is() {
    symlinked_directory_test("dash");
}

#[test]
fn fish_reports_the_branch_where_a_symlinked_directory_really_is() {
    symlinked_directory_test("fish");
}

/// dash has no prompt hook, so the report rides on `git` itself.
#[test]
fn dash_branch_follows_a_checkout_made_with_git() {
    if !installed("dash") || !installed("git") {
        eprintln!("skipping: dash or git is not installed");
        return;
    }
    let fixture = BranchFixture::new("checkout-dash");
    let out = fixture.run(
        "dash",
        "cd repo\ngit symbolic-ref HEAD refs/heads/next\nexit",
    );

    assert_eq!(
        branch_reports(&out).last().map(String::as_str),
        Some("next"),
        "{out:?}"
    );
}

/// An alias named like the `git` wrapper must not break the integration,
/// which would lose the cwd report and every hook after it.
fn git_alias_test(shell: &str, rc_file: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("alias-{shell}"));
    std::fs::write(fixture.home.join(rc_file), "alias git='git --no-pager'\n").unwrap();
    let out = fixture.run(shell, "cd repo\nexit");

    assert!(!osc7_paths(&out).is_empty(), "{out:?}");
    assert!(
        branch_reports(&out).iter().any(|report| report == "main"),
        "{out:?}"
    );
}

#[test]
fn bash_integration_survives_a_git_alias() {
    git_alias_test("bash", ".bashrc");
}

#[test]
fn dash_integration_survives_a_git_alias() {
    git_alias_test("dash", ".shrc");
}

#[test]
fn zsh_integration_survives_a_git_alias() {
    git_alias_test("zsh", ".zshrc");
}

/// A bare repo has no `.git`; its own `HEAD` names the branch, even when the
/// bare repo sits inside another checkout.
fn bare_repo_test(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("bare-{shell}"));
    let out = fixture.run(shell, "cd bare.git\ncd ../repo/nested.git\nexit");
    let reports = branch_reports(&out);

    assert!(
        reports.iter().any(|report| report == "bare-branch"),
        "{out:?}"
    );
    assert_eq!(
        reports.last().map(String::as_str),
        Some("nested-bare"),
        "{out:?}"
    );

    let out = fixture.run(shell, "cd upper.git\ncd ../repo/lookalike.git\nexit");
    let reports = branch_reports(&out);

    assert!(
        reports.iter().any(|report| report == "upper-bare"),
        "{out:?}"
    );
    assert_eq!(
        reports.last().map(String::as_str),
        Some("main"),
        "a lookalike is part of the checkout around it: {out:?}"
    );
}

#[test]
fn bash_reports_the_branch_of_a_bare_repo() {
    bare_repo_test("bash");
}

#[test]
fn dash_reports_the_branch_of_a_bare_repo() {
    bare_repo_test("dash");
}

#[test]
fn fish_reports_the_branch_of_a_bare_repo() {
    bare_repo_test("fish");
}

fn fifo_head_test(shell: &str) {
    if !installed(shell) {
        eprintln!("skipping: {shell} is not installed");
        return;
    }
    let fixture = BranchFixture::new(&format!("fifo-{shell}"));
    // Why a plain fish prompt: fish's default prompt runs `git`, which reads
    // the FIFO itself and would hang the prompt for a reason outside herdr.
    let fish_config = fixture.home.join(".config/fish");
    std::fs::create_dir_all(&fish_config).unwrap();
    std::fs::write(
        fish_config.join("config.fish"),
        "function fish_prompt; printf '$ '; end\n",
    )
    .unwrap();
    let out = fixture.run(shell, "cd fifo\nprintf 'prompt=%s\\n' back\nexit");

    assert!(out.contains("prompt=back"), "the prompt came back: {out:?}");
    assert_eq!(
        branch_reports(&out).last().map(String::as_str),
        Some(""),
        "{out:?}"
    );
}

#[test]
fn bash_prompt_survives_a_fifo_head() {
    fifo_head_test("bash");
}

#[test]
fn dash_prompt_survives_a_fifo_head() {
    fifo_head_test("dash");
}

#[test]
fn fish_prompt_survives_a_fifo_head() {
    fifo_head_test("fish");
}

/// A symlink right under `/` (macOS `/var` and `/tmp`, merged-usr `/bin`)
/// is not resolved: above it is only the root, and the subshell would run at
/// every prompt below it. A `pwd` function records each resolution.
fn top_level_symlink_test(shell: &str) {
    if !installed(shell) || !Path::new("/bin").is_symlink() {
        eprintln!("skipping: {shell} is not installed or /bin is not a symlink");
        return;
    }
    let fixture = BranchFixture::new(&format!("top-symlink-{shell}"));
    let probe = r#"pwd() { printf 'resolved-%s\n' here >/dev/tty; command pwd "$@"; }"#;
    let out = fixture.run(shell, &format!("{probe}\ncd /bin\ntrue\nexit"));
    assert!(!out.contains("resolved-here"), "{out:?}");

    let out = fixture.run(shell, &format!("{probe}\ncd link\nexit"));
    assert!(
        out.contains("resolved-here"),
        "the probe sees a deeper symlink: {out:?}"
    );
}

#[test]
fn bash_leaves_a_top_level_symlink_unresolved() {
    top_level_symlink_test("bash");
}

#[test]
fn dash_leaves_a_top_level_symlink_unresolved() {
    top_level_symlink_test("dash");
}

/// A config or HEAD this user may not read must not print an error at every
/// prompt. Why not as root: root reads files whatever their mode.
fn unreadable_metadata_test(shell: &str) {
    if !installed(shell)
        || Command::new("id")
            .arg("-u")
            .output()
            .is_ok_and(|out| out.stdout == b"0\n")
    {
        eprintln!("skipping: {shell} is not installed or the test runs as root");
        return;
    }
    let fixture = BranchFixture::new(&format!("unreadable-{shell}"));
    let locked = fixture.root.join("locked.git");
    for dir in ["objects", "refs"] {
        std::fs::create_dir_all(locked.join(dir)).unwrap();
    }
    std::fs::write(locked.join("HEAD"), "ref: refs/heads/locked\n").unwrap();
    std::fs::write(locked.join("config"), "[core]\n\tbare = true\n").unwrap();
    let unreadable = std::os::unix::fs::PermissionsExt::from_mode(0o000);
    std::fs::set_permissions(locked.join("config"), unreadable).unwrap();
    std::fs::create_dir_all(fixture.root.join("locked-head/.git")).unwrap();
    let head = fixture.root.join("locked-head/.git/HEAD");
    std::fs::write(&head, "ref: refs/heads/hidden\n").unwrap();
    std::fs::set_permissions(&head, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();

    let out = fixture.run(shell, "cd locked.git\ntrue\ncd ../locked-head\ntrue\nexit");

    for word in [
        "Permission denied",
        "permission denied",
        "cannot open",
        "can't open",
    ] {
        assert!(!out.contains(word), "{word}: {out:?}");
    }
}

#[test]
fn bash_stays_quiet_on_unreadable_git_metadata() {
    unreadable_metadata_test("bash");
}

#[test]
fn dash_stays_quiet_on_unreadable_git_metadata() {
    unreadable_metadata_test("dash");
}

#[test]
fn fish_stays_quiet_on_unreadable_git_metadata() {
    unreadable_metadata_test("fish");
}
