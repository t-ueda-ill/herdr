//! Rate-limit usage (5h / 1w windows) of the coding agents' accounts.
//!
//! Claude Code gives its usage only to its statusline command, and Codex
//! writes it into its session files. This module holds the contract types,
//! the parsers for both sources, and [`AgentUsageTable`]: pure data in
//! `AppState`, keyed by account so that one account running on several
//! machines is read once and shown once.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::detect::Agent;

pub(crate) mod read;

pub const FIVE_HOURS_MINUTES: u32 = 300;
pub const ONE_WEEK_MINUTES: u32 = 10_080;

/// How long an account seen at a place is trusted before it is read again.
/// Why not on every poll: the account changes only on a login, and reading
/// `~/.claude.json` (hundreds of KiB) each minute would be waste.
pub const IDENTITY_TTL_SECS: i64 = 600;

/// Longest account label kept. The sidebar column is 26 cells wide.
pub const MAX_LABEL_CHARS: usize = 6;

/// The agents whose usage herdr knows how to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UsageAgent {
    Claude,
    Codex,
}

impl UsageAgent {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    pub fn from_agent(agent: Agent) -> Option<Self> {
        match agent {
            Agent::Claude => Some(Self::Claude),
            Agent::Codex => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    /// Claude's usage file holds no account: a statusline writes it for
    /// whichever account was logged in then.
    pub fn usage_file_lacks_account(self) -> bool {
        self == Self::Claude
    }

    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.label() == label)
    }
}

/// One rate-limit window. Integers only: the client snapshot derives `Eq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageWindow {
    /// 300 for the 5h window, 10080 for the 1w window.
    pub minutes: u32,
    /// 0..=100, rounded.
    pub used_percent: u8,
    /// Unix epoch seconds.
    pub resets_at: i64,
}

/// Where an agent runs. Taken from the pane that reported or was read, never
/// from the payload, because a pane's output can claim anything.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UsagePlace {
    Host,
    /// `host` is the alias shown; `login` tells apart users and ssh config
    /// files that reach one alias, which have different home directories.
    Ssh {
        host: String,
        login: String,
    },
    /// `name` is the reference shown; `instance` tells apart Compose
    /// replicas and `docker exec` users, which have different home
    /// directories.
    Container {
        name: String,
        instance: String,
        ssh_host: Option<String>,
        ssh_login: Option<String>,
    },
}

impl UsagePlace {
    pub fn label(&self) -> String {
        match self {
            Self::Host => "host".to_owned(),
            Self::Ssh { host, .. } => host.clone(),
            Self::Container { name, .. } => name.clone(),
        }
    }

