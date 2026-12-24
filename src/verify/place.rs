//! Finds the work tree of a directory and reads its `.herdr/verify.toml`.

use std::time::Instant;

use super::{Definition, Place, DEFINITION_PATH, MAX_DEFINITION_BYTES};
use crate::api::schema::Location;
use crate::changes::Failure;
use crate::offhost::ops::ScriptRunner;
use crate::offhost::scripts::repository_prelude;

fn read(
    top: String,
    git_dir: String,
    location: Location,
    file: Option<&[u8]>,
) -> Result<(Place, Definition), Failure> {
    let file = file.ok_or_else(|| {
        (
            "verify_not_defined",
            format!("no {DEFINITION_PATH} in {top}"),
        )
    })?;
    let definition = Definition::parse(file).map_err(|reason| {
        (
            "verify_invalid",
            format!("cannot use {DEFINITION_PATH} in {top}: {reason}"),
        )
    })?;
    Ok((
        Place {
            location,
            top,
            git_dir,
        },
        definition,
    ))
}

pub(crate) fn on_host(
    dir: &str,
    location: Location,
    deadline: Instant,
) -> Result<(Place, Definition), Failure> {
    let (top, git_dir) = crate::changes::host::work_tree(dir, deadline)?;
    let path = std::path::Path::new(&top).join(DEFINITION_PATH);
    let file = match std::fs::metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(
            crate::files::read_prefix(&path, MAX_DEFINITION_BYTES + 1)
                .map_err(|(_, message)| ("verify_invalid", message))?,
        ),
    };
    read(top, git_dir, location, file.as_deref())
}

/// `$1` directory, `$2` `0`, `$3` byte cap. Tokens after the prelude's:
/// `norepo`, `fail message`, `none top common`, or `file top common` and the
/// start of the file.
fn script() -> String {
    let mut script = repository_prelude();
    script.push_str(&format!(
        r#"
[ -n "$gitstate" ] || {{ printf 'norepo\0'; exit 0; }}
[ "$gitstate" = git ] || {{ printf 'fail\0%s\0' "$gitmsg"; exit 0; }}
repo=$top
common=$(g rev-parse --git-common-dir)
case "$common" in /*) ;; *) common=$top/$common ;; esac
common=$(cd -P -- "$common" && pwd -P) || {{ printf 'fail\0git could not find its folder\0'; exit 0; }}
file=$top/{DEFINITION_PATH}
if [ ! -e "$file" ]; then printf 'none\0%s\0%s\0' "$top" "$common"; exit 0; fi
if [ ! -f "$file" ] || [ ! -r "$file" ]; then printf 'fail\0cannot read %s\0' "$file"; exit 0; fi
printf 'file\0%s\0%s\0' "$top" "$common"
head -c "$3" "$file"
"#
    ));
    script
}

pub(crate) fn off_host(
    runner: &dyn ScriptRunner,
    dir: &str,
    location: Location,
) -> Result<(Place, Definition), Failure> {
    let cap = (MAX_DEFINITION_BYTES + 1).to_string();
    let output = runner
        .run(&script(), &[dir, "0", &cap])
        .map_err(|error| error.failure())?;
    let (word, rest) = crate::changes::off_host::answer(&output, dir)?;
    let (top, rest) = crate::changes::off_host::token(rest)?;
    let (git_dir, file) = crate::changes::off_host::token(rest)?;
    let text = |token: &[u8]| String::from_utf8_lossy(token).into_owned();
    read(
        text(top),
        text(git_dir),
        location,
        (word == b"file").then_some(file),
    )
}
