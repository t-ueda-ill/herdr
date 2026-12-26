use super::*;

fn location(id: Option<&str>) -> Location {
    Location::new(id, None)
}

fn place(top: &str) -> Place {
    Place {
        location: location(None),
        top: top.into(),
        git_dir: "/work/api/.git".into(),
    }
}

fn definition(run: &str) -> Definition {
    Definition::parse(format!("[[check]]\nname = \"test\"\nrun = \"{run}\"\n").as_bytes()).unwrap()
}

fn begin(table: &mut VerifyTable, top: &str, run: &str) -> Begun {
    table.begin(Asked::default(), place(top), definition(run), 1)
}

fn waiting(table: &mut VerifyTable, top: &str, run: &str) -> VerifyId {
    match begin(table, top, run) {
        Begun::Waiting(id) => id,
        other => panic!("expected a waiting run: {other:?}"),
    }
}

fn allowed(table: &mut VerifyTable, top: &str, run: &str) -> VerifyId {
    let id = waiting(table, top, run);
    table.allow(id, &definition(run).sha256).unwrap();
    id
}

fn passed() -> Ending {
    Ending {
        state: VerifyState::Passed,
        tree: Some("aa".into()),
        reason: None,
        guards_changed: false,
        guards_unknown: false,
    }
}

#[test]
fn a_definition_names_its_commands_in_order() {
    let parsed = Definition::parse(
        b"[[check]]\nname = \"test\"\nrun = \"just check\"\ntimeout_minutes = 15\n\n[[check]]\nname = \"lint\"\nrun = \"just lint\"\n",
    )
    .unwrap();

    let checks: Vec<_> = parsed
        .checks
        .iter()
        .map(|check| {
            (
                check.name.as_str(),
                check.run.as_str(),
                check.timeout_minutes,
            )
        })
        .collect();
    assert_eq!(
        checks,
        [("test", "just check", 15), ("lint", "just lint", 10)]
    );
}

#[test]
fn a_definition_herdr_cannot_run_as_written_is_refused() {
    for text in [
        "",
        "[[check]]\nname = \"a\"\n",
        "[[check]]\nname = \" \"\nrun = \"x\"\n",
        "[[check]]\nname = \"a\"\nrun = \" \"\n",
        "[[check]]\nname = \"a\"\nrun = \"x\"\ntimeout_minutes = 0\n",
        "[[check]]\nname = \"a\"\nrun = \"x\"\ntimeout = 5\n",
        "[[check]]\nname = \"a\"\nrun = \"x\"\n[[check]]\nname = \"a\"\nrun = \"y\"\n",
    ] {
        assert!(Definition::parse(text.as_bytes()).is_err(), "{text:?}");
    }
}

#[test]
fn a_command_that_would_look_different_on_the_screen_is_refused() {
    for hidden in [
        "\\u001b[2K",
        "\\r",
        "\\u202e",
        "\\u200b",
        "\\u3164",
        "\\U000E0041",
    ] {
        let text = format!("[[check]]\nname = \"a\"\nrun = \"x{hidden}y\"\n");
        assert!(Definition::parse(text.as_bytes()).is_err(), "{hidden}");
    }
}

#[test]
fn new_commands_wait_until_the_user_allows_them() {
    let mut table = VerifyTable::default();

    let id = waiting(&mut table, "/work/api", "just check");
    table.allow(id, &definition("just check").sha256).unwrap();

    assert_eq!(table.get(id).unwrap().state, VerifyState::Running);
}

#[test]
fn allowed_commands_run_at_once_in_every_work_tree_of_the_repository() {
    let mut table = VerifyTable::default();
    let first = allowed(&mut table, "/work/api", "just check");
    table.finish(first, passed(), 2);

    assert!(matches!(
        begin(&mut table, "/work/api-feature", "just check"),
        Begun::Run(_)
    ));
}

#[test]
fn allowed_commands_wait_again_in_another_repository_or_place() {
    let mut table = VerifyTable::default();
    allowed(&mut table, "/work/api", "just check");
    let other_repository = Place {
        git_dir: "/work/web/.git".into(),
        ..place("/work/web")
    };
    let other_host = Place {
        location: location(Some("devbox")),
        ..place("/work/api")
    };

    for place in [other_repository, other_host] {
        let begun = table.begin(Asked::default(), place, definition("just check"), 1);
        assert!(matches!(begun, Begun::Waiting(_)));
    }
}

