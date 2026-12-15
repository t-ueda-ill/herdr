# Runs when a card is dropped on another column. Only a waiting task, one
# herdr has not sent yet, dropped on Stalled does something: it cancels the
# task, since herdr cancels nothing it already sent. Every other drop is
# left to the next refresh, which puts the card back where its state says.
herdr="${HERDR_BIN_PATH:-herdr}"
item=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r .id)
column=$(printf '%s' "$HERDR_PLUGIN_VIEW_MOVE_JSON" | jq -r '.parent_id // ""')
case "$item:$column" in
  t_*:stalled) ;;
  *) exit 0 ;;
esac
state=$("$herdr" task list | jq -r --arg id "$item" '.result.tasks[] | select(.task_id == $id) | .state')
[ "$state" = queued ] || exit 0
exec "$herdr" task cancel "$item"
