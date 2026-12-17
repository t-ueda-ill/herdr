//! A window layout as plain data: the tree of rows, columns, stacks and
//! slots, the look of each node, and the rules a layout must keep. Drawing
//! reads these values and never changes them.

/// One whole window.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// The name the palette shows; the file name when there is none.
    pub title: Option<String>,
    /// Colours this layout gives the window, over the theme's.
    pub colors: Vec<(Token, u32)>,
    pub root: Node,
    /// Panels drawn over the window while open.
    pub overlays: Vec<Overlay>,
    /// Keys this layout adds, each running one command.
    pub keys: Vec<KeyBinding>,
    /// Keys pressed after the prefix key, in the terminal client only.
    pub prefix_keys: Vec<KeyBinding>,
    pub fonts: Fonts,
    pub window: WindowLook,
}

/// A panel over the window, opened and closed by a command.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub id: String,
    pub title: Option<String>,
    /// Percent of the window, 1 to 100.
    pub width: f32,
    pub height: f32,
    pub root: Node,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyBinding {
    /// As GPUI writes it, such as `alt-g` or `ctrl-shift-1`.
    pub keys: String,
    pub command: Command,
}

/// What a layout key or a plugin button asks the window to do. Why only
/// these: each changes what is drawn and nothing else, so a plugin's output
/// can name one without running anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Draws the layout of this name.
    Layout(String),
    NextLayout,
    /// Opens the overlay, or closes it when open.
    Overlay(String),
    /// Shows a stack's child.
    Stack {
        stack: String,
        child: String,
    },
    /// Folds a collapsible stack to its tabs, or opens it.
    Collapse(String),
}

impl Command {
    pub fn parse(text: &str) -> Result<Command, String> {
        let (verb, rest) = text
            .split_once(':')
            .ok_or_else(|| format!("command `{text}` is not <verb>:<target>"))?;
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(format!("command `{text}` names nothing"));
        }
        match verb.trim() {
            "layout" if rest == "next" => Ok(Command::NextLayout),
            "layout" => Ok(Command::Layout(rest.to_string())),
            "overlay" => Ok(Command::Overlay(rest.to_string())),
            "collapse" => Ok(Command::Collapse(rest.to_string())),
            "stack" => match rest.split_once('/') {
                Some((stack, child)) if !stack.is_empty() && !child.is_empty() => {
                    Ok(Command::Stack {
                        stack: stack.to_string(),
                        child: child.to_string(),
                    })
                }
                _ => Err(format!("command `{text}` is stack:<stack id>/<child id>")),
            },
            other => Err(format!(
                "command `{text}`: unknown verb `{other}` (layout, overlay, stack, collapse)"
            )),
        }
    }
}

/// The font of the window's own text. Why the terminals keep theirs: their
/// cells are measured from the terminal font, and a layout must not break
/// the grid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fonts {
    pub ui: Option<String>,
    pub size: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowLook {
    pub background: Backdrop,
    /// How much of the layout's own backgrounds covers what lies behind,
    /// 0.2 to 1; only a see-through window shows the difference.
    pub opacity: f32,
    /// A plugin view drawn behind everything, such as a picture.
    pub backdrop: Option<ViewRef>,
}

impl Default for WindowLook {
    fn default() -> Self {
        WindowLook {
            background: Backdrop::Opaque,
            opacity: 1.,
            backdrop: None,
        }
    }
}

/// What the system draws behind the window. Why only Windows honours the
/// see-through kinds: the other systems need a compositor setting herdr
/// cannot see, so there the window stays opaque.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backdrop {
    #[default]
    Opaque,
    Transparent,
    Blurred,
}

/// A colour of the window's theme that a layout can name or replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Bg,
    Rail,
    Panel,
    Border,
    Text,
    Muted,
    Accent,
    Selected,
    Hover,
}

impl Token {
    pub const ALL: [Token; 9] = [
        Token::Bg,
        Token::Rail,
        Token::Panel,
        Token::Border,
        Token::Text,
        Token::Muted,
        Token::Accent,
        Token::Selected,
        Token::Hover,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Token::Bg => "bg",
            Token::Rail => "rail",
            Token::Panel => "panel",
            Token::Border => "border",
            Token::Text => "text",
            Token::Muted => "muted",
            Token::Accent => "accent",
            Token::Selected => "selected",
            Token::Hover => "hover",
        }
    }

    pub fn from_name(name: &str) -> Option<Token> {
        Token::ALL.into_iter().find(|token| token.name() == name)
    }
}

