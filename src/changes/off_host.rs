//! Change lists for work trees over ssh and in containers: one POSIX `sh`
//! script, so a slow connection carries a single round trip.

use super::{
    cut_diff, not_a_repository, snapshots_gone, Diff, DiffQuery, Failure, ListQuery, Listing,
    Snapshot, Store, DEFAULT_BRANCHES, KEEP_DAYS, MAX_DIFF_BYTES, MAX_LIST_BYTES,
    MAX_UNTRACKED_BYTES,
};
use crate::api::schema::ChangesSince;
use crate::offhost::ops::{script_failure, ScriptRunner};
use crate::offhost::parse::after_marker;
use crate::offhost::scripts::repository_prelude;

/// `$1` directory (empty: the login directory), `$2` `1` to trust the
/// repository, `$3` `snapshot`, `list` or `diff`, `$4` store names, `$5`
/// seconds one Git call may run (empty: unbounded), `$6` base (may be empty
/// for `list`), `$7` now, `$8` path, `$9` old path.
///
/// Tokens after the prelude's `ok`, physical path and login directory: `norepo`,
/// `fail message` or `gone`; `snapshot top tree`; `list top base now since`,
/// names left out, an empty token and `git diff-tree` output; or `diff` and
/// the patch. Why `timeout` on Git: it keeps running inside the environment
/// after the host gave up.
fn script() -> String {
    let branches = DEFAULT_BRANCHES.join(" ");
    // `find -size` counts 512-byte blocks, rounded up.
    let blocks = MAX_UNTRACKED_BYTES / 512;
    // `find -mtime +n` starts at n + 1 whole days.
    let days = KEEP_DAYS - 1;
    let diff_cap = MAX_DIFF_BYTES + 1;
    let list_cap = MAX_LIST_BYTES + 1;
    let mut script = repository_prelude();
    script.push_str(&format!(
        r#"
index=
trap '[ -z "$index" ] || rm -f "$index" "$index".*' EXIT
trap 'exit 1' HUP INT PIPE TERM
fail() {{
  printf 'fail\0%s\0' "$1"
  exit 0
}}
[ -n "$gitstate" ] || {{ printf 'norepo\0'; exit 0; }}
[ "$gitstate" = git ] || fail "$gitmsg"
# Why this first: only a repository Git refuses needs the trust.
if [ "$trust" = 1 ] && git -C "$repo" rev-parse --git-dir >/dev/null 2>&1; then trust=0; fi
# Why: a missing object would be fetched with a program its config names.
[ "$trust" = 1 ] && export GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL=
repo=$top
gitdir=$(g rev-parse --absolute-git-dir) && common=$(g rev-parse --git-common-dir) ||
  fail "git could not find its folder"
case "$common" in /*) ;; *) common=$top/$common ;; esac
common=$(cd -P -- "$common" && pwd -P) || fail "git could not find its folder"
stores=$common/herdr/changes
prefix=
if [ "$trust" = 1 ]; then
  # Another user writes this repository's config and Git folder, so a filter or
  # hook would run as this user and a link would redirect our files. Snapshots
  # then use a Git folder of ours.
  id=$(printf %s "$common" | g hash-object --stdin) || fail "git could not name the snapshots"
  prefix=$id-
  stores=${{XDG_STATE_HOME:-$home/.local/state}}/herdr/changes
fi
limit=
if [ -n "$5" ] && command -v timeout >/dev/null 2>&1; then limit="timeout $5"; fi
s() {{
  # Why no hooks: Git calls one after it writes an index, also a copy of it.
  set -- -C "$repo" -c core.fsmonitor=false -c core.splitIndex=false \
    -c "core.hooksPath=$folder/no-hooks" "$@"
  if [ "$trust" = 1 ]; then
    GIT_DIR="$folder/git" GIT_WORK_TREE="$repo" GIT_INDEX_FILE="$index" \
      GIT_OBJECT_DIRECTORY="$folder" $limit git --literal-pathspecs "$@"
  else
    GIT_INDEX_FILE="$index" GIT_OBJECT_DIRECTORY="$folder" $limit git --literal-pathspecs "$@"
  fi
}}
umask 077
# The least Git takes for a repository, plus the format of the objects.
prepare_own_git_dir() {{
  own=$folder/git
  mkdir -p "$own/objects" "$own/refs" &&
    echo 'ref: refs/heads/none' > "$own/HEAD" || return
  if [ "$(g rev-parse --show-object-format 2>/dev/null)" = sha256 ]; then
    printf '[core]\nrepositoryformatversion = 1\n[extensions]\nobjectformat = sha256\n'
  else
    printf '[core]\nrepositoryformatversion = 0\n'
  fi > "$own/config"
}}
# Lets Git read the repository's own objects beside the snapshots.
link_objects() {{
  # Why relative: a host can see the same repository elsewhere, and each side
  # would replace the path of the other.
  objects=../../../objects
  [ "$trust" = 1 ] && objects=$common/objects
  # Why not always: a Git that runs now would read a half-written file.
  [ "$(cat "$folder/info/alternates" 2>/dev/null)" = "$objects" ] ||
    printf '%s\n' "$objects" > "$folder/info/alternates"
}}
# Runs Git into $index.out, at most $1 bytes. Why a file: a pipe hides Git's
# failure, and by then the answer would already say it worked.
compared() {{
  cap=$1; shift
  {{ s diff-tree -r -M --no-ext-diff --no-textconv "$@" 2>"$index.err"; echo $? >"$index.code"; }} |
    head -c "$cap" >"$index.out"
  # Git also fails when `head` stops reading at the limit.
  [ "$(cat "$index.code")" = 0 ] || [ "$(wc -c <"$index.out")" -ge "$cap" ] ||
    fail "$(tail -n 1 "$index.err" | grep . || echo 'git could not compare the snapshots in time')"
}}

if [ "$3" = diff ]; then
  for store in $4; do
    folder=$stores/$prefix$store
    index=$folder/index.$$
    [ -d "$folder" ] || continue
    s cat-file -e "$7^{{tree}}" 2>/dev/null && s cat-file -e "$6^{{tree}}" 2>/dev/null || continue
    : > "$folder/used"
    if [ -n "$9" ]; then set -- "$6" "$7" -- "$8" "$9"; else set -- "$6" "$7" -- "$8"; fi
    compared {diff_cap} -p --no-color "$@"
    printf 'diff\0'
    cat "$index.out"
    exit 0
  done
  printf 'gone\0'
  exit 0
fi

folder=$stores/$prefix${{4%% *}}
index=$folder/index.$$
if [ "$trust" = 1 ]; then
  mkdir -p "$stores" 2>/dev/null
  # Another user's folder or link could redirect what is written below it.
  for own in "${{stores%/*}}" "$stores"; do
    [ -d "$own" ] && [ ! -L "$own" ] && [ -O "$own" ] || fail "$own is not a folder of this user"
  done
fi
# Git compares two trees only from one folder: take the one that holds the base.
if [ -n "$6" ]; then
  first=$folder
  for store in $4; do
    folder=$stores/$prefix$store
    [ -d "$folder" ] && s cat-file -e "$6^{{tree}}" 2>/dev/null && break
    folder=$first
  done
  index=$folder/index.$$
fi
mkdir -p "$folder/info" 2>/dev/null && : > "$folder/used" &&
  link_objects && {{ [ "$trust" != 1 ] || prepare_own_git_dir; }} ||
  fail "cannot write to $stores"
for used in "$stores"/*/used; do
  if [ -n "$(find "$used" -mtime +{days} 2>/dev/null)" ]; then rm -rf "${{used%/used}}"; fi
done
if [ -f "$gitdir/index" ]; then
  # Why `-p`: Git compares the content of a file only when the index is not
  # newer, so a new time hides an edit of the same size.
  cp -p "$gitdir/index" "$index" 2>/dev/null || fail "cannot read the index"
fi
cd "$top" || fail "cannot enter $top"
# Prints the names of the files whose mark in the index is one of $1.
# Why not a missing one with `S`: a sparse checkout left it out, and it would be
# listed as deleted.
marked() {{
  s ls-files -v -z | xargs -0 sh -c '
    want=$1; shift
    for f; do
      case "$want${{f%% *}}" in
        unchanged[hsm]) ;;
        skipped[Ss]) [ -e "./${{f#* }}" ] || [ -L "./${{f#* }}" ] || continue ;;
        *) continue ;;
      esac
      printf "%s\0" "${{f#* }}"
    done
    :' sh "$1"
}}
# Clears the marks in our copy of the index that make Git overlook edits.
# Why two calls: Git clears only one kind of mark at a time.
if s ls-files -v | grep -q '^[hsmS] '; then
  message=$(marked unchanged | s update-index --no-assume-unchanged -z --stdin 2>&1 &&
    marked skipped | s update-index --no-skip-worktree -z --stdin 2>&1) ||
    fail "$(printf '%s\n' "$message" | tail -n 1)"
