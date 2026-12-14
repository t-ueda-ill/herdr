# The agents as a tree: the ones waiting for you first, then each space with
# its agents, most urgent first. Drag an agent onto a space to move it there.
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
spaces=$("$herdr" workspace list) || exit 1
jq -n --argjson a "$agents" --argjson s "$spaces" '
  {blocked: 0, working: 1, done: 2, idle: 3} as $rank
  | {blocked: "bad", working: "warn", done: "ok", idle: "dim"} as $tone
  | ["#e06c75", "#e5c07b", "#98c379", "#56b6c2", "#61afef", "#c678dd"] as $colors
  | ($a.result.agents | sort_by($rank[.agent_status] // 4)) as $agents
  | def row: {
      id: .pane_id,
      label: .agent,
      detail: ((.foreground_cwd // .cwd // "") | sub("^\(env.HOME)"; "~")),
      badges: [{text: .agent_status, tone: ($tone[.agent_status] // "dim")}]
    };
  {schema: 1, kind: "tree", items: (
    [$agents[] | select(.agent_status == "blocked") | row
      | .id = "need:\(.id)" | .section = "Needs you"]
    + [$s.result.workspaces | to_entries[] | .key as $i | .value as $w
      | [$agents[] | select(.workspace_id == $w.workspace_id) | row] as $rows
      | {
          id: $w.workspace_id,
          label: $w.label,
          section: "Spaces",
          color: $colors[$i % ($colors | length)],
          badges: (if ($rows | length) > 0 then [{text: "\($rows | length)", tone: "dim"}] else [] end),
          collapsed: (($rows | length) == 0),
          children: $rows
        }]
  )}'