/// A colour: one of the theme's, so it follows light and dark, or a fixed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Token(Token),
    Rgb(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl Edges {
    pub const ALL: Edges = Edges {
        top: true,
        right: true,
        bottom: true,
        left: true,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: Paint,
    pub edges: Edges,
}

/// How a node is painted. Every value is optional so a node with none draws
/// nothing of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub background: Option<Paint>,
    pub border: Option<Border>,
    pub radius: f32,
    /// Vertical, then horizontal.
    pub padding: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Px(f32),
    /// Terminal cells; the window reads one as [`CELL_PX`].
    Cells(u16),
    /// A share of what fixed siblings leave.
    Weight(f32),
}

/// One terminal cell in window pixels, wide by high, so one layout file can
/// size both clients.
pub const CELL_PX: (f32, f32) = (8., 16.);

/// A length along one axis: window pixels or terminal cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Px(f32),
    Cells(u16),
}

/// Whether a board draws its columns one over the other in a slot of `width`
/// by `height` window pixels. Why unset needs both: a tall slot that holds
/// every column side by side shows more of each, and a low one has no rows to
/// stack them in.
pub fn board_stacks(vertical: Option<bool>, columns_fit: bool, width: f32, height: f32) -> bool {
    vertical.unwrap_or(!columns_fit && width < height)
}

impl Length {
    pub fn px(self, axis: Axis) -> f32 {
        match self {
            Length::Px(px) => px,
            Length::Cells(cells) => f32::from(cells) * cell_px(axis),
        }
    }

    pub fn cells(self, axis: Axis) -> u16 {
        match self {
            Length::Cells(cells) => cells,
            // Why the cast is safe: a layout's lengths are far below
            // u16::MAX cells, and `as` saturates otherwise.
            Length::Px(px) => (px / cell_px(axis)).round() as u16,
        }
    }
}