fi
# Why not `add -u`: it runs `git status` in every submodule, with the
# submodule's own config.
message=$(s ls-files --modified --deleted -z 2>&1 >"$index.changed" &&
  s update-index --add --remove -z --stdin 2>&1 <"$index.changed") ||
  fail "$(printf '%s\n' "$message" | tail -n 1)"
# $1 `keep` prints the untracked files a snapshot takes, `skip` the others.
# Why `./`: a name can start with a dash. Nested repositories are folders here.
untracked() {{
  s ls-files --others --exclude-standard -z | xargs -0 sh -c '
    want=$1; shift
    for f; do
      f=./$f
      if [ -L "$f" ] || {{ [ -f "$f" ] && [ -r "$f" ]; }}; then
        [ "$want" = keep ] && printf "%s\0" "$f"
      elif [ -f "$f" ] && [ "$want" = skip ]; then
        printf "%s\0" "$f"
      fi
    done
    :' sh "$1"
}}
large() {{
  s ls-files --others --exclude-standard -z | xargs -0 sh -c '
    for f; do [ ! -L "$f" ] && [ -f "$f" ] && [ -r "$f" ] && printf "%s\0" "./$f"; done; :' sh |
    xargs -0 sh -c '[ $# = 0 ] || find "$@" -prune -size +{blocks} -print0' sh
}}
skipped=
if [ "$3" = list ]; then skipped=$index.skipped; {{ large; untracked skip; }} > "$skipped"; fi
message=$(untracked keep |
  xargs -0 sh -c '[ $# = 0 ] || find "$@" -prune ! -size +{blocks} -print0' sh |
  s update-index --add -z --stdin 2>&1) ||
  fail "$(printf '%s\n' "$message" | tail -n 1)"
