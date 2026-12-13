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
    /// A share of what fixed siblings leave.
    Weight(f32),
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
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub hidden: bool,
    pub look: Look,
    pub focus_group: Option<FocusGroup>,
    pub kind: NodeKind,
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
    },
    Slot(ViewRef),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ViewRef {
    Builtin(BuiltinView),
    Plugin { plugin_id: String, view_id: String },
}

impl ViewRef {
    /// `builtin:<name>`, or `<plugin.id>.<view.id>`. Why the last dot: a
    /// plugin id can hold dots and a view id cannot.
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
}

impl BuiltinView {
    pub const ALL: [BuiltinView; 8] = [
        BuiltinView::TitleBar,
        BuiltinView::LayerSwitch,
        BuiltinView::Spaces,
        BuiltinView::Files,
        BuiltinView::Usage,
        BuiltinView::Tabs,
        BuiltinView::Main,
        BuiltinView::Status,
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
            NodeKind::Slot(_) => &[],
        }
    }

    pub fn flex(&self) -> Flex {
        match self.size {
            Some(Size::Px(px)) => Flex::Fixed(px),
            Some(Size::Weight(weight)) => Flex::Grow(weight),
            None => match &self.kind {
                NodeKind::Slot(ViewRef::Builtin(view)) if view.sizes_itself() => Flex::Auto,
                _ => Flex::Grow(1.),
            },
        }
    }

    /// Whether the view sits in this subtree.
    pub fn holds(&self, view: &ViewRef) -> bool {
        match &self.kind {
            NodeKind::Slot(own) => own == view,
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
                NodeKind::Slot(ViewRef::Builtin(BuiltinView::Spaces | BuiltinView::Files))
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

    /// The plugin views drawn when stacks show the children `shown` picks.
    pub fn shown_plugin_views(
        &self,
        shown: &dyn Fn(&Node) -> Option<String>,
    ) -> Vec<(String, String)> {
        fn walk(
            node: &Node,
            shown: &dyn Fn(&Node) -> Option<String>,
            out: &mut Vec<(String, String)>,
        ) {
            if node.hidden {
                return;
            }
            match &node.kind {
                NodeKind::Slot(ViewRef::Plugin { plugin_id, view_id }) => {
                    let pair = (plugin_id.clone(), view_id.clone());
                    if !out.contains(&pair) {
                        out.push(pair);
                    }
                }
                NodeKind::Slot(_) => {}
                NodeKind::Stack { .. } => {
                    if let Some(child) = node.stack_child(shown(node).as_deref()) {
                        walk(child, shown, out);
                    }
                }
                NodeKind::Split { children, .. } => {
                    for child in children {
                        walk(child, shown, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, shown, &mut out);
        out
    }

    /// The rules drawing relies on.
    pub fn validate(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        let mut ids = std::collections::HashSet::new();
        let mut builtins = std::collections::HashMap::new();
        self.visit(|path, node| {
            let at = describe(path);
            if let Some(id) = &node.id {
                if !ids.insert(id.clone()) {
                    errors.push(format!("{at}: id `{id}` is used twice"));
                }
            }
            if let (Some(min), Some(max)) = (node.min, node.max) {
                if min > max {
                    errors.push(format!("{at}: min {min} is more than max {max}"));
                }
            }
            match &node.kind {
                NodeKind::Slot(ViewRef::Builtin(view)) => {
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
                // Why refused: the draggable panels take pixel sizes only and
                // draw their own boundaries.
                NodeKind::Split {
                    children,
                    gap,
                    resizable: true,
                    ..
                } => {
                    if *gap > 0. {
                        errors.push(format!("{at}: a resizable row or column has no gap"));
                    }
                    if children
                        .iter()
                        .any(|child| matches!(child.size, Some(Size::Weight(_))))
                    {
                        errors.push(format!(
                            "{at}: children of a resizable row or column take px sizes, not weight"
                        ));
                    }
                }
                _ => {}
            }
        });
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
    let mut text = String::from("root");
    for index in path {
        text.push_str(&format!(".children[{index}]"));
    }
    text
}
