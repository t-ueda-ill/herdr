//! The fixed POSIX `sh` programs run inside a pane's environment.
//!
//! Why not interpolate: every variable part (paths, revisions, flags) arrives
//! as a positional argument, so a hostile file name can never become code.
//! Why only POSIX `sh` features: Alpine images ship BusyBox, which has no
//! `find -printf`, `stat -c`, or GNU `ls` extensions.
//! Output is NUL-separated tokens: names may contain any byte but NUL, and a
//! leading status token lets the parser tell "missing" from "empty" without
//! reading stderr.

/// Entries the listing script prints. The listing is sorted server-side, so a
/// larger directory is approximate: Why not print everything: a directory of a
/// million names would exceed the output cap before the deadline.
pub(crate) const LIST_SCRIPT_ENTRY_CAP: usize = 5_000;

/// Bytes of each `git ls-files` / `find` stream the index script forwards.
pub(crate) const INDEX_STREAM_BYTE_CAP: usize = 16 * 1024 * 1024;

/// Why 8 MiB + 1: one byte past the text limit proves the file is too large
/// without shipping all of it.
pub(crate) const READ_SCRIPT_BYTE_CAP: u64 = crate::files::MAX_TEXT_BYTES + 1;

/// First record of every script's output. Why: the remote login shell may print
/// a banner (`~/.bashrc`, MOTD) before the command runs, and the parser skips
/// everything up to this marker.
pub(crate) const OUTPUT_MARKER: &str = "HERDR-OFFHOST-1";

/// Enters `$1` (`$HOME`, then `/`, when empty) and reports its physical path
/// and the login directory, which is the pane's root when it never reported one.
const ENTER_DIRECTORY: &str = r#"
printf 'HERDR-OFFHOST-1\0'
if [ -z "$1" ]; then
  cd -P -- "${HOME:-/}" 2>/dev/null || cd -P -- / 2>/dev/null || { printf 'eacces\0'; exit 0; }
elif [ ! -e "$1" ]; then
  printf 'enoent\0'; exit 0
elif [ ! -d "$1" ]; then
  printf 'notdir\0'; exit 0
else
  cd -P -- "$1" 2>/dev/null || { printf 'eacces\0'; exit 0; }
fi
# Why check: a directory with search but no read permission passes `cd`, yet
# its globs match nothing, which would read as an empty directory.
[ -r . ] || { printf 'eacces\0'; exit 0; }
cwd=$(pwd -P)
home=$(cd -P -- "${HOME:-/}" 2>/dev/null && pwd -P || printf /)
printf 'ok\0%s\0%s\0' "$cwd" "$home"
"#;

