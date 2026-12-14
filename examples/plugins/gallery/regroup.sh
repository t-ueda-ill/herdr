# Moves a dragged agent into the space it was dropped on, as a new split of
# that space's shown tab. A drop beside another agent means that agent's space.
herdr="${HERDR_BIN_PATH:-herdr}"
pane=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r '.id | sub("^need:"; "")')
target=$(printf '%s' "$HERDR_PLUGIN_VIEW_MOVE_JSON" | jq -r '.parent_id // (.before_id | sub("^need:"; "") | sub(":.*$"; ""))')
tab=$("$herdr" workspace list | jq -r --arg w "$target" '.result.workspaces[] | select(.workspace_id == $w) | .active_tab_id')
[ -n "$tab" ] || exit 1
exec "$herdr" pane move --tab "$tab" --split right "$pane"
