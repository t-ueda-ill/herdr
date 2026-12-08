//! Reading the agents' own files for their accounts and usage: the remote
//! script for ssh hosts and containers, and the same reads on this host.
//!
//! Neither reads a file that holds a token: Claude's account comes from
//! `~/.claude.json`, Codex's from the first line of its session file.

use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    claude_account, claude_windows, codex_account, codex_auth_email, codex_windows_from_tail,
    with_codex_email, AgentRead, UsageAgent,
};

/// Bytes read from the end of a Codex session file. A `token_count` event
/// is a few hundred bytes, and one comes after every model reply.
const CODEX_TAIL_BYTES: u64 = 64 * 1024;
/// The first line of a Codex session file carries its instructions too.
const CODEX_FIRST_LINE_BYTES: u64 = 1024 * 1024;
/// A whole statusline input is a few KiB; the limits alone are less.
/// `auth.json` holds a few tokens, a few KiB.
const CODEX_AUTH_BYTES: u64 = 64 * 1024;
const CLAUDE_USAGE_FILE_BYTES: u64 = 64 * 1024;

/// Where a statusline writes `rate_limits`, relative to `$HOME`. The whole
/// statusline input is read too, for a line that cannot cut it out.
pub const CLAUDE_USAGE_FILE: &str = ".cache/herdr/usage/claude.json";

/// The script's second argument that reads Codex's login email.
pub const CODEX_EMAIL_ARG: &str = "codex-email";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadMode {
    /// Accounts only.
    Identity,
    /// Accounts and usage.
    Usage,
}

