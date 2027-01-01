# Run as `sh -c SCRIPT sh <days> [session id...]`, where the ids are read
# however old they are. POSIX sh and BusyBox only: no jq, no Python.
# Prints one record per line, `<tag> <value>`; Rust decodes the JSON pieces.
# Why C: awk counts bytes then, and a file in any encoding can be cut anywhere.
LC_ALL=C
export LC_ALL
days=$1
shift
n=$#
while [ "$n" -gt 0 ]; do
  id=$1
  shift
  set -- "$@" -o -name "*$id.jsonl"
  n=$((n - 1))
done
# A big answer of a tool can fill the end of a record; what is missing then is
# looked for further up. The reader tells with status 8 that it misses something.
# Why only for some files: each takes up to 0.1 s, and the whole read has 8 s.
looked_up=0
read_end() {
  told=$(tail -c 65536 "$1" 2>/dev/null | "$2" "$3")
  status=$?
  if [ "$status" -eq 8 ] && [ "$looked_up" -lt 20 ]; then
    looked_up=$((looked_up + 1))
    told=$(tail -c 4194304 "$1" 2>/dev/null | "$2" "$3")
    status=$?
  fi
  printf '%s\n' "$told"
  return "$status"
}
limited() {
  if command -v timeout >/dev/null 2>&1; then timeout 4 "$@"; else "$@"; fi
}
# Why these too: a shell that is not a login shell has the short PATH only.
claude_bin=$(command -v claude 2>/dev/null)
for c in "$HOME/.local/bin/claude" "$HOME/.claude/local/claude" /usr/local/bin/claude \
  /opt/homebrew/bin/claude "$HOME/.npm-global/bin/claude" "$HOME/.volta/bin/claude" \
  "$HOME/.bun/bin/claude" "$HOME"/.nvm/versions/node/*/bin/claude; do
  [ -z "$claude_bin" ] && [ -x "$c" ] && claude_bin=$c
done
claude_end() {
  awk -v dir="$1" '
    function field(re) { return match($0, re) ? substr($0, RSTART, RLENGTH) : "" }
    /^[{]"type":"ai-title"/ { title = $0; next }
    /^[{]"type":"custom-title"/ { custom = $0; next }
    /^[{]"type":"last-prompt"/ { prompt = $0; next }
    /^[{]"type":"pr-link"/ { pr = $0; next }
    /^[{]"type":"bridge-session"/ { web = $0; next }
    /"type":"(user|assistant)"/ && /"uuid":/ && !/"isSidechain":true/ {
      # Why with their neighbours: the input of a tool can have both names.
      v = field("\"uuid\":\"[^\"]*\",\"timestamp\":\"[0-9][^\"]*\"")
      if (v == "") v = field("\"timestamp\":\"[0-9][^\"]*\"")
      if (v != "") at = v
      v = field("\"cwd\":\"([^\"\\\\]|\\\\.)*\",\"sessionId\":")
      if (v == "") v = field("\"cwd\":\"([^\"\\\\]|\\\\.)*\"")
      sub(/,"sessionId":$/, "", v)
      if (v != "") cwd = v
      v = field("\"gitBranch\":\"[^\"]*\""); if (v != "") branch = v
      v = field("\"entrypoint\":\"[^\"]*\""); if (v != "") entry = v
      if (/"isMeta":true/ || /"content":"<(command-name|command-message|local-command)/) next
      if (/"role":"assistant"/) {
        if (/"isApiErrorMessage":true/) turn = "error"
        else if (/"stop_reason":"tool_use"/) turn = "tool"
        else turn = "answered"
      } else if (/"text":"\[Request interrupted by user/) turn = "interrupted"
      else turn = "asked"
    }
    END {
      if (title != "") print "title " substr(title, 1, 600)
      if (custom != "") print "custom-title " substr(custom, 1, 600)
      if (prompt != "") print "prompt " substr(prompt, 1, 900)
      if (pr != "") print "pr " substr(pr, 1, 600)
      if (web != "") print "web " substr(web, 1, 400)
      print "turn " turn " " at "," cwd "," branch "," entry
      # Claude names the folder of a record after where the session started,
      # and resumes it from there only.
      gsub(/^"cwd":"|"$/, "", cwd)
      gsub(/[^A-Za-z0-9]/, "-", cwd)
      if (entry !~ /"sdk/ && (at == "" || title custom prompt == "")) exit 8
      if (cwd != dir) exit 9
    }'
}
# Why started by default: a turn with much output pushes its start out of the
# part that is read, and its end always comes last.
codex_end() {
  awk '
    BEGIN { turn = "asked" }
    match($0, /^[{]"timestamp":"[^"]*"/) { at = substr($0, 2, RLENGTH - 1) }
    /"type":"event_msg","payload":[{]"type":"task_started"/ { turn = "asked" }
    /"type":"event_msg","payload":[{]"type":"error"/ { turn = "error" }
    /"type":"event_msg","payload":[{]"type":"task_complete"/ { if (turn != "error") turn = "answered" }
    /"type":"event_msg","payload":[{]"type":"turn_aborted"/ { turn = "interrupted" }
    END { print "turn " turn " " at; if (at == "") exit 8 }'
}
# Leaves out what Ask AI started: it only asks about a screen that is gone, and
# one about a protected host must not show here.
without_assists() {
  awk '{
    assist = 0
    for (i = 0; i < 20 && (getline line < $0) > 0; i++)
      if (line ~ /"content":"Read [^"]*\/herdr-assist-[^"]*It holds what the herdr pane /) assist = 1
    close($0)
    if (!assist) print
  }'
}
claude_dir=${CLAUDE_CONFIG_DIR:-$HOME/.claude}
if [ -d "$claude_dir/projects" ]; then
  if [ -n "$claude_bin" ]; then
    agents=$(PATH="${claude_bin%/*}:$PATH" limited "$claude_bin" agents --json --all </dev/null 2>/dev/null | tr -d '\r\n')
    case $agents in "["*) printf 'claude-agents %s\n' "$agents" ;; esac
  fi
  # Why the slash at the end: the folder can be a link.
  find "$claude_dir/projects/" -name '*.jsonl' \( -mtime "-$days" "$@" \) ! -path '*/subagents/*' 2>/dev/null |
  without_assists |
  while IFS= read -r f; do
    printf 'claude-file %s\n' "$f"
    dir=${f%/*}
    read_end "$f" claude_end "${dir##*/}" ||
      head -c 65536 "$f" 2>/dev/null | awk '
      match($0, /"cwd":"([^"\\]|\\.)*"/) { print "start " substr($0, RSTART, RLENGTH); exit }'
  done
