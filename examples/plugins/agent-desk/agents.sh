# Lists every agent, most urgent first, as a list view.
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
spaces=$("$herdr" workspace list) || exit 1
jq -n --argjson a "$agents" --argjson s "$spaces" '
  ($s.result.workspaces | map({(.workspace_id): .label}) | add // {}) as $label
  | {blocked: 0, working: 1, done: 2, idle: 3} as $rank
  | {blocked: "bad", working: "warn", done: "ok", idle: "dim"} as $tone
  | if ($a.result.agents | length) == 0 then
      {schema: 1, kind: "markdown", text: "No agents are running."}
    else {schema: 1, kind: "list", items: (
      $a.result.agents
      | sort_by($rank[.agent_status] // 4)
      | map({
          id: .pane_id,
          label: "\(.agent) · \($label[.workspace_id] // .workspace_id)",
          detail: ((.foreground_cwd // .cwd // "") | sub("^\(env.HOME)"; "~")),
          badge: .agent_status,
          tone: ($tone[.agent_status] // "dim")
        })
    )} end'
