# Draws every agent as a fish in a tank: red waits for you, amber works,
# green is done, grey is idle. Two frames make them swim; click a fish to
# focus its agent.
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
jq -n --argjson a "$agents" '
  {blocked: "#e06c75", working: "#e5c07b", done: "#98c379", idle: "#7f848e"} as $fill
  | ($a.result.agents | .[:12]) as $fish
  | ($fish | length) as $n
  | def place($i): {x: (40 + ($i % 6) * 160), y: (22 + (($i / 6) | floor) * 80)};
    def fish($i; $dx; $f): place($i) as $p
    | "<g transform=\"translate(\($p.x + $dx) \($p.y))\">"
      + "<ellipse cx=\"40\" cy=\"20\" rx=\"34\" ry=\"16\" fill=\"\($fill[$f.agent_status] // "#7f848e")\"/>"
      + "<polygon points=\"6,20 -14,6 -14,34\" fill=\"\($fill[$f.agent_status] // "#7f848e")\"/>"
      + "<circle cx=\"60\" cy=\"15\" r=\"4\" fill=\"#1b2b34\"/>"
      + "<text x=\"40\" y=\"52\" font-size=\"12\" text-anchor=\"middle\" fill=\"#d8e6ec\">\($f.agent)</text></g>";
    def frame($dx; $bubble):
      "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1000 200\" preserveAspectRatio=\"none\">"
      + "<rect width=\"1000\" height=\"200\" fill=\"#123047\"/>"
      + "<rect y=\"182\" width=\"1000\" height=\"18\" fill=\"#3b3424\"/>"
      + "<path d=\"M14 182 q10 -40 0 -80 M984 182 q-12 -50 4 -100\" stroke=\"#3f7d52\" stroke-width=\"6\" fill=\"none\"/>"
      + "<circle cx=\"960\" cy=\"\(150 - $bubble)\" r=\"5\" fill=\"none\" stroke=\"#9fd3e6\"/>"
      + "<circle cx=\"970\" cy=\"\(120 - $bubble)\" r=\"3\" fill=\"none\" stroke=\"#9fd3e6\"/>"
      + ([range(0; $n) as $i | fish($i; $dx; $fish[$i])] | join(""))
      + "</svg>";
  {schema: 1, kind: "image", fit: "fill", frame_ms: 700,
   frames: [{svg: frame(0; 0)}, {svg: frame(8; 16)}],
   hotspots: [range(0; $n) as $i | place($i) as $p | {
     id: $fish[$i].pane_id,
     label: "\($fish[$i].agent) · \($fish[$i].agent_status)",
     x: (($p.x - 14) / 1000),
     y: ($p.y / 200),
     w: 0.1, h: 0.3
   }]}'
