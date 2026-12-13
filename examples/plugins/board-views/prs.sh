# Prints the list view. A real plugin would ask GitHub here.
cat <<JSON
{"schema": 1, "kind": "list", "items": [
  {"id": "158", "label": "#158 GPUI layouts", "detail": "issue/157-gpui-layout", "badge": "CI ok", "tone": "ok"},
  {"id": "159", "label": "#159 plugin views", "detail": "feature/views", "badge": "review", "tone": "warn"},
  {"id": "160", "label": "#160 docs", "detail": "docs/layouts", "badge": "failed", "tone": "bad"},
  {"id": "161", "label": "#161 old draft", "tone": "dim"}
]}
JSON
