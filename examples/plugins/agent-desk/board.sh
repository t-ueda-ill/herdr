# Lists the agents in one state, as one column of the agent board. The
# first argument is the state: blocked, done, working or idle.
state="$1"
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
spaces=$("$herdr" workspace list) || exit 1
tabs=$("$herdr" tab list) || exit 1
jq -n --arg state "$state" --argjson a "$agents" --argjson s "$spaces" --argjson t "$tabs" '
  ($s.result.workspaces | map({(.workspace_id): .label}) | add // {}) as $space
  | ($t.result.tabs | map({(.tab_id): .label}) | add // {}) as $tab
  | {blocked: "bad", working: "warn", done: "ok", idle: "dim"} as $tone
  | [$a.result.agents[] | select(.agent_status == $state)] as $rows
  | if ($rows | length) == 0 then
      {schema: 1, kind: "markdown", text: "—"}
    else {schema: 1, kind: "list", items: (
      $rows
      | sort_by($space[.workspace_id] // .workspace_id)
      | map({
          id: .pane_id,
          label: "\($space[.workspace_id] // .workspace_id) · \(.agent)",
          detail: "tab \($tab[.tab_id] // .tab_id) · \((.foreground_cwd // .cwd // "") | sub("^\(env.HOME)"; "~"))",
          badge: .agent_status,
          tone: ($tone[.agent_status] // "dim")
        })
    )} end'