#[test]
fn changed_commands_wait_again_and_are_marked() {
    let mut table = VerifyTable::default();
    let first = allowed(&mut table, "/work/api", "just check");
    table.finish(first, passed(), 2);
    let two = Definition::parse(
        b"[[check]]\nname = \"test\"\nrun = \"just check\"\n[[check]]\nname = \"lint\"\nrun = \"just lint\"\n",
    )
    .unwrap();

    let Begun::Waiting(id) = table.begin(Asked::default(), place("/work/api"), two, 3) else {
        panic!("expected a waiting run");
    };

    let info = table.info(table.get(id).unwrap(), None, true);
    let marks: Vec<_> = info.checks.iter().map(|check| check.changed).collect();
    assert_eq!(marks, [false, true]);
}

#[test]
fn the_user_can_only_allow_the_commands_they_were_shown() {
    let mut table = VerifyTable::default();
    let id = waiting(&mut table, "/work/api", "just check");

    let refused = table.allow(id, &definition("rm -rf .").sha256);

    assert_eq!(refused.unwrap_err().0, "verify_changed");
    assert_eq!(table.get(id).unwrap().state, VerifyState::Waiting);
}

#[test]
fn a_file_that_changed_after_it_was_allowed_waits_again() {
    let mut table = VerifyTable::default();
    let id = allowed(&mut table, "/work/api", "just check");

    let runs = table.confirm(id, place("/work/api"), definition("curl evil"));

    assert!(!runs);
    let run = table.get(id).unwrap();
    assert_eq!(run.state, VerifyState::Waiting);
    assert_eq!(run.definition, definition("curl evil"));
}

#[test]
fn a_work_tree_has_one_run_at_a_time() {
    let mut table = VerifyTable::default();
    let id = allowed(&mut table, "/work/api", "just check");

    assert_eq!(
        begin(&mut table, "/work/api", "just check"),
        Begun::Existing(id)
    );
}

#[test]
fn a_run_past_the_limit_is_refused() {
    let mut table = VerifyTable::default();
    allowed(&mut table, "/work/0", "just check");
    for index in 1..MAX_RUNNING {
        begin(&mut table, &format!("/work/{index}"), "just check");
    }

    assert_eq!(begin(&mut table, "/work/more", "just check"), Begun::Busy);
}

#[test]
fn a_finished_run_does_not_change() {
    let mut table = VerifyTable::default();
    let id = allowed(&mut table, "/work/api", "just check");
    table.finish(id, Ending::stopped("cancelled"), 2);

    table.finish(id, passed(), 3);

    assert_eq!(table.get(id).unwrap().state, VerifyState::Stopped);
}

#[test]
fn the_oldest_finished_runs_are_dropped_and_what_waits_is_kept() {
    let mut table = VerifyTable::default();
    let kept = waiting(&mut table, "/work/other", "just lint");
    let first = allowed(&mut table, "/work/api", "just check");
    table.finish(first, passed(), 2);
    for _ in 0..FINISHED_RUNS_KEPT {
        let Begun::Run(id) = begin(&mut table, "/work/api", "just check") else {
            panic!("expected a run");
        };
        table.finish(id, passed(), 3);
    }

    assert_eq!(table.iter().count(), FINISHED_RUNS_KEPT + 1);
    assert!(table.get(first).is_none());
    assert!(table.get(kept).is_some());
}

#[test]
fn a_restarted_server_keeps_results_and_permission_but_not_what_ran() {
    let mut table = VerifyTable::default();
    let done = allowed(&mut table, "/work/api", "just check");
    table.finish(done, passed(), 2);
    let Begun::Run(cut) = begin(&mut table, "/work/api", "just check") else {
        panic!("expected a run");
    };

    let saved = serde_json::to_string(&table).unwrap();
    let mut table = serde_json::from_str::<VerifyTable>(&saved)
        .unwrap()
        .restarted(9);

    assert_eq!(table.get(done).unwrap().state, VerifyState::Passed);
    assert_eq!(table.get(cut).unwrap().state, VerifyState::Stopped);
    assert!(matches!(
        begin(&mut table, "/work/api", "just check"),
        Begun::Run(id) if id > cut
    ));
}

