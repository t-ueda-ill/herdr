# Sorts the agents and the tasks sent to them into the columns of a board.
# An agent working on a task shows as that task's card; finished tasks show
# the last ten. Waiting and Stalled hold only tasks, so they show only while
# there are some.
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
tasks=$("$herdr" task list) || exit 1
spaces=$("$herdr" workspace list) || exit 1
jq -n --argjson a "$agents" --argjson t "$tasks" --argjson s "$spaces" \
  --argjson now "$(date +%s)000" '
  ($s.result.workspaces | map({(.workspace_id): .label}) | add // {}) as $space
  | ($a.result.agents | map({(.pane_id): .}) | add // {}) as $by_pane
  # Why only these: a task in them is what its agent does now. A queued
  # task is not sent yet and a stalled one was never taken, so the agent
  # keeps its own card for what it really does.
  | ["submitted", "running", "needs_input"] as $current
  | ($t.result.tasks | map(select(.state as $state | $current | index($state)))) as $active
  | ($active | map(.pane_id // empty)) as $busy
  | def ago($ms): (($now - $ms) / 60000 | floor) as $m
      | if $m < 1 then "now" elif $m < 60 then "\($m)m" else "\($m / 60 | floor)h" end;
    def agent_card: {
      id: .pane_id,
      # Why the fallbacks: an agent that exited can keep its pane with no
      # agent name, and one card without a label fails the whole board.
      label: (.display_agent // .agent // .name // "agent"),
      badges: [{text: ($space[.workspace_id] // .workspace_id)}],
      detail: ((.foreground_cwd // .cwd // "") | sub("^\(env.HOME)"; "~"))
    };
    def task_card: {
      id: .task_id,
      label: (.text | split("\n")[0]),
      badges: [{text: ($space[$by_pane[.pane_id // ""].workspace_id // ""] // .target)}],
      footer: "\(.target) · \(ago(.finished_at_ms // .submitted_at_ms // .created_at_ms))",
      tone: ({needs_input: "bad", running: "warn", stalled: "bad", completed: "ok"}[.state] // "dim")
    }
      + (if .reason then {detail: .reason} else {} end);
    def agents($state): [$a.result.agents[]
      | select(.agent_status == $state and ((.pane_id as $p | $busy | index($p)) | not))
      | agent_card];
    def tasks($states): [$t.result.tasks[] | select(.state as $s | $states | index($s)) | task_card];
    def col($id; $title; $tone; $items): {id: $id, title: $title, tone: $tone, items: $items};
  tasks(["queued", "submitted"]) as $waiting
  | tasks(["stalled", "lost"]) as $stalled
  | {schema: 1, kind: "board", columns: [
    col("needs"; "Needs you"; "bad"; agents("blocked") + tasks(["needs_input"])),
    col("done"; "Answered"; "ok"; agents("done")),
    (if ($waiting | length) > 0 then col("queued"; "Waiting"; "dim"; $waiting) else empty end),
    col("running"; "Running"; "warn"; agents("working") + tasks(["running"])),
    # Why also while tasks wait: dropping one on Stalled cancels it.
    (if ($waiting + $stalled | length) > 0 then col("stalled"; "Stalled"; "bad"; $stalled) else empty end),
    (col("finished"; "Finished"; "dim";
      agents("idle") + ([$t.result.tasks[] | select(.state == "completed")]
        | sort_by(-(.finished_at_ms // 0)) | .[:10] | map(task_card)))
      + {empty: "nothing finished yet"})
  ]}'
