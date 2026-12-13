# Focuses the agent whose row was clicked.
pane=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r .id)
exec "${HERDR_BIN_PATH:-herdr}" agent focus "$pane"