impl ReadMode {
    pub fn arg(self) -> &'static str {
        match self {
            Self::Identity => "ids",
            Self::Usage => "usage",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaceRead {
    pub claude: AgentRead,
    pub codex: AgentRead,
}

impl PlaceRead {
    /// Drops the usage of agents another place reads for, so each account's
    /// usage comes from one place. Why not skip their files: one script
    /// reads both agents, and the reads cost no more.
    pub fn with_windows_of(mut self, agents: &std::collections::BTreeSet<UsageAgent>) -> Self {
        if !agents.contains(&UsageAgent::Claude) {
            self.claude.windows = None;
        }
        if !agents.contains(&UsageAgent::Codex) {
            self.codex.windows = None;
        }
        self
    }

    pub fn for_agent(&self, agent: UsageAgent) -> AgentRead {
        match agent {
            UsageAgent::Claude => self.claude.clone(),
            UsageAgent::Codex => self.codex.clone(),
        }
    }
}

/// Runs as `sh -c USAGE_SCRIPT sh <ids|usage> [codex-email]` on the remote.
/// Codex's newest session file is the newest changed in the last week,
/// compared one by one with `-nt` (why not `ls -t`: `find -exec ... +` can
/// split the files into batches, each sorted alone), else
/// the newest in the two newest date folders, where a `find` without
/// `-mmin` leaves it.
/// POSIX sh and BusyBox only: no `jq`. Each output line is `<tag> <value>`.
/// With `codex-email` it prints the account id and email of Codex's login,
/// and never a token.
///
/// Why awk for `~/.claude.json`: Claude writes it with two-space indents, so
/// the account fields are the lines inside the top-level `oauthAccount`
/// block, and other blocks may hold the ids of other accounts.
pub const USAGE_SCRIPT: &str = r#"mode=$1
codex_email=$2
codex_home=${CODEX_HOME:-$HOME/.codex}
latest=$(find "$codex_home/sessions" -name 'rollout-*.jsonl' -mmin -10080 2>/dev/null | {
  l=
  while IFS= read -r f; do
    if [ -z "$l" ] || [ "$f" -nt "$l" ]; then l=$f; fi
  done
  printf '%s' "$l"
})
prev= last=
[ -n "$latest" ] || for d in "$codex_home"/sessions/*/*/*; do
  [ -d "$d" ] && { prev=$last; last=$d; }
done
if [ -z "$latest" ] && [ -n "$last" ]; then
  if [ -n "$prev" ]; then
    set -- "$last"/rollout-*.jsonl "$prev"/rollout-*.jsonl
  else
    set -- "$last"/rollout-*.jsonl
  fi
  latest=$(ls -t "$@" 2>/dev/null | head -n 1)
fi
if [ -n "$latest" ] && [ -f "$latest" ]; then
  head -n 1 "$latest" | grep -o '"creator_account_id":"[^"]*"' | head -n 1 | sed 's/^/codex-account /'
  if [ "$mode" = usage ]; then
    tail -c 65536 "$latest" | grep '"token_count"' | sed 's/^/codex-limits /'
  fi
fi
if [ "$codex_email" = codex-email ] && [ -f "$codex_home/auth.json" ]; then
  auth=$(tr -d '\n' < "$codex_home/auth.json")
  printf '%s' "$auth" | grep -o '"account_id" *: *"[^"]*"' | head -n 1 | sed 's/^/codex-login /'
  p=$(printf '%s' "$auth" | grep -o '"id_token" *: *"[^"]*"' | head -n 1 | sed 's/.*: *"//; s/"$//' | cut -d. -f2 | tr '_-' '/+')
  case $(( ${#p} % 4 )) in 2) p="$p==" ;; 3) p="$p=" ;; esac
  printf '%s' "$p" | base64 -d 2>/dev/null | grep -o '"email" *: *"[^"]*"' | head -n 1 | sed 's/^/codex-login /'
  auth= p=
fi
claude_json=${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json
if [ -f "$claude_json" ]; then
  awk '/^  "oauthAccount": *\{/ { f = 1; next }
       f && /^  \}/ { exit }
       f && /^    "(accountUuid|emailAddress)"/ { print "claude-account " $0 }' "$claude_json"
fi
if [ "$mode" = usage ] && [ -f "$HOME/.cache/herdr/usage/claude.json" ]; then
  printf 'claude-limits %s\n' "$(head -c 65536 "$HOME/.cache/herdr/usage/claude.json" | tr -d '\n')"
fi
exit 0
"#;

/// Parses what [`USAGE_SCRIPT`] printed.
pub fn parse_script_output(output: &str, mode: ReadMode) -> PlaceRead {
    let mut codex_account_text = None;
    let mut codex_tail = String::new();
    let mut claude_fields = serde_json::Map::new();
    let mut claude_limits = None;
    let mut codex_login = serde_json::Map::new();
    for line in output.lines() {
        let Some((tag, value)) = line.split_once(' ') else {
            continue;
        };
        match tag {
            "codex-account" => codex_account_text = Some(value.to_owned()),
            "codex-limits" => {
                codex_tail.push_str(value);
                codex_tail.push('\n');
            }
            "claude-account" => claude_fields.extend(json_field(value)),
            "codex-login" => codex_login.extend(json_field(value)),
            "claude-limits" => claude_limits = serde_json::from_str::<Value>(value).ok(),
            _ => {}
        }
    }
    PlaceRead {
        claude: AgentRead {
            account: claude_account(&Value::Object(claude_fields)),
            windows: (mode == ReadMode::Usage)
                .then(|| claude_limits.map(|file| super::claude_windows(super::limits_in(&file))))
                .flatten(),
        },
        codex: AgentRead {
            account: with_codex_email(
                codex_account_text.as_deref().and_then(codex_account),
                login_of(&codex_login),
            ),
            windows: (mode == ReadMode::Usage)
                .then(|| codex_windows_from_tail(&codex_tail))
                .flatten(),
        },
    }
}

/// One `"key": value` line, as `grep -o` or Claude's two-space indents give it.
fn json_field(text: &str) -> serde_json::Map<String, Value> {
    let field = text.trim().trim_end_matches(',');
    match serde_json::from_str::<Value>(&format!("{{{field}}}")) {
        Ok(Value::Object(object)) => object,
        _ => serde_json::Map::new(),
    }
}

fn login_of(fields: &serde_json::Map<String, Value>) -> Option<(String, String)> {
    let id = fields.get("account_id")?.as_str()?;
    let email = fields.get("email")?.as_str()?;
    (!email.is_empty() && !email.chars().any(char::is_control))
        .then(|| (id.to_owned(), email.to_owned()))
}

/// The same reads as [`USAGE_SCRIPT`], on this host.
pub fn read_host(
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
    mode: ReadMode,
    codex_email: bool,
) -> PlaceRead {
    let codex_home = env("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let rollout = newest_rollout(&codex_home.join("sessions"));
    let login = codex_email
        .then(|| read_head(&codex_home.join("auth.json"), CODEX_AUTH_BYTES))
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|auth| codex_auth_email(&auth));
    let codex = AgentRead {
        account: with_codex_email(
            rollout
                .as_deref()
                .and_then(|path| read_first_line(path, CODEX_FIRST_LINE_BYTES))
                .as_deref()
                .and_then(codex_account),
            login,
        ),
        windows: match (mode, rollout.as_deref()) {
            (ReadMode::Usage, Some(path)) => read_tail(path, CODEX_TAIL_BYTES)
                .as_deref()
                .and_then(codex_windows_from_tail),
            _ => None,
        },
    };

    let claude_json = env("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.to_path_buf())
        .join(".claude.json");
    let claude = AgentRead {
        account: std::fs::read(&claude_json)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|config| claude_account(config.get("oauthAccount")?)),
        windows: match mode {
            ReadMode::Usage => read_head(&home.join(CLAUDE_USAGE_FILE), CLAUDE_USAGE_FILE_BYTES)
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .map(|file| claude_windows(super::limits_in(&file))),
            ReadMode::Identity => None,
        },
    };
    PlaceRead { claude, codex }
}

/// The newest `rollout-*.jsonl` in any date folder. Why every folder: a
/// resumed session keeps writing to the folder of the day it started.
fn newest_rollout(sessions: &Path) -> Option<PathBuf> {
    let mut days = Vec::new();
    for year in sorted_dirs(sessions) {
        for month in sorted_dirs(&year) {
            days.extend(sorted_dirs(&month));
        }
    }
    days.iter()
        .filter_map(|day| std::fs::read_dir(day).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("rollout-") && name.ends_with(".jsonl")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

fn read_first_line(path: &Path, limit: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufReader::new(file.take(limit))
        .read_line(&mut line)
        .ok()?;
    Some(line)
}

fn read_tail(path: &Path, bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(bytes)))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    Some(String::from_utf8_lossy(&tail).into_owned())
}

fn read_head(path: &Path, bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut head = String::new();
    file.take(bytes).read_to_string(&mut head).ok()?;
    Some(head)
}

// Why Unix only: the tests share the upload scratch trees, which are.
#[cfg(all(test, unix))]
mod tests;
