# Focuses the agent of the clicked row or card: a pane id, or a task's pane.
herdr="${HERDR_BIN_PATH:-herdr}"
id=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r .id)
case "$id" in
  t_*) pane=$("$herdr" task list | jq -r --arg id "$id" '.result.tasks[] | select(.task_id == $id) | .pane_id // empty') ;;
  *) pane=$id ;;
esac
[ -n "$pane" ] || exit 0
exec "$herdr" agent focus "$pane"
