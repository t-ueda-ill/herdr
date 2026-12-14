# The open pull requests of the focused pane's repository, from `gh`.
herdr="${HERDR_BIN_PATH:-herdr}"
say() { jq -n --arg text "$1" '{schema: 1, kind: "markdown", text: $text}'; }
command -v gh >/dev/null 2>&1 || { say "Install \`gh\` to list pull requests."; exit 0; }
[ -n "$HERDR_PANE_ID" ] || { say "No pane has focus."; exit 0; }
dir=$("$herdr" pane get "$HERDR_PANE_ID" | jq -r '.result.pane.foreground_cwd // .result.pane.cwd // empty')
prs=$(cd "$dir" 2>/dev/null && gh pr list --limit 20 --json number,title,url,headRefName,isDraft,reviewDecision,statusCheckRollup 2>/dev/null) \
  || { say "\`$dir\` has no GitHub repository \`gh\` can read."; exit 0; }
jq -n --argjson p "$prs" --arg dir "$dir" '
  def checks: [.statusCheckRollup[]? | .conclusion // .state] as $c
    | if ($c | any(. == "FAILURE" or . == "ERROR")) then {text: "failed", tone: "bad"}
      elif ($c | any(. == null or . == "PENDING" or . == "IN_PROGRESS" or . == "QUEUED")) then {text: "running", tone: "warn"}
      elif ($c | length) > 0 then {text: "checks ok", tone: "ok"}
      else empty end;
  if ($p | length) == 0 then {schema: 1, kind: "markdown", text: "No open pull requests."}
  else {schema: 1, kind: "list", items: [$p[] | {
    id: .url,
    label: "#\(.number) \(.title)",
    detail: .headRefName,
    tone: (if .isDraft then "dim" else null end),
    badges: ([checks] + (if .reviewDecision == "APPROVED" then [{text: "approved", tone: "ok"}]
      elif .reviewDecision == "CHANGES_REQUESTED" then [{text: "changes", tone: "bad"}] else [] end))
  } | with_entries(select(.value != null))]} end'