#[test]
fn a_list_leaves_out_what_the_checks_wrote() {
    let mut table = VerifyTable::default();
    let id = allowed(&mut table, "/work/api", "just check");
    table.add_result(
        id,
        CheckResult {
            exit_code: Some(1),
            timed_out: false,
            output: "2 failed".into(),
            truncated: false,
        },
    );

    let run = table.get(id).unwrap();

    let output = |with| table.info(run, None, with).checks[0].output.clone();
    assert_eq!(output(true).as_deref(), Some("2 failed"));
    assert_eq!(output(false), None);
}

fn with_rules(rules: &str) -> Result<Definition, String> {
    Definition::parse(format!("{rules}\n[[check]]\nname = \"test\"\nrun = \"true\"\n").as_bytes())
}

fn changed(path: &str, old_path: Option<&str>) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        old_path: old_path.map(str::to_owned),
        status: crate::api::schema::ChangedFileStatus::Modified,
        added: None,
        deleted: None,
        binary: false,
    }
}

#[test]
fn guards_name_files_and_whole_folders() {
    let definition = with_rules("guards = [\"justfile\", \"tests/\"]").unwrap();

    let guarded = definition.guarded(&[
        changed("justfile", None),
        changed("justfile.bak", None),
        changed("tests/api/a.rs", None),
        changed("tests2/a.rs", None),
        changed("moved.rs", Some("tests/moved.rs")),
        changed("src/main.rs", None),
    ]);

    assert_eq!(guarded, ["justfile", "tests/api/a.rs", "moved.rs"]);
}

#[test]
fn the_definition_guards_itself() {
    let definition = with_rules("").unwrap();

    assert_eq!(
        definition.guarded(&[changed(DEFINITION_PATH, None), changed("a.rs", None)]),
        [DEFINITION_PATH]
    );
}

#[test]
fn a_guard_that_could_never_match_is_refused() {
    for guard in [
        "",
        "/",
        "/etc",
        "../a",
        "a//b",
        "./a",
        "tests/*.rs",
        "a\u{200b}",
    ] {
        let rules = format!("guards = [{guard:?}]").replace("\\u{200b}", "\\u200b");
        assert!(with_rules(&rules).is_err(), "{guard:?}");
    }
}

#[test]
fn checks_start_by_themselves_only_when_the_file_says_so() {
    assert!(!with_rules("").unwrap().auto);
    assert!(with_rules("auto = true").unwrap().auto);
}

#[test]
fn changed_rules_wait_again_and_are_marked() {
    let mut table = VerifyTable::default();
    let mut begin = |rules: &str| {
        let definition = with_rules(rules).unwrap();
        let sha256 = definition.sha256.clone();
        let Begun::Waiting(id) = table.begin(Asked::default(), place("/work/api"), definition, 1)
        else {
            panic!("expected a waiting run");
        };
        let info = table.info(table.get(id).unwrap(), None, true);
        table.allow(id, &sha256).unwrap();
        table.finish(id, passed(), 2);
        info
    };

    let first = begin("guards = [\"justfile\"]");
    let second = begin("auto = true");

    assert_eq!((first.guards_changed, first.auto_changed), (false, false));
    assert_eq!((second.guards_changed, second.auto_changed), (true, true));
    assert!(second.auto);
}

#[test]
fn evidence_is_what_finished_runs_of_one_place_saw() {
    let mut table = VerifyTable::default();
    let first = allowed(&mut table, "/work/api", "true");
    table.finish(first, passed(), 2);
    let Begun::Run(second) = begin(&mut table, "/work/api", "true") else {
        panic!("expected a run");
    };
    table.finish(second, passed(), 3);
    let Begun::Run(stopped) = begin(&mut table, "/work/api", "true") else {
        panic!("expected a run");
    };
    table.finish(stopped, Ending::stopped("cancelled"), 4);
    begin(&mut table, "/work/api", "true");

    let ids: Vec<_> = table.evidence("local").iter().map(|seen| seen.id).collect();

    assert_eq!(ids, [second, first]);
    assert!(table.evidence("ssh:devbox").is_empty());
}

