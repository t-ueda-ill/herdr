# Focuses the agent whose row or fish was clicked. A row under "Needs you"
# carries its pane id after `need:`.
pane=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r '.id | sub("^need:"; "")')
exec "${HERDR_BIN_PATH:-herdr}" agent focus "$pane"