    /// The id `agent list --location` takes: `local`, `ssh:<alias>`,
    /// `container:<ref>`, or `ssh:<alias>/container:<ref>`.
    pub fn location_id(&self) -> String {
        match self {
            Self::Host => "local".to_owned(),
            Self::Ssh { host, .. } => format!("ssh:{host}"),
            Self::Container {
                name,
                ssh_host: None,
                ..
            } => format!("container:{name}"),
            Self::Container {
                name,
                ssh_host: Some(host),
                ..
            } => format!("ssh:{host}/container:{name}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub id: String,
    /// Shown as the part before `@`. Codex keeps its email inside a token
    /// file that herdr does not read, so it has none.
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountKey {
    Known {
        agent: UsageAgent,
        id: String,
    },
    /// The account at this place is not known yet, or cannot be known.
    /// Such a place stands for its own account.
    Unknown {
        agent: UsageAgent,
        place: UsagePlace,
    },
}

impl AccountKey {
    fn agent(&self) -> UsageAgent {
        match self {
            Self::Known { agent, .. } | Self::Unknown { agent, .. } => *agent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    account: Option<AccountInfo>,
    checked_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredUsage {
    windows: Vec<UsageWindow>,
    reported_at: i64,
}

/// One account to show: its agent, its label and its windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRow {
    pub agent: UsageAgent,
    pub label: String,
    pub account_id: Option<String>,
    pub places: Vec<UsagePlace>,
    pub windows: Vec<UsageWindow>,
}

/// What one read of a place found for one agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentRead {
    pub account: Option<AccountInfo>,
    /// `None` when the read did not look at usage (an identity-only read)
    /// or found none.
    pub windows: Option<Vec<UsageWindow>>,
}

#[derive(Debug, Default)]
pub struct AgentUsageTable {
    identities: HashMap<(UsageAgent, UsagePlace), Identity>,
    usage: BTreeMap<AccountKey, StoredUsage>,
    /// Windows a place's file held when its account changed. They belong
    /// to the account before, so reads are skipped until the file changes.
    stale_files: HashMap<(UsageAgent, UsagePlace), Vec<UsageWindow>>,
}

/// Two resets this close are the same window: a reported time can move by
/// a few seconds between reads.
const SAME_WINDOW_SECS: i64 = 60;

/// Keeps the newer of each window. Why: the host has two sources, the
/// statusline report and the file, and either can be the older one. Within
/// one window the used share only grows, so the larger value is the newer.
fn merge_windows(stored: &[UsageWindow], incoming: Vec<UsageWindow>) -> Vec<UsageWindow> {
    let mut merged: Vec<UsageWindow> = incoming
        .into_iter()
        .map(
            |new| match stored.iter().find(|old| old.minutes == new.minutes) {
                Some(old) if old.resets_at - new.resets_at > SAME_WINDOW_SECS => *old,
                Some(old) if (old.resets_at - new.resets_at).abs() <= SAME_WINDOW_SECS => {
                    UsageWindow {
                        used_percent: old.used_percent.max(new.used_percent),
                        ..*old
                    }
                }
                _ => new,
            },
        )
        .collect();
    for old in stored {
        if !merged.iter().any(|window| window.minutes == old.minutes) {
            merged.push(*old);
        }
    }
    merged.sort_by_key(|window| window.minutes);
    merged
}

impl AgentUsageTable {
    pub fn key_for(&self, agent: UsageAgent, place: &UsagePlace) -> AccountKey {
        match self
            .identities
            .get(&(agent, place.clone()))
            .and_then(|identity| identity.account.as_ref())
        {
            Some(account) => AccountKey::Known {
                agent,
                id: account.id.clone(),
            },
            None => AccountKey::Unknown {
                agent,
                place: place.clone(),
            },
        }
    }

    pub fn identity_due(&self, agent: UsageAgent, place: &UsagePlace, now: i64) -> bool {
        self.identities
            .get(&(agent, place.clone()))
            .is_none_or(|identity| now.saturating_sub(identity.checked_at) >= IDENTITY_TTL_SECS)
    }

    /// Makes every identity due, as after a change in what a read finds.
    pub fn expire_identities(&mut self) {
        for identity in self.identities.values_mut() {
            identity.checked_at = i64::MIN;
        }
    }

    /// Returns true when a shown row can change.
    pub fn record_identity(
        &mut self,
        agent: UsageAgent,
        place: &UsagePlace,
        account: Option<AccountInfo>,
        now: i64,
    ) -> bool {
        let before = self.key_for(agent, place);
        let email_before = self.email_of(&before);
        self.identities.insert(
            (agent, place.clone()),
            Identity {
                account,
                checked_at: now,
            },
        );
        let after = self.key_for(agent, place);
        if before == after {
            return self.email_of(&after) != email_before;
        }
        // Usage read before the account was known belongs to that account.
        if let AccountKey::Unknown { .. } = before {
            if let Some(moved) = self.usage.remove(&before) {
                // Why merge: either record can hold the newer of a window.
                let merged = match self.usage.get(&after) {
                    Some(kept) => StoredUsage {
                        windows: merge_windows(&kept.windows, moved.windows),
                        reported_at: kept.reported_at.max(moved.reported_at),
                    },
                    None => moved,
                };
                self.usage.insert(after, merged);
            }
        }
        true
    }

    /// Returns true when the stored windows changed.
    pub fn apply_windows(
        &mut self,
        agent: UsageAgent,
        place: &UsagePlace,
        windows: Vec<UsageWindow>,
        now: i64,
    ) -> bool {
        let key = self.key_for(agent, place);
        let mut windows = windows;
        windows.sort_by_key(|window| window.minutes);
        windows.dedup_by_key(|window| window.minutes);
        if let Some(stored) = self.usage.get(&key) {
            windows = merge_windows(&stored.windows, windows);
        }
        match self.usage.get_mut(&key) {
            Some(stored) if stored.windows == windows => {
                stored.reported_at = now;
                false
            }
            _ => {
                self.usage.insert(
                    key,
                    StoredUsage {
                        windows,
                        reported_at: now,
                    },
                );
                true
            }
        }
    }

    /// Applies one read. Returns true when a shown row can change.
    pub fn apply_read(
        &mut self,
        agent: UsageAgent,
        place: &UsagePlace,
        read: AgentRead,
        identity_checked: bool,
        now: i64,
    ) -> bool {
        let mut changed = false;
        let before = self.key_for(agent, place);
        if identity_checked {
            changed |= self.record_identity(agent, place, read.account, now);
        }
        let Some(windows) = read.windows.filter(|windows| !windows.is_empty()) else {
            return changed;
        };
        let slot = (agent, place.clone());
        // Why Claude only: Codex reads its account and usage from one file.
        let switched = agent.usage_file_lacks_account()
            && matches!(before, AccountKey::Known { .. })
            && before != self.key_for(agent, place);
        if switched {
            self.stale_files.insert(slot, windows);
            return changed;
        }
        if self.stale_files.get(&slot) == Some(&windows) {
            return changed;
        }
        self.stale_files.remove(&slot);
        changed | self.apply_windows(agent, place, windows, now)
    }

    /// The places to read so each running account is read at one place only:
    /// a place where it works now, the host before others, else the first
    /// place in order. Why not every place: N places would read N times.
    pub fn reader_places(
        &self,
        running: &BTreeSet<(UsageAgent, UsagePlace)>,
        active: &BTreeSet<(UsageAgent, UsagePlace)>,
    ) -> BTreeSet<(UsageAgent, UsagePlace)> {
        // Lower ranks first: a place whose agent works now writes fresh
        // usage, and the host costs no ssh round trip.
        let rank = |agent: UsageAgent, place: &UsagePlace| {
            (
                !active.contains(&(agent, place.clone())),
                *place != UsagePlace::Host,
            )
        };
        let mut chosen: BTreeMap<AccountKey, UsagePlace> = BTreeMap::new();
        for (agent, place) in running {
            let key = self.key_for(*agent, place);
            let better = chosen
                .get(&key)
                .is_none_or(|kept| rank(*agent, place) < rank(*agent, kept));
            if better {
                chosen.insert(key, place.clone());
            }
        }
        chosen
            .into_iter()
            .map(|(key, place)| (key.agent(), place))
            .collect()
    }

    /// Rows for the accounts that have a running agent and known usage.
    pub fn rows(
        &self,
        running: &BTreeSet<(UsageAgent, UsagePlace)>,
        labels: &BTreeMap<String, String>,
    ) -> Vec<UsageRow> {
        let mut places: BTreeMap<AccountKey, Vec<UsagePlace>> = BTreeMap::new();
        for (agent, place) in running {
            places
                .entry(self.key_for(*agent, place))
                .or_default()
                .push(place.clone());
        }
        let mut rows: Vec<UsageRow> = places
            .into_iter()
            .filter_map(|(key, places)| {
                let stored = self.usage.get(&key)?;
                Some(UsageRow {
                    agent: key.agent(),
                    label: self.label_for(&key, labels),
                    account_id: match &key {
                        AccountKey::Known { id, .. } => Some(id.clone()),
                        AccountKey::Unknown { .. } => None,
                    },
                    places,
                    windows: stored.windows.clone(),
                })
            })
            .collect();
        rows.sort_by(|left, right| (left.agent, &left.label).cmp(&(right.agent, &right.label)));
        rows
    }

    fn email_of(&self, key: &AccountKey) -> Option<String> {
        let AccountKey::Known { agent, id } = key else {
            return None;
        };
        self.identities
            .iter()
            .filter(|((identity_agent, _), _)| identity_agent == agent)
            .filter_map(|(_, identity)| identity.account.as_ref())
            .filter(|account| &account.id == id)
            // Why any place: Codex's email can be readable in one place only.
            .find_map(|account| account.email.clone())
    }

    fn label_for(&self, key: &AccountKey, labels: &BTreeMap<String, String>) -> String {
        let label = match key {
            AccountKey::Known { id, .. } => labels.get(id).cloned().unwrap_or_else(|| {
                self.email_of(key)
                    .and_then(|email| email.split('@').next().map(str::to_owned))
                    .filter(|local| !local.is_empty())
                    .unwrap_or_else(|| short_id(id))
            }),
            AccountKey::Unknown { place, .. } => place.label(),
        };
        clean_label(&label)
    }
}

/// The id without a type prefix such as `user-`, first characters only.
fn short_id(id: &str) -> String {
    let bare = id.rsplit_once('-').map_or(id, |(prefix, rest)| {
        if prefix.chars().all(|c| c.is_ascii_alphabetic()) {
            rest
        } else {
            id
        }
    });
    bare.chars().take(MAX_LABEL_CHARS).collect()
}

fn clean_label(label: &str) -> String {
    label
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_LABEL_CHARS)
        .collect()
}

/// A percent from either agent. Values over 100 happen when a limit is
/// overrun; they show as 100.
pub fn percent(value: f64) -> Option<u8> {
    (value.is_finite() && value >= 0.0).then(|| value.round().min(100.0) as u8)
}

/// Claude has sent `resets_at` as epoch seconds; ISO-8601 is accepted too
/// because user statusline scripts in the wild handle both.
pub fn epoch_or_iso(value: &Value) -> Option<i64> {
    if let Some(seconds) = value.as_i64() {
        return Some(seconds);
    }
    if let Some(seconds) = value.as_f64().filter(|seconds| seconds.is_finite()) {
        return Some(seconds as i64);
    }
    let text = value.as_str()?;
    if let Ok(seconds) = text.parse::<i64>() {
        return Some(seconds);
    }
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(time::OffsetDateTime::unix_timestamp)
}

/// Windows from Claude's `rate_limits` object (`five_hour`, `seven_day`).
pub fn claude_windows(rate_limits: &Value) -> Vec<UsageWindow> {
    [
        ("five_hour", FIVE_HOURS_MINUTES),
        ("seven_day", ONE_WEEK_MINUTES),
    ]
    .into_iter()
    .filter_map(|(key, minutes)| {
        let window = rate_limits.get(key)?;
        Some(UsageWindow {
            minutes,
            used_percent: percent(window.get("used_percentage")?.as_f64()?)?,
            resets_at: epoch_or_iso(window.get("resets_at")?)?,
        })
    })
    .collect()
}

/// `rate_limits` in a Claude statusline input. A file that holds only the
/// limits, as a statusline with `jq` can write, works too.
pub(crate) fn limits_in(input: &Value) -> &Value {
    input.get("rate_limits").unwrap_or(input)
}

/// The windows in a Claude statusline input; none when it is not JSON.
pub fn claude_statusline_windows(input: &str) -> Vec<UsageWindow> {
    serde_json::from_str::<Value>(input)
        .map(|input| claude_windows(limits_in(&input)))
        .unwrap_or_default()
}

/// The account from `~/.claude.json`.
pub fn claude_account(oauth_account: &Value) -> Option<AccountInfo> {
    let id = oauth_account.get("accountUuid")?.as_str()?;
    if id.is_empty() {
        return None;
    }
    Some(AccountInfo {
        id: id.to_owned(),
        email: oauth_account
            .get("emailAddress")
            .and_then(Value::as_str)
            .filter(|email| !email.is_empty())
            .map(str::to_owned),
    })
}

fn codex_window(limit: &Value) -> Option<UsageWindow> {
    Some(UsageWindow {
        minutes: u32::try_from(limit.get("window_minutes")?.as_u64()?).ok()?,
        used_percent: percent(limit.get("used_percent")?.as_f64()?)?,
        resets_at: epoch_or_iso(limit.get("resets_at")?)?,
    })
}

/// Windows from the newest `token_count` event in the tail of a Codex
/// rollout file. The label comes from `window_minutes`, not from which of
/// `primary` and `secondary` holds it.
pub fn codex_windows_from_tail(tail: &str) -> Option<Vec<UsageWindow>> {
    tail.lines().rev().find_map(|line| {
        if !line.contains("\"token_count\"") {
            return None;
        }
        let event: Value = serde_json::from_str(line).ok()?;
        let payload = event.get("payload")?;
        if payload.get("type")?.as_str()? != "token_count" {
            return None;
        }
        let limits = payload.get("rate_limits")?;
        // Other limit ids are per-model extras; the account's own limit is
        // `codex`, and older files carry no id.
        if limits
            .get("limit_id")
            .and_then(Value::as_str)
            .is_some_and(|id| id != "codex")
        {
            return None;
        }
        let windows: Vec<_> = ["primary", "secondary"]
            .into_iter()
            .filter_map(|key| codex_window(limits.get(key)?))
            .collect();
        (!windows.is_empty()).then_some(windows)
    })
}

/// The account from the first line (`session_meta`) of a Codex rollout, or
/// from the `"creator_account_id":"…"` fragment the remote script prints.
pub fn codex_account(text: &str) -> Option<AccountInfo> {
    let text = text.trim();
    let id = if text.starts_with("\"creator_account_id\"") {
        let wrapped: Value = serde_json::from_str(&format!("{{{text}}}")).ok()?;
        wrapped.get("creator_account_id")?.as_str()?.to_owned()
    } else {
        let line: Value = serde_json::from_str(text).ok()?;
        line.get("payload")?
            .get("creator_account_id")?
            .as_str()?
            .to_owned()
    };
    (!id.is_empty() && !id.chars().any(char::is_control)).then_some(AccountInfo { id, email: None })
}

/// The login in Codex's `auth.json`: its account id and the `email` claim
/// of its `id_token`. The tokens themselves are dropped here.
pub fn codex_auth_email(auth: &Value) -> Option<(String, String)> {
    use base64::Engine as _;

    let tokens = auth.get("tokens")?;
    let account_id = tokens.get("account_id")?.as_str()?;
    let payload = tokens.get("id_token")?.as_str()?.split('.').nth(1)?;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&claims).ok()?;
    let email = claims.get("email")?.as_str()?;
    clean_email(email).map(|email| (account_id.to_owned(), email))
}

fn clean_email(email: &str) -> Option<String> {
    (!email.is_empty() && !email.chars().any(char::is_control)).then(|| email.to_owned())
}

/// Gives a Codex account its email when the login is that account. Why the
/// check: the newest session can belong to an account since logged out.
pub fn with_codex_email(
    account: Option<AccountInfo>,
    login: Option<(String, String)>,
) -> Option<AccountInfo> {
    let mut account = account?;
    if let Some((id, email)) = login {
        if id == account.id {
            account.email = Some(email);
        }
    }
    Some(account)
}

#[cfg(test)]
mod tests;
