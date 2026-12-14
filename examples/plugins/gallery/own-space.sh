# Moves the agent's pane to a space of its own.
pane=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r '.id | sub("^need:"; "")')
exec "${HERDR_BIN_PATH:-herdr}" pane move --new-workspace "$pane"