tree=$(s write-tree 2>/dev/null)
rm -f "$index" "$index.lock"
[ -n "$tree" ] || fail "git could not write the snapshot"
if [ "$3" = snapshot ]; then printf 'snapshot\0%s\0%s\0' "$top" "$tree"; exit 0; fi

if [ -n "$6" ] && s cat-file -e "$6^{{tree}}" 2>/dev/null; then
  since=task; base=$6
else
  since=head
  if head=$(g rev-parse --verify --quiet 'HEAD^{{commit}}'); then
    base=$head
    for branch in {branches}; do
      tip=$(g rev-parse --verify --quiet "$branch^{{commit}}") || continue
      fork=$(g merge-base "$head" "$tip" 2>/dev/null)
      if [ -n "$fork" ] && [ "$fork" != "$head" ]; then since=branch; base=$fork; fi
      break
    done
    base=$(g rev-parse --verify --quiet "$base^{{tree}}")
  else
    base=$(s mktree </dev/null)
  fi
fi
[ -n "$base" ] || fail "the base commit has no tree"
compared {list_cap} --raw --numstat -z "$base" "$tree"
if [ "$since" = task ]; then
  # Files Git no longer lists but that still exist, as when an untracked file
  # became ignored.
  s diff-tree -r -M --diff-filter=D --name-only -z "$base" "$tree" | xargs -0 sh -c '
    for f; do
      f=./$f
      if [ -L "$f" ] || {{ [ -e "$f" ] && [ ! -d "$f" ]; }}; then printf "%s\0" "$f"; fi
    done
    :' sh >> "$skipped"
fi
printf 'list\0%s\0%s\0%s\0%s\0' "$top" "$base" "$tree" "$since"
cat "$skipped"
printf '\0'
cat "$index.out"
"#
    ));
    script
}

