# Runs when an item of the list view is clicked.
"${HERDR_BIN_PATH:-herdr}" notification show "$HERDR_PLUGIN_VIEW_ID" --body "$HERDR_PLUGIN_VIEW_ITEM_JSON"
