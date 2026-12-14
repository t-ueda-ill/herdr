# Opens the clicked pull request in the browser. Why by its URL: the rows
# can come from another repository than the one the focused pane is in now.
url=$(printf '%s' "$HERDR_PLUGIN_VIEW_ITEM_JSON" | jq -r .id)
exec gh pr view "$url" --web
