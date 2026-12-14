# Shows the last commits of the focused pane's folder as markdown.
herdr="${HERDR_BIN_PATH:-herdr}"
say() { jq -n --arg text "$1" '{schema: 1, kind: "markdown", text: $text}'; }
[ -n "$HERDR_PANE_ID" ] || { say "No pane has focus."; exit 0; }
pane=$("$herdr" pane get "$HERDR_PANE_ID") || exit 1
dir=$(printf '%s' "$pane" | jq -r '.result.pane.foreground_cwd // .result.pane.cwd // empty')
where=$(printf '%s' "$pane" | jq -r '.result.pane.location.kind // "host"')
if [ "$where" != "host" ]; then
  say "The focused pane runs off this machine; its commits are not read here."
  exit 0
fi
branch=$(git -C "$dir" branch --show-current 2>/dev/null) || { say "\`$dir\` is not in a Git repository."; exit 0; }
log=$(git -C "$dir" log -8 --format='- `%h` %s — %cr' 2>/dev/null)
say "$(printf '### %s\n\n%s\n' "${branch:-detached}" "$log")"