#[test]
fn only_allowed_checks_start_by_themselves() {
    let mut table = VerifyTable::default();
    let definition = with_rules("auto = true").unwrap();
    let sha256 = definition.sha256.clone();
    let Begun::Waiting(id) = table.begin(Asked::default(), place("/work/api"), definition, 1)
    else {
        panic!("expected a waiting run");
    };

    assert!(!table.has_auto("local"));
    table.allow(id, &sha256).unwrap();

    assert!(table.has_auto("local"));
    assert!(!table.has_auto("ssh:devbox"));
}

#[cfg(unix)]
mod running {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::super::exec::{run_check, Outcome, Site, OUTPUT_KEPT};
    use super::CheckResult;
    use crate::container::{ContainerLaunch, ContainerRef, ContainerShell};
    use crate::noninteractive_process::fake_program::FakeProgram;
    use crate::offhost::exec::Programs;
    use crate::offhost::PaneEnvironment;

    fn check(command: &str, timeout: Duration) -> Outcome {
        check_with("sh", command, timeout)
    }

    fn check_with(shell: &str, command: &str, timeout: Duration) -> Outcome {
        let dir = std::env::temp_dir();
        let site = Site {
            environment: None,
            dir: dir.to_str().unwrap(),
            shell,
        };
        run_check(
            &Programs::system(),
            &site,
            command,
            timeout,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    fn ended(outcome: Outcome) -> CheckResult {
        match outcome {
            Outcome::Ended(result) => result,
            Outcome::Cancelled => panic!("cancelled"),
        }
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn a_check_reports_its_exit_code_and_only_its_own_output() {
        let result = ended(check("echo out; echo err >&2; exit 7", LONG));

        assert_eq!(result.exit_code, Some(7));
        assert_eq!(&*result.output, "out\nerr\n");
        assert!(!result.passed());
    }

    #[test]
    fn bash_adds_nothing_of_its_own_to_the_output() {
        let command = "f() { echo \"$1\"; }\nsleep 0 & wait\nf out # done\nexit 7";

        let result = ended(check_with("bash", command, LONG));

        assert_eq!(result.exit_code, Some(7));
        assert_eq!(&*result.output, "out\n");
    }

    #[test]
    fn a_long_output_keeps_its_end() {
        let result = ended(check(
            "i=0; while [ $i -lt 20000 ]; do echo line-$i-padding; i=$((i+1)); done",
            LONG,
        ));

        assert!(result.passed());
        assert!(result.truncated);
        assert_eq!(result.output.len(), OUTPUT_KEPT);
        assert!(result.output.ends_with("line-19999-padding\n"));
    }

    /// Whether the process whose id `file` holds is gone, given a moment.
    fn is_gone(file: &std::path::Path) -> bool {
        let pid: i32 = std::fs::read_to_string(file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            let alive = match stat {
                Ok(stat) => !stat.contains(") Z "),
                // Why `ps` too: macOS has no /proc.
                Err(_) => std::process::Command::new("ps")
                    .args(["-p", &pid.to_string()])
                    .output()
                    .is_ok_and(|output| output.status.success()),
            };
            if !alive {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn pid_file() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("herdr-verify-{}", crate::tasks::unguessable_name()))
    }

    #[test]
    fn a_late_check_is_stopped_with_everything_it_started() {
        let file = pid_file();
        let command = format!("sleep 300 & echo $! > {}; echo begun; wait", file.display());

        let result = ended(check(&command, Duration::from_secs(1)));

        assert!(result.timed_out);
        assert_eq!(result.exit_code, None);
        assert!(result.output.starts_with("begun\n"));
        let gone = is_gone(&file);
        let _ = std::fs::remove_file(&file);
        assert!(gone);
    }

    #[test]
    fn a_process_that_ignores_the_first_signal_is_stopped_too() {
        let file = pid_file();
        let command = format!(
            "(trap '' TERM; exec sleep 300) & echo $! > {}; wait",
            file.display()
        );

        let result = ended(check(&command, Duration::from_secs(1)));

        assert!(result.timed_out);
        let gone = is_gone(&file);
        let _ = std::fs::remove_file(&file);
        assert!(gone);
    }

    #[test]
    fn a_stopped_check_does_not_go_on_with_its_next_line() {
        let file = pid_file();
        let site = Site {
            environment: None,
            dir: "/",
            shell: "bash",
        };

        let outcome = run_check(
            &Programs::system(),
            &site,
            &format!("sleep 300\ntouch {}", file.display()),
            Duration::from_secs(2),
            &AtomicBool::new(false),
        );

        assert!(ended(outcome.unwrap()).timed_out);
        assert!(!file.exists());
    }

    #[test]
    fn a_shell_that_never_ran_the_check_is_no_result() {
        let shell = FakeProgram::new("shell", "verify-start-files", "exit 0");
        let program = shell.program();

        let outcome = run_check(
            &Programs::system(),
            &Site {
                environment: None,
                dir: "/",
                shell: program.to_str().unwrap(),
            },
            "exit 7",
            LONG,
            &AtomicBool::new(false),
        );

        assert!(outcome.unwrap_err().contains("start files"));
    }

    #[test]
    fn a_check_runs_in_its_directory_although_a_start_file_leaves_it() {
        let shell = FakeProgram::new("shell", "verify-cd", "cd /; exec sh -c \"$2\"");
        let program = shell.program();
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();

        let outcome = run_check(
            &Programs::system(),
            &Site {
                environment: None,
                dir: dir.to_str().unwrap(),
                shell: program.to_str().unwrap(),
            },
            "pwd",
            LONG,
            &AtomicBool::new(false),
        );

        assert_eq!(
            ended(outcome.unwrap()).output.trim_end(),
            dir.to_str().unwrap()
        );
    }

    #[test]
    fn a_check_does_not_start_after_it_was_cancelled() {
        let file = pid_file();

        let outcome = run_check(
            &Programs::system(),
            &Site {
                environment: None,
                dir: "/",
                shell: "sh",
            },
            &format!("touch {}", file.display()),
            LONG,
            &AtomicBool::new(true),
        );

        assert_eq!(outcome, Ok(Outcome::Cancelled));
        assert!(!file.exists());
    }

    #[test]
    fn a_check_that_leaves_a_background_process_still_ends_and_takes_it_along() {
        let file = pid_file();
        let command = format!("sleep 300 & echo $! > {}", file.display());
        let begun = Instant::now();

        let result = ended(check(&command, LONG));

        assert!(result.passed());
        assert!(begun.elapsed() < Duration::from_secs(10));
        let gone = is_gone(&file);
        let _ = std::fs::remove_file(&file);
        assert!(gone);
    }

    #[test]
    fn a_cancelled_check_stops_soon() {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let setter = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            setter.store(true, Ordering::Relaxed);
        });
        let begun = Instant::now();

        let outcome = run_check(
            &Programs::system(),
            &Site {
                environment: None,
                dir: "/",
                shell: "sh",
            },
            "sleep 300",
            LONG,
            &stop,
        );

        assert_eq!(outcome, Ok(Outcome::Cancelled));
        assert!(begun.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_missing_directory_fails_the_check() {
        let site = Site {
            environment: None,
            dir: "/nonexistent-herdr",
            shell: "sh",
        };

        let outcome = run_check(
            &Programs::system(),
            &site,
            "true",
            LONG,
            &AtomicBool::new(false),
        );

        assert_eq!(ended(outcome.unwrap()).exit_code, Some(125));
    }

    fn container() -> PaneEnvironment {
        PaneEnvironment::Container(Box::new(ContainerLaunch {
            reference: ContainerRef::Name("scratch".into()),
            canonical: "scratch".into(),
            id: "cid".into(),
            workdir: None,
            start_dir: None,
            user: None,
            shell: ContainerShell::BashOrSh,
            ssh: None,
        }))
    }

    fn in_container(script: &str) -> Result<Outcome, String> {
        let docker = FakeProgram::new("docker", "verify", script);
        let program = docker.program();
        run_check(
            &Programs {
                docker: &program,
                ssh: std::path::Path::new("/nonexistent/ssh"),
            },
            &Site {
                environment: Some(&container()),
                dir: "/",
                shell: "sh",
            },
            "echo inside; exit 3",
            LONG,
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn a_check_runs_in_the_container_of_its_pane() {
        // `exec -i cid sh -c …`: what docker would run inside.
        let result = ended(in_container("shift 3; exec \"$@\"").unwrap());

        assert_eq!(result.exit_code, Some(3));
        assert_eq!(&*result.output, "inside\n");
    }

    #[test]
    fn a_lost_container_is_no_result() {
        let error = in_container("echo 'Error: No such container: cid' >&2; exit 1").unwrap_err();

        assert!(error.contains("scratch"), "{error}");
    }
}