/// Sets `repo` to the nearest ancestor holding a `.git` file (worktree or
/// submodule) or a `.git/HEAD`, without running git so a plain directory costs
/// no process. Why not any `.git` entry: a stray empty directory of that name
/// would make every directory below it look like a broken repository. Skips `.git` itself: git refuses to work there.
const FIND_REPOSITORY: &str = r#"
trust=$2
repo=
case "$cwd/" in
  */.git/*) ;;
  *)
    d=$cwd
    while :; do
      if [ -f "$d/.git" ] || [ -e "$d/.git/HEAD" ]; then repo=$d; break; fi
      [ "$d" = / ] && break
      d=${d%/*}
      [ -n "$d" ] || d=/
    done
    ;;
esac
g() {
  if [ "$trust" = 1 ]; then
    git -c "safe.directory=$repo" -C "$repo" "$@"
  else
    git -C "$repo" "$@"
  fi
}
"#;

/// Sets `gitstate` to `git` (with `top`), `giterr` (with `gitmsg`), or leaves
/// it empty outside a repository.
/// Why stdout and stderr are captured apart: git prints advice and warnings to
/// stderr that must not become part of the path.
const GIT_TOP: &str = r#"
gitstate=
if [ -n "$repo" ]; then
  if ! command -v git >/dev/null 2>&1; then
    gitstate=giterr
    gitmsg="git not installed"
  elif top=$(g rev-parse --show-toplevel 2>/dev/null) && [ -n "$top" ]; then
    gitstate=git
  else
    gitstate=giterr
    gitmsg=$(g rev-parse --show-toplevel 2>&1 >/dev/null | head -n 1)
  fi
fi
"#;

/// `$1` directory (empty: the login directory), `$2` `1` to trust the repository.
///
/// Tokens: `ok`, physical path, login directory, then per entry `e kind target name`
/// (kind `d f l o`; target `d f o x` for links, else empty), `total n`, and
/// one of `nogit`, `giterr message`, or `git prefix <ignored paths…> rc status`.
pub(crate) fn list_script() -> String {
    let cap = LIST_SCRIPT_ENTRY_CAP;
    let mut script = String::new();
    script.push_str(ENTER_DIRECTORY);
    script.push_str(FIND_REPOSITORY);
    script.push_str(GIT_TOP);
    script.push_str(&format!(
        r#"
n=0
for f in .[!.]* ..?* *; do
  [ -e "$f" ] || [ -L "$f" ] || continue
  [ "$f" = .git ] && continue
  n=$((n+1))
  [ "$n" -gt {cap} ] && continue
  t=
  if [ -L "$f" ]; then
    k=l
    if [ -d "$f" ]; then t=d; elif [ -f "$f" ]; then t=f; elif [ -e "$f" ]; then t=o; else t=x; fi
  elif [ -d "$f" ]; then k=d
  elif [ -f "$f" ]; then k=f
  else k=o
  fi
  printf 'e\0%s\0%s\0%s\0' "$k" "$t" "$f"
done
printf 'total\0%s\0' "$n"
if [ -z "$gitstate" ]; then
  printf 'nogit\0'
elif [ "$gitstate" = giterr ]; then
  printf 'giterr\0%s\0' "$gitmsg"
else
  # Why `base`: the root repository `/` would turn `"$top"/*` into `//*`.
  base=${{top%/}}
  case "$cwd" in
    "$top"|"$base"/*)
      rel=${{cwd#"$base"}}
      rel=${{rel#/}}
      [ -n "$rel" ] && rel=$rel/
      repo=$top
      printf 'git\0%s\0' "$rel"
      n=0
      {{
        for f in .[!.]* ..?* *; do
          [ -e "$f" ] || [ -L "$f" ] || continue
          [ "$f" = .git ] && continue
          n=$((n+1))
          [ "$n" -gt {cap} ] && continue
          printf '%s\0' "$rel$f"
        done
      }} | g check-ignore -z --stdin
      printf 'rc\0%s\0' "$?"
      ;;
    *) printf 'nogit\0' ;;
  esac
fi
"#
    ));
    script
}

/// Why the producer reports its own status in the stream: a pipeline hides it,
/// so a `find` stopped by `timeout` or failing on a permission error would
/// otherwise look like a complete index.
const STATUS_RECORD: &str = r#"printf '/status\0%s\0' "$?""#;

/// `$1` directory (empty: the login directory), `$2` `1` to trust the repository,
/// `$3` seconds `find` may run (empty: unbounded).
///
/// Tokens: `ok`, physical path, login directory, one of `nogit`, `giterr message` or
/// `git top`, then a stream: `/cached … /others … /end` for git, else
/// `/find … /end`, each stream closing with `/status code`. Why `/`-prefixed markers: git and `find` print relative
/// paths, so no path can equal a marker.
pub(crate) fn index_script() -> String {
    let cap = INDEX_STREAM_BYTE_CAP;
    let mut script = String::new();
    script.push_str(ENTER_DIRECTORY);
    script.push_str(FIND_REPOSITORY);
    script.push_str(GIT_TOP);
    script.push_str(&format!(
        r#"
if [ "$gitstate" = git ]; then
  repo=$top
  printf 'git\0%s\0' "$top"
  printf '/cached\0'
  {{ g ls-files -z --stage --cached; {STATUS_RECORD}; }} | head -c {cap}
  printf '\0/others\0'
  {{ g ls-files -z --others --exclude-standard; {STATUS_RECORD}; }} | head -c {cap}
  printf '\0/end\0'
  exit 0
elif [ "$gitstate" = giterr ]; then
  printf 'giterr\0%s\0' "$gitmsg"
else
  printf 'nogit\0'
fi
# Why not walk these: `/` and the kernel's trees hold millions of paths, and
# `find` keeps running inside the environment after the host gave up.
case "$cwd" in
  /|/proc|/proc/*|/sys|/sys/*|/dev|/dev/*)
    printf '/find\0\0/trunc\0/end\0'
    exit 0 ;;
esac
printf '/find\0'
if [ -n "$3" ] && command -v timeout >/dev/null 2>&1; then
  {{ timeout "$3" find . -name .git -prune -o -type f -exec printf '%s\0' {{}} +; {STATUS_RECORD}; }} | head -c {cap}
else
  {{ find . -name .git -prune -o -type f -exec printf '%s\0' {{}} +; {STATUS_RECORD}; }} | head -c {cap}
fi
printf '\0/end\0'
"#
    ));
    script
}

/// `$1` file, `$2` the revision the caller already holds (may be empty).
///
/// Tokens: `enoent`, `notfile`, `eacces` or `toolarge`; else `unchanged rev`
/// or `content rev` followed by the file bytes to the end of the output.
/// Why check size before content: an oversized file is rejected without
/// transferring it, over a possibly slow ssh link.
pub(crate) fn read_script() -> String {
    let cap = READ_SCRIPT_BYTE_CAP;
    let limit = crate::files::MAX_TEXT_BYTES;
    format!(
        r#"
printf 'HERDR-OFFHOST-1\0'
if [ ! -e "$1" ]; then printf 'enoent\0'; exit 0; fi
if [ ! -f "$1" ]; then printf 'notfile\0'; exit 0; fi
if [ ! -r "$1" ]; then printf 'eacces\0'; exit 0; fi
size=$(wc -c < "$1" | tr -d ' ')
if [ "$size" -gt {limit} ]; then printf 'toolarge\0'; exit 0; fi
set -- "$1" "$2" $(cksum < "$1")
rev="cksum:$3:$4"
if [ "$2" = "$rev" ]; then printf 'unchanged\0%s\0' "$rev"; exit 0; fi
printf 'content\0%s\0' "$rev"
head -c {cap} "$1"
"#
    )
}

/// `$1` file, `$2` the revision the new text, read from stdin, replaces.
///
/// Tokens: `enoent`, `notfile` or `eacces`; `conflict rev` when the file no
/// longer has `$2`; else `ok rev` with the revision after the write.
/// `$3` is the text's length in bytes; `short` when fewer arrived, and the
/// file is left as it was.
/// Why written in place: an editor's save keeps the file's mode, owner and
/// links, which a rename over the file would drop. Why staged first: writing
/// straight from the connection empties the file at once, so a connection
/// cut mid-save would leave it empty or cut. Why the revision is checked
/// again after staging: the file may change while a slow connection
/// delivers the text. Why `set -C` without `mktemp`: the fallback name is
/// guessable, and a link planted there must not be written through. Why every early exit reads
/// stdin: a writer refused before reading would see a broken pipe and report
/// the refusal as a transport failure.
pub(crate) fn write_script() -> String {
    r#"
printf 'HERDR-OFFHOST-1\0'
if [ ! -e "$1" ]; then cat > /dev/null; printf 'enoent\0'; exit 0; fi
if [ ! -f "$1" ]; then cat > /dev/null; printf 'notfile\0'; exit 0; fi
if [ ! -w "$1" ]; then cat > /dev/null; printf 'eacces\0'; exit 0; fi
set -- "$1" "$2" "$3" $(cksum < "$1")
if [ "$2" != "cksum:$4:$5" ]; then
  cat > /dev/null
  printf 'conflict\0cksum:%s:%s\0' "$4" "$5"
  exit 0
fi
staged=$(mktemp "${TMPDIR:-/tmp}/herdr-write.XXXXXX" 2>/dev/null) || {
  staged="${TMPDIR:-/tmp}/herdr-write.$$"
  (set -C; umask 077; : > "$staged") 2>/dev/null ||
    { cat > /dev/null; printf 'eacces\0'; exit 0; }
}
cat > "$staged" || { rm -f "$staged"; cat > /dev/null; printf 'eacces\0'; exit 0; }
if [ "$(wc -c < "$staged" | tr -d ' ')" != "$3" ]; then
  rm -f "$staged"
  printf 'short\0'
  exit 0
fi
set -- "$1" "$2" "$3" $(cksum < "$1")
if [ "$2" != "cksum:$4:$5" ]; then
  rm -f "$staged"
  printf 'conflict\0cksum:%s:%s\0' "$4" "$5"
  exit 0
fi
cat "$staged" > "$1" || { rm -f "$staged"; printf 'eacces\0'; exit 0; }
rm -f "$staged"
set -- "$1" $(cksum < "$1")
printf 'ok\0cksum:%s:%s\0' "$2" "$3"
"#
    .to_owned()
}

/// `$1` file, `$2` byte cap. The same tokens as `read_script`, except that a
/// large file is not refused: only its first `$2` bytes follow `content -`.
pub(crate) fn read_prefix_script() -> String {
    r#"
printf 'HERDR-OFFHOST-1\0'
if [ ! -e "$1" ]; then printf 'enoent\0'; exit 0; fi
if [ ! -f "$1" ]; then printf 'notfile\0'; exit 0; fi
if [ ! -r "$1" ]; then printf 'eacces\0'; exit 0; fi
printf 'content\0-\0'
head -c "$2" "$1"
"#
    .to_owned()
}

/// Entries `stat_script` counts before it stops, like the host `files.stat`.
pub(crate) const STAT_CHILDREN_LIMIT: u64 = crate::files::CHILDREN_LIMIT;

/// `$1` absolute path. Tokens: `enoent`; else `ok`, kind letter (`l` `d` `f`
/// `o`), the `ls -ldn` line, mtime seconds, link target, entry count, `1` when
/// counting stopped at the limit. Empty tokens are facts the environment could
/// not give.
/// Why `ls -ldn` and not `stat -c`: BusyBox and BSD lack GNU `stat` formats,
/// while every `ls` prints the mode and numeric owner the same way.
/// Why `stat` still runs for mtime: `ls` dates have no year or no time.
/// Why `ls -f | head` for the count: unsorted and cut short, it stops near the
/// limit in a huge directory where a glob would read and sort every name.
/// BusyBox has no `-f`, so it counts with a glob there. A name holding a
/// newline counts twice with `ls`.
pub(crate) fn stat_script() -> String {
    let limit = STAT_CHILDREN_LIMIT;
    // `.`, `..` and `.git` may come first, and one more line proves the limit.
    let cap = STAT_CHILDREN_LIMIT + 4;
    format!(
        r#"
printf 'HERDR-OFFHOST-1\0'
if [ ! -e "$1" ] && [ ! -L "$1" ]; then
  parent=${{1%/*}}
  if [ -d "${{parent:-/}}" ] && [ ! -x "${{parent:-/}}" ]; then printf 'eacces\0'; else printf 'enoent\0'; fi
  exit 0
fi
if [ -L "$1" ]; then kind=l; elif [ -d "$1" ]; then kind=d; elif [ -f "$1" ]; then kind=f; else kind=o; fi
n=; full=
if [ -d "$1" ] && [ -r "$1" ]; then
  # Decided first: `head` ends `ls -f` with SIGPIPE, which must not run the fallback.
  if ls -fd / >/dev/null 2>&1; then
    n=$(ls -f "$1" 2>/dev/null | head -n {cap} | grep -F -v -x -e . -e .. -e .git | wc -l | tr -d ' ')
  else
    # BusyBox `ls` stats every name and lists nothing in a folder it cannot
    # search, while a glob only reads names. A pattern left unexpanded is
    # itself, so only that case needs the existence check.
    n=0
    for f in "$1"/.[!.]* "$1"/..?* "$1"/*; do
      case "$f" in "$1/.[!.]*"|"$1/..?*"|"$1/*") [ -e "$f" ] || [ -L "$f" ] || continue ;; esac
      case "${{f##*/}}" in .git) continue ;; esac
      n=$((n + 1))
      [ "$n" -gt {limit} ] && break
    done
  fi
  if [ "$n" -gt {limit} ]; then n={limit}; full=1; fi
fi
line=$(LC_ALL=C ls -ldn "$1" 2>/dev/null)
m=$(stat -c %Y "$1" 2>/dev/null) || m=$(stat -f %m "$1" 2>/dev/null) || m=
case "$m" in ''|*[!0-9]*) m= ;; esac
t=
if [ "$kind" = l ]; then t=$(readlink "$1" 2>/dev/null) || t=; fi
printf 'ok\0%s\0%s\0%s\0%s\0%s\0%s\0' "$kind" "$line" "$m" "$t" "$n" "$full"
"#
    )
}