fn cell_px(axis: Axis) -> f32 {
    match axis {
        Axis::Row => CELL_PX.0,
        Axis::Column => CELL_PX.1,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

/// A node whose subtree takes the keys of a part of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusGroup {
    /// The spaces and files: the keys `rail_key` handles.
    Rail,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: Option<String>,
    /// The name a stack's tab shows.
    pub title: Option<String>,
    pub size: Option<Size>,
    pub min: Option<Length>,
    pub max: Option<Length>,
    pub hidden: bool,
    pub look: Look,
    pub focus_group: Option<FocusGroup>,
    /// A short glyph a stack's tab shows for this child.
    pub icon: Option<String>,
    pub kind: NodeKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabStyle {
    #[default]
    Titles,
    /// The children's icons, with the titles as tooltips.
    Icons,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Top,
    Left,
    Right,
    Bottom,
}

/// Choices a built-in view offers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotOptions {
    /// Numbers the spaces or tabs from 1.
    pub numbers: bool,
    /// Draws the tabs down a column, or a plugin board's columns one over
    /// the other. Unset, the tabs go across and a board follows its slot's
    /// shape.
    pub vertical: Option<bool>,
    /// Marks each space with these colours in turn.
    pub colors: Vec<u32>,
    /// Draws a plugin board's cards one row each, for a low slot.
    pub compact: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Split {
        axis: Axis,
        children: Vec<Node>,
        gap: f32,
        /// Whether the boundaries between children can be dragged.
        resizable: bool,
    },
    /// Shows one child at a time.
    Stack {
        children: Vec<Node>,
        active: String,
        /// Whether a strip of the children's titles switches between them.
        tabs: bool,
        tab_style: TabStyle,
        tab_side: Side,
        /// Whether choosing the shown tab folds the stack to its strip.
        collapsible: bool,
    },
    Slot(ViewRef, SlotOptions),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ViewRef {
    Builtin(BuiltinView),
    Plugin { plugin_id: String, view_id: String },
}

impl ViewRef {
    /// `builtin:<name>`, or `<plugin.id>.<view.id>`. Why the last dot: a
    /// plugin id can hold dots and a view id cannot.
    /// The view as a layout names it: `builtin:<name>` or
    /// `<plugin.id>.<view.id>`.
    pub fn name(&self) -> String {
        match self {
            ViewRef::Builtin(view) => format!("builtin:{}", view.name()),
            ViewRef::Plugin { plugin_id, view_id } => format!("{plugin_id}.{view_id}"),
        }
    }

    pub fn parse(text: &str) -> Result<ViewRef, String> {
        if let Some(name) = text.strip_prefix("builtin:") {
            return BuiltinView::from_name(name)
                .map(ViewRef::Builtin)
                .ok_or_else(|| format!("unknown built-in view `{name}`"));
        }
        match text.rsplit_once('.') {
            Some((plugin_id, view_id)) if !plugin_id.is_empty() && !view_id.is_empty() => {
                Ok(ViewRef::Plugin {
                    plugin_id: plugin_id.to_string(),
                    view_id: view_id.to_string(),
                })
            }
            _ => Err(format!(
                "view `{text}` is neither `builtin:<name>` nor `<plugin.id>.<view.id>`"
            )),
        }
    }
}

/// The agent board the server makes itself, read as a plugin view.
pub const SERVER_BOARD_VIEW: &str = "herdr.board";

/// The parts of the window that exist today, each placeable once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinView {
    TitleBar,
    LayerSwitch,
    /// The spaces with their agents.
    Spaces,
    /// The file tree with its search field.
    Files,
    Usage,
    Tabs,
    /// The terminals, and the document, search, diff, preview or memo beside
    /// or over them.
    Main,
    Status,
    /// The agents with their usage, as the terminal's sidebar lists them.
    /// The window has no such part and leaves it out.
    Agents,
    /// The terminal's whole sidebar as it is today: the layer switch, the
    /// spaces or the files, the agents and the usage, folding as configured.
    /// The window leaves it out.
    Sidebar,
}

impl BuiltinView {
    pub const ALL: [BuiltinView; 10] = [
        BuiltinView::TitleBar,
        BuiltinView::LayerSwitch,
        BuiltinView::Spaces,
        BuiltinView::Files,
        BuiltinView::Usage,
        BuiltinView::Tabs,
        BuiltinView::Main,
        BuiltinView::Status,
        BuiltinView::Agents,
        BuiltinView::Sidebar,
    ];

    pub fn name(self) -> &'static str {
        match self {
            BuiltinView::TitleBar => "title_bar",
            BuiltinView::LayerSwitch => "layer_switch",
            BuiltinView::Spaces => "spaces",
            BuiltinView::Files => "files",
            BuiltinView::Usage => "usage",
            BuiltinView::Tabs => "tabs",
            BuiltinView::Main => "main",
            BuiltinView::Status => "status",
            BuiltinView::Agents => "agents",
            BuiltinView::Sidebar => "sidebar",
        }
    }

    pub fn from_name(name: &str) -> Option<BuiltinView> {
        BuiltinView::ALL
            .into_iter()
            .find(|view| view.name() == name)
    }

    /// Whether the view takes its own height or width, as the bars do,
    /// instead of a share of the space.
    pub fn sizes_itself(self) -> bool {
        matches!(
            self,
            BuiltinView::TitleBar
                | BuiltinView::LayerSwitch
                | BuiltinView::Usage
                | BuiltinView::Tabs
                | BuiltinView::Status
        )
    }
}

/// How a child takes its part of a row or column that cannot be dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flex {
    Fixed(f32),
    Grow(f32),
    /// As large as its content.
    Auto,
}

impl Node {
    pub fn children(&self) -> &[Node] {
        match &self.kind {
            NodeKind::Split { children, .. } | NodeKind::Stack { children, .. } => children,
            NodeKind::Slot(..) => &[],
        }
    }

    /// How the node takes its part along `axis`, the axis of its parent.
    pub fn flex(&self, axis: Axis) -> Flex {
        match self.size {
            Some(Size::Px(px)) => Flex::Fixed(px),
            Some(Size::Cells(cells)) => Flex::Fixed(Length::Cells(cells).px(axis)),
            Some(Size::Weight(weight)) => Flex::Grow(weight),
            None => match &self.kind {
                NodeKind::Slot(ViewRef::Builtin(view), _) if view.sizes_itself() => Flex::Auto,
                _ => Flex::Grow(1.),
            },
        }
    }