fi
codex_dir=${CODEX_HOME:-$HOME/.codex}
if [ -d "$codex_dir/sessions" ]; then
  # Small images have no `ps`. The server that editors and plugins start has no
  # session of a person.
  (ps -A -o args 2>/dev/null || ps -o args 2>/dev/null ||
    for c in /proc/[0-9]*/cmdline; do tr '\0' ' ' <"$c"; echo; done 2>/dev/null) |
    awk '$1 ~ /^(.*\/)?codex$/ && !/ app-server/ { found = 1 } END { if (found) print "codex-running" }'
  find "$codex_dir/sessions/" -name 'rollout-*.jsonl' \( -mtime "-$days" "$@" \) 2>/dev/null |
  while IFS= read -r f; do
    # Why only these: plugins and reviews start sessions of their own, and
    # nobody goes back to those.
    meta=$(head -n 1 "$f" 2>/dev/null)
    case $meta in *'"originator":"codex-tui"'*|*'"originator":"codex_cli'*) ;; *) continue ;; esac
    case $meta in *'"source":{'*) continue ;; esac
    printf 'codex-file %s\n' "$f"
    printf '%s\n' "$meta" | awk '
      function field(re) { return match($0, re) ? substr($0, RSTART, RLENGTH) : "" }
      { print "meta " field("\"id\":\"[^\"]*\"") "," field("\"cwd\":\"([^\"\\\\]|\\\\.)*\"") "," field("\"branch\":\"[^\"]*\"") }'
    read_end "$f" codex_end
  done
  since=$(( $(date +%s) - days * 86400 ))
  # Why the first words however old: they tell what Ask AI started.
  [ -f "$codex_dir/history.jsonl" ] && awk -v since="$since" -v asked="$*" '
    match($0, /"session_id":"[^"]*"/) {
      id = substr($0, RSTART + 14, RLENGTH - 15)
      if (!(id in first)) first[id] = substr($0, 1, 600)
      last[id] = substr($0, 1, 900)
      if (match($0, /"ts":[0-9]+/)) at[id] = substr($0, RSTART + 5, RLENGTH - 5) + 0
    }
    END { for (id in last) if (at[id] >= since || index(asked, id ".jsonl")) { print "codex-first " first[id]; print "codex-last " last[id] } }' \
    "$codex_dir/history.jsonl" 2>/dev/null
  [ -f "$codex_dir/session_index.jsonl" ] && tail -n 300 "$codex_dir/session_index.jsonl" | sed 's/^/codex-name /'
fi
echo end