/// The script's answer: a word, then what follows it.
fn run<'a>(
    runner: &dyn ScriptRunner,
    dir: &str,
    trust: bool,
    mode: &str,
    store: &Store,
    rest: [&str; 4],
    output: &'a mut Vec<u8>,
) -> Result<(&'a [u8], &'a [u8]), Failure> {
    let stores = store.read().join(" ");
    let seconds = runner
        .seconds_left()
        .map(|seconds| seconds.max(1).to_string())
        .unwrap_or_default();
    let [base, now, path, old_path] = rest;
    let trust = if trust { "1" } else { "0" };
    *output = runner
        .run(
            &script(),
            &[
                dir, trust, mode, &stores, &seconds, base, now, path, old_path,
            ],
        )
        .map_err(|error| error.failure())?;
    answer(output, dir)
}

/// The word a script answers after the prelude's tokens, and what follows it.
pub(crate) fn answer<'a>(output: &'a [u8], dir: &str) -> Result<(&'a [u8], &'a [u8]), Failure> {
    let answer = after_marker(output).map_err(|error| script_failure(error, dir))?;
    let (state, rest) = token(answer)?;
    if let Some(status) = crate::offhost::parse::status_of(state) {
        return Err(script_failure(
            crate::offhost::parse::ParseFailure::Script(status),
            dir,
        ));
    }
    // The physical path and the login directory.
    let (_, rest) = token(rest)?;
    let (_, rest) = token(rest)?;
    let (word, rest) = token(rest)?;
    match word {
        b"norepo" => Err(not_a_repository(dir)),
        b"gone" => Err(snapshots_gone()),
        b"fail" => Err(("changes_failed", text(token(rest)?.0))),
        _ => Ok((word, rest)),
    }
}

fn unexpected() -> Failure {
    (
        "changes_failed",
        "unexpected output from the environment".into(),
    )
}

pub(crate) fn token(bytes: &[u8]) -> Result<(&[u8], &[u8]), Failure> {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(unexpected)?;
    Ok((&bytes[..end], &bytes[end + 1..]))
}

fn text(token: &[u8]) -> String {
    String::from_utf8_lossy(token).into_owned()
}

pub(crate) fn snapshot(
    runner: &dyn ScriptRunner,
    dir: &str,
    store: &Store,
    trust: bool,
) -> Result<Snapshot, Failure> {
    let mut output = Vec::new();
    let (word, rest) = run(runner, dir, trust, "snapshot", store, [""; 4], &mut output)?;
    if word != b"snapshot" {
        return Err(unexpected());
    }
    let (top, rest) = token(rest)?;
    let (tree, _) = token(rest)?;
    Ok(Snapshot {
        top: text(top),
        tree: text(tree),
    })
}

pub(crate) fn list(runner: &dyn ScriptRunner, query: &ListQuery<'_>) -> Result<Listing, Failure> {
    let mut output = Vec::new();
    let (word, rest) = run(
        runner,
        query.dir,
        query.trust_repository,
        "list",
        query.store,
        [query.base.unwrap_or(""), "", "", ""],
        &mut output,
    )?;
    if word != b"list" {
        return Err(unexpected());
    }
    let (top, rest) = token(rest)?;
    let (base, rest) = token(rest)?;
    let (now, rest) = token(rest)?;
    let (since, mut rest) = token(rest)?;
    let since = match since {
        b"task" => ChangesSince::TaskStart,
        b"branch" => ChangesSince::BranchStart,
        _ => ChangesSince::Head,
    };
    let mut left_out = Vec::new();
    loop {
        let (name, after) = token(rest)?;
        rest = after;
        if name.is_empty() {
            break;
        }
        left_out.push(text(name.strip_prefix(b"./").unwrap_or(name)));
    }
    Ok(Listing::new(
        text(top),
        (text(base), since),
        text(now),
        query.base.is_some() && since != ChangesSince::TaskStart,
        rest,
        left_out,
    ))
}

pub(crate) fn diff(runner: &dyn ScriptRunner, query: &DiffQuery<'_>) -> Result<Diff, Failure> {
    query.validate()?;
    let mut output = Vec::new();
    let (word, patch) = run(
        runner,
        query.dir,
        query.trust_repository,
        "diff",
        query.store,
        [
            query.base,
            query.now,
            query.path,
            query.old_path.unwrap_or(""),
        ],
        &mut output,
    )?;
    if word != b"diff" {
        return Err(unexpected());
    }
    Ok(cut_diff(patch.to_vec()))
}