    /// The ids of a stack's children holding the spaces and the files, when
    /// they are two different children. Such a stack follows the layer.
    pub fn layer_children(&self) -> Option<(&str, &str)> {
        let NodeKind::Stack { children, .. } = &self.kind else {
            return None;
        };
        let holding = |view: BuiltinView| {
            children
                .iter()
                .find(|child| child.holds(&ViewRef::Builtin(view)))
                .and_then(|child| child.id.as_deref())
        };
        let spaces = holding(BuiltinView::Spaces)?;
        let files = holding(BuiltinView::Files)?;
        (spaces != files).then_some((spaces, files))
    }

    /// Whether the view sits in this subtree.
    pub fn holds(&self, view: &ViewRef) -> bool {
        match &self.kind {
            NodeKind::Slot(own, _) => own == view,
            _ => self.children().iter().any(|child| child.holds(view)),
        }
    }

    /// The child a stack shows when `chosen` names none of its children.
    pub fn stack_child<'a>(&'a self, chosen: Option<&str>) -> Option<&'a Node> {
        let NodeKind::Stack {
            children, active, ..
        } = &self.kind
        else {
            return None;
        };
        // Why hidden children are passed over: the plugin views in them are
        // not read, so showing one would wait forever.
        let named = |id: &str| {
            children
                .iter()
                .find(|child| !child.hidden && child.id.as_deref() == Some(id))
        };
        chosen
            .and_then(named)
            .or_else(|| named(active))
            .or_else(|| children.iter().find(|child| !child.hidden))
    }
}

impl Layout {
    fn visit<'a>(&'a self, mut each: impl FnMut(&[usize], &'a Node)) {
        fn walk<'a>(
            node: &'a Node,
            path: &mut Vec<usize>,
            each: &mut impl FnMut(&[usize], &'a Node),
        ) {
            each(path, node);
            for (index, child) in node.children().iter().enumerate() {
                path.push(index);
                walk(child, path, each);
                path.pop();
            }
        }
        walk(&self.root, &mut Vec::new(), &mut each);
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        let mut found = None;
        self.visit(|_, node| {
            if found.is_none() && node.id.as_deref() == Some(id) {
                found = Some(node);
            }
        });
        found
    }

    /// The node that takes the spaces' and files' keys: the one marked with
    /// `focus_group = "rail"`, else the nearest node holding both. Why one
    /// node: a focus handle tracked by two elements would split its keys.
    pub fn rail_path(&self) -> Option<Vec<usize>> {
        let mut marked = None;
        let mut slots: Vec<Vec<usize>> = Vec::new();
        self.visit(|path, node| {
            if marked.is_none() && node.focus_group == Some(FocusGroup::Rail) {
                marked = Some(path.to_vec());
            }
            if matches!(
                node.kind,
                NodeKind::Slot(
                    ViewRef::Builtin(BuiltinView::Spaces | BuiltinView::Files),
                    _
                )
            ) {
                slots.push(path.to_vec());
            }
        });
        if marked.is_some() {
            return marked;
        }
        let first = slots.first()?.clone();
        let common = slots.iter().skip(1).fold(first.len(), |len, path| {
            first
                .iter()
                .zip(path)
                .take(len)
                .take_while(|(a, b)| a == b)
                .count()
        });
        Some(first[..common].to_vec())
    }

