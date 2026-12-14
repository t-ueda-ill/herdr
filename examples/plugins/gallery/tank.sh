# Draws every agent as a fish in a tank: red waits for you, amber works,
# green is done, grey is idle. Two frames make them swim; click a fish to
# focus its agent. A terminal shows the text of each frame instead, where a
# mark before each fish tells its status.
herdr="${HERDR_BIN_PATH:-herdr}"
agents=$("$herdr" agent list) || exit 1
jq -n --argjson a "$agents" '
  {blocked: "#e06c75", working: "#e5c07b", done: "#98c379", idle: "#7f848e"} as $fill
  | {blocked: "!", working: "~", done: "✓", idle: "z"} as $mark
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
    # The same tank in text for a terminal: 100 columns by 10 rows, each
    # fish where the picture puts it, led by a mark for its status.
    def text($dx; $bubble):
      [range(0; 10) as $row
       | [range(0; $n) as $i | place($i) as $p
          | select((($p.y + 20) / 20 | floor) == $row)
          | {col: (($p.x / 10 | floor) + ($dx / 8 | floor)),
             fish: "\($mark[$fish[$i].agent_status] // "z")><(((°> \($fish[$i].agent | .[:6])"}]
         as $here
       | reduce $here[] as $f (" " * 100;
           .[0:$f.col] + $f.fish + .[($f.col + ($f.fish | length)):])
       | if $row == (8 - $bubble) then .[0:96] + "o" + .[97:] else . end
       | .[0:100]]
      + ["~" * 100]
      | join("\n");
  {schema: 1, kind: "image", fit: "fill", frame_ms: 700,
   frames: [{svg: frame(0; 0), text: text(0; 0)}, {svg: frame(8; 16), text: text(8; 2)}],
   hotspots: [range(0; $n) as $i | place($i) as $p | {
     id: $fish[$i].pane_id,
     label: "\($fish[$i].agent) · \($fish[$i].agent_status)",
     x: (($p.x - 14) / 1000),
     y: ($p.y / 200),
     w: 0.1, h: 0.3
   }]}'