    /// The plugin views drawn: the backdrop, the window's tree and the open
    /// overlays, with each stack showing the child `showing` picks and
    /// nothing under a folded stack.
    pub fn shown_plugin_views(&self, showing: &Showing) -> Vec<(String, String)> {
        fn walk(node: &Node, showing: &Showing, out: &mut Vec<(String, String)>) {
            if node.hidden {
                return;
            }
            match &node.kind {
                NodeKind::Slot(view, _) => push(view, out),
                NodeKind::Stack { .. } => {
                    if (showing.folded)(node) {
                        return;
                    }
                    if let Some(child) = node.stack_child((showing.stack)(node).as_deref()) {
                        walk(child, showing, out);
                    }
                }
                NodeKind::Split { children, .. } => {
                    for child in children {
                        walk(child, showing, out);
                    }
                }
            }
        }
        fn push(view: &ViewRef, out: &mut Vec<(String, String)>) {
            if let ViewRef::Plugin { plugin_id, view_id } = view {
                let pair = (plugin_id.clone(), view_id.clone());
                if !out.contains(&pair) {
                    out.push(pair);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(view) = &self.window.backdrop {
            push(view, &mut out);
        }
        walk(&self.root, showing, &mut out);
        for overlay in &self.overlays {
            if showing.overlays.contains(&overlay.id) {
                walk(&overlay.root, showing, &mut out);
            }
        }
        out
    }

    /// Every node of the window's tree and the overlays' trees.
    pub fn every_node(&self) -> Vec<&Node> {
        fn walk<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
            out.push(node);
            for child in node.children() {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        for overlay in &self.overlays {
            walk(&overlay.root, &mut out);
        }
        out
    }

    /// Finds a node by id in the window or an overlay.
    pub fn find_anywhere(&self, id: &str) -> Option<&Node> {
        self.every_node()
            .into_iter()
            .find(|node| node.id.as_deref() == Some(id))
    }

    /// Whether `command` names things this layout has. A layout name is
    /// left to the store, which knows the files.
    pub fn check_command(&self, command: &Command) -> Result<(), String> {
        match command {
            Command::Layout(_) | Command::NextLayout => Ok(()),
            Command::Overlay(id) => self
                .overlays
                .iter()
                .any(|overlay| &overlay.id == id)
                .then_some(())
                .ok_or_else(|| format!("no overlay `{id}`")),
            Command::Stack { stack, child } => {
                match self.find_anywhere(stack).map(|node| &node.kind) {
                    Some(NodeKind::Stack { children, .. }) => children
                        .iter()
                        .any(|node| node.id.as_deref() == Some(child.as_str()))
                        .then_some(())
                        .ok_or_else(|| format!("stack `{stack}` has no child `{child}`")),
                    _ => Err(format!("no stack `{stack}`")),
                }
            }
            Command::Collapse(id) => match self.find_anywhere(id).map(|node| &node.kind) {
                Some(NodeKind::Stack {
                    collapsible: true, ..
                }) => Ok(()),
                _ => Err(format!("no collapsible stack `{id}`")),
            },
        }
    }

    /// The rules drawing relies on.
    pub fn validate(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        let mut ids = std::collections::HashSet::new();
        let mut builtins = std::collections::HashMap::new();
        let mut overlay_builtins = Vec::new();
        let mut trees: Vec<(String, &Node, bool)> = vec![("root".to_string(), &self.root, false)];
        trees.extend(
            self.overlays
                .iter()
                .enumerate()
                .map(|(index, overlay)| (format!("overlays[{index}].root"), &overlay.root, true)),
        );
        for (base, tree, in_overlay) in trees {
            visit_tree(tree, |path, node| {
                let at = describe_from(&base, path);
                if let Some(id) = &node.id {
                    if !ids.insert(id.clone()) {
                        errors.push(format!("{at}: id `{id}` is used twice"));
                    }
                }
                // Why only one unit: px and cells compare only along an axis.
                match (node.min, node.max) {
                    (Some(Length::Px(min)), Some(Length::Px(max))) if min > max => {
                        errors.push(format!("{at}: min {min} is more than max {max}"));
                    }
                    (Some(Length::Cells(min)), Some(Length::Cells(max))) if min > max => {
                        errors.push(format!("{at}: min {min} cells is more than max {max}"));
                    }
                    _ => {}
                }
                if let NodeKind::Slot(view, options) = &node.kind {
                    check_options(view, options, &at, &mut errors);
                }
                match &node.kind {
                    // Why built-in views stay out of overlays: each is drawn
                    // once and sized to its slot in the window.
                    NodeKind::Slot(ViewRef::Builtin(view), _) if in_overlay => {
                        overlay_builtins.push(format!(
                            "{at}: an overlay holds plugin views only, not `builtin:{}`",
                            view.name()
                        ));
                    }
                    NodeKind::Slot(ViewRef::Builtin(view), _) => {
                        *builtins.entry(*view).or_insert(0usize) += 1;
                    }
                    NodeKind::Stack {
                        children, active, ..
                    } => {
                        // Why: the child a stack shows is remembered by its id.
                        if node.id.is_none() {
                            errors.push(format!("{at}: a stack needs an id"));
                        }
                        if children.iter().any(|child| child.id.is_none()) {
                            errors.push(format!("{at}: every child of a stack needs an id"));
                        } else if !children
                            .iter()
                            .any(|child| child.id.as_deref() == Some(active.as_str()))
                        {
                            errors.push(format!("{at}: active `{active}` names no child"));
                        }
                    }
                    NodeKind::Split { children, .. } if children.is_empty() => {
                        errors.push(format!("{at}: a row or column needs children"));
                    }
                    // Why refused: the draggable panels take pixel sizes only.
                    NodeKind::Split {
                        children,
                        resizable: true,
                        ..
                    } if children
                        .iter()
                        .any(|child| matches!(child.size, Some(Size::Weight(_)))) =>
                    {
                        errors.push(format!(
                            "{at}: children of a resizable row or column take px sizes, not weight"
                        ));
                    }
                    // Why refused: a dragged panel keeps its size, so a folded
                    // stack in one could not shrink to its strip.
                    NodeKind::Split {
                        children,
                        resizable: true,
                        ..
                    } if children.iter().any(|child| {
                        matches!(
                            child.kind,
                            NodeKind::Stack {
                                collapsible: true,
                                ..
                            }
                        )
                    }) =>
                    {
                        errors.push(format!(
                        "{at}: a collapsible stack cannot be a panel of a resizable row or column"
                    ));
                    }
                    _ => {}
                }
                if let NodeKind::Stack {
                    collapsible: true,
                    tabs: false,
                    ..
                } = &node.kind
                {
                    errors.push(format!("{at}: a collapsible stack needs tabs = true"));
                }
            });
        }
        errors.extend(overlay_builtins);
        let mut overlay_ids = std::collections::HashSet::new();
        for (index, overlay) in self.overlays.iter().enumerate() {
            if !overlay_ids.insert(overlay.id.as_str()) {
                errors.push(format!(
                    "overlays[{index}]: id `{}` is used twice",
                    overlay.id
                ));
            }
        }
        let mut keys = std::collections::HashSet::new();
        for binding in &self.keys {
            if !keys.insert(binding.keys.as_str()) {
                errors.push(format!("keys: `{}` is bound twice", binding.keys));
            }
            if let Err(err) = check_keys(&binding.keys) {
                errors.push(format!("keys.\"{}\": {err}", binding.keys));
            }
            if let Err(err) = self.check_command(&binding.command) {
                errors.push(format!("keys.\"{}\": {err}", binding.keys));
            }
        }
        for binding in &self.prefix_keys {
            if let Err(err) = check_prefix_keys(&binding.keys) {
                errors.push(format!("prefix_keys.\"{}\": {err}", binding.keys));
            }
            if let Err(err) = self.check_command(&binding.command) {
                errors.push(format!("prefix_keys.\"{}\": {err}", binding.keys));
            }
        }
        if let Some(view) = &self.window.backdrop {
            if !matches!(view, ViewRef::Plugin { .. }) {
                errors.push("window.backdrop: name a plugin view".to_string());
            }
        }
        // Why refused: the rail's mouse handler would take focus back from
        // a clicked terminal inside it.
        if let Some(path) = self.rail_path() {
            let mut node = &self.root;
            for &index in &path {
                node = &node.children()[index];
            }
            if node.holds(&ViewRef::Builtin(BuiltinView::Main)) {
                errors.push(format!(
                    "{}: the rail holds `builtin:main`; put spaces and files in a node without it and mark that node with focus_group = \"rail\"",
                    describe(&path)
                ));
            }
        }
        // Why exactly one: the server draws one terminal surface per
        // machine, sized to this slot.
        match builtins.get(&BuiltinView::Main).copied().unwrap_or(0) {
            1 => {}
            0 => errors.push("the layout must place `builtin:main` once".to_string()),
            n => errors.push(format!("`builtin:main` is placed {n} times; place it once")),
        }
        // Why refused: the sidebar draws these parts itself.
        if builtins.contains_key(&BuiltinView::Sidebar) {
            let inside: Vec<_> = [
                BuiltinView::LayerSwitch,
                BuiltinView::Spaces,
                BuiltinView::Files,
                BuiltinView::Agents,
                BuiltinView::Usage,
            ]
            .into_iter()
            .filter(|view| builtins.contains_key(view))
            .map(|view| format!("builtin:{}", view.name()))
            .collect();
            if !inside.is_empty() {
                errors.push(format!(
                    "`builtin:sidebar` already holds {}; place the sidebar or its parts",
                    inside.join(", ")
                ));
            }
        }
        for (view, count) in &builtins {
            if *view != BuiltinView::Main && *count > 1 {
                errors.push(format!(
                    "`builtin:{}` is placed {count} times; place it once",
                    view.name()
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            errors.sort();
            Err(errors.join("\n"))
        }
    }
}

/// `root.children[1].children[0]`, for messages.
pub fn describe(path: &[usize]) -> String {
    describe_from("root", path)
}

pub fn describe_from(base: &str, path: &[usize]) -> String {
    let mut text = base.to_string();
    for index in path {
        text.push_str(&format!(".children[{index}]"));
    }
    text
}

fn visit_tree<'a>(root: &'a Node, mut each: impl FnMut(&[usize], &'a Node)) {
    fn walk<'a>(node: &'a Node, path: &mut Vec<usize>, each: &mut impl FnMut(&[usize], &'a Node)) {
        each(path, node);
        for (index, child) in node.children().iter().enumerate() {
            path.push(index);
            walk(child, path, each);
            path.pop();
        }
    }
    walk(root, &mut Vec::new(), &mut each);
}

/// What each view accepts. Why a plugin view of any kind takes the board's
/// options: its kind is not known here.
fn check_options(view: &ViewRef, options: &SlotOptions, at: &str, errors: &mut Vec<String>) {
    let builtin = match view {
        ViewRef::Builtin(builtin) => Some(*builtin),
        ViewRef::Plugin { .. } => None,
    };
    if options.numbers && !matches!(builtin, Some(BuiltinView::Spaces | BuiltinView::Tabs)) {
        errors.push(format!(
            "{at}: numbers suits builtin:spaces and builtin:tabs"
        ));
    }
    if options.vertical == Some(true) && builtin.is_some_and(|view| view != BuiltinView::Tabs) {
        errors.push(format!(
            "{at}: vertical suits builtin:tabs and plugin views"
        ));
    }
    if !options.colors.is_empty() && builtin != Some(BuiltinView::Spaces) {
        errors.push(format!("{at}: colors suits builtin:spaces"));
    }
    if options.compact && builtin.is_some() {
        errors.push(format!("{at}: compact suits plugin views"));
    }
}

/// Keys the window already binds; a layout must not take them. The terminal
/// client's keys come from its config, so it checks them when it binds.
pub const WINDOW_TAKEN_KEYS: &[&str] = &[
    "ctrl-s",
    "ctrl-shift-e",
    "ctrl-shift-f",
    "ctrl-shift-w",
    "ctrl-shift-r",
    "ctrl-shift-d",
    "ctrl-shift-n",
    "ctrl-shift-t",
    "ctrl-shift-l",
    "ctrl-shift-j",
    "ctrl-shift-x",
    "ctrl-shift-p",
    "ctrl-shift-z",
    "ctrl-shift-g",
    "ctrl-shift-c",
    "ctrl-shift-v",
    "ctrl-alt-l",
    "ctrl-alt-left",
    "ctrl-alt-right",
    "ctrl-alt-up",
    "ctrl-alt-down",
    "ctrl-alt-shift-left",
    "ctrl-alt-shift-right",
    "ctrl-alt-shift-up",
    "ctrl-alt-shift-down",
    "f1",
];

/// Why a plain, ctrl-only or alt-only key is refused: the terminal and the
/// shell read those (alt-b moves back a word), and a layout key would
/// swallow them. Ctrl+Alt is refused too: on Windows it is AltGr, which
/// types characters on many keyboards.
fn check_keys(keys: &str) -> Result<(), String> {
    let parts: Vec<&str> = keys.split('-').collect();
    let Some((key, modifiers)) = parts.split_last() else {
        return Err("no key".to_string());
    };
    if key.is_empty() {
        return Err("no key".to_string());
    }
    for modifier in modifiers {
        if !matches!(*modifier, "ctrl" | "alt" | "shift" | "cmd" | "super") {
            return Err(format!("unknown modifier `{modifier}`"));
        }
    }
    let has = |name: &str| modifiers.contains(&name);
    let typeable = !(has("cmd") || has("super") || (has("shift") && (has("ctrl") || has("alt"))));
    if typeable {
        return Err("needs cmd or super, or shift with ctrl or alt".to_string());
    }
    Ok(())
}

/// The client drawing a layout. Each has parts the other lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    /// herdr-gpui.
    Window,
    /// The terminal client.
    Terminal,
}

impl BuiltinView {
    /// Whether `client` has this part to draw.
    pub fn drawn_by(self, client: Client) -> bool {
        !matches!(
            (self, client),
            (BuiltinView::Agents | BuiltinView::Sidebar, Client::Window)
                | (BuiltinView::TitleBar, Client::Terminal)
        )
    }
}

impl Layout {
    /// The layout as `client` draws it: a slot for a part the client lacks
    /// is hidden, so it takes no room.
    pub fn for_client(mut self, client: Client) -> Layout {
        fn walk(node: &mut Node, client: Client) {
            if let NodeKind::Slot(ViewRef::Builtin(view), _) = &node.kind {
                if !view.drawn_by(client) {
                    node.hidden = true;
                }
            }
            if let NodeKind::Split { children, .. } | NodeKind::Stack { children, .. } =
                &mut node.kind
            {
                children.iter_mut().for_each(|child| walk(child, client));
            }
        }
        walk(&mut self.root, client);
        for overlay in &mut self.overlays {
            walk(&mut overlay.root, client);
        }
        self
    }

    /// The built-in views of this layout `client` leaves out, as the layout
    /// names them. Why not `prefix_keys` in a window: they are the
    /// terminal's way to the commands `keys` give the window.
    pub fn left_out(&self, client: Client) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for node in self.every_node() {
            if let NodeKind::Slot(view @ ViewRef::Builtin(builtin), _) = &node.kind {
                let name = view.name();
                if !builtin.drawn_by(client) && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        out
    }

    /// Refuses a layout key the client already binds.
    pub fn check_taken_keys(&self, taken: &[&str]) -> Result<(), String> {
        match self
            .keys
            .iter()
            .find(|binding| taken.contains(&binding.keys.as_str()))
        {
            Some(binding) => Err(format!(
                "keys.\"{}\": the client already uses it",
                binding.keys
            )),
            None => Ok(()),
        }
    }
}

/// A key after the prefix: any key a terminal sends, so no cmd or super.
/// Why plain keys are fine: after the prefix the shell does not read them.
fn check_prefix_keys(keys: &str) -> Result<(), String> {
    let parts: Vec<&str> = keys.split('-').collect();
    let Some((key, modifiers)) = parts.split_last() else {
        return Err("no key".to_string());
    };
    if key.is_empty() {
        return Err("no key".to_string());
    }
    for modifier in modifiers {
        if !matches!(*modifier, "ctrl" | "alt" | "shift") {
            return Err(format!(
                "`{modifier}` does not reach a terminal; use ctrl, alt or shift"
            ));
        }
    }
    Ok(())
}

/// How drawing picks what is shown, for [`Layout::shown_plugin_views`].
pub struct Showing<'a> {
    /// The child a stack shows, by its own choice.
    pub stack: &'a dyn Fn(&Node) -> Option<String>,
    /// Whether a stack is folded to its strip.
    pub folded: &'a dyn Fn(&Node) -> bool,
    /// The open overlays.
    pub overlays: &'a [String],
}

impl Showing<'_> {
    /// Each stack on its first child, nothing folded, no overlay open.
    pub const PLAIN: Showing<'static> = Showing {
        stack: &|_| None,
        folded: &|_| false,
        overlays: &[],
    };
}
