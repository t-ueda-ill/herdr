//! Changes the tree of parts in a layout file: moves a part beside another,
//! takes one out, or adds a view. Works on the file's text through
//! `toml_edit`, so comments and the lines an edit does not touch stay as
//! they were. A part is named by its path: the indexes of `children` from
//! `[root]` down, as the file lists them.
//!
//! The result is only text: the caller reads it again with the clients'
//! own rules before keeping it, so an edit the layout cannot hold (a second
//! `builtin:main`, a key naming a stack that went) is refused there.
use toml_edit::{Array, DocumentMut, InlineTable, Item, TableLike, Value};

use super::model::{Layout, Node, NodeKind, ViewRef};

/// Where a dropped part goes, against the part it is dropped on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
    /// Together with it, as tabs of one stack.
    Center,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Move {
        from: Vec<usize>,
        to: Vec<usize>,
        side: Side,
    },
    Remove {
        at: Vec<usize>,
    },
    Add {
        view: String,
        to: Vec<usize>,
        side: Side,
    },
}

/// The keys that place a part in its row or column; they go with the
/// place, not with the part.
const PLACE_KEYS: [&str; 3] = ["size", "min", "max"];
/// The keys a row or column may have and still give way to its only child.
const PLAIN_SPLIT_KEYS: [&str; 7] = ["type", "children", "size", "min", "max", "resizable", "gap"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Row,
    Column,
}

impl Side {
    fn axis(self) -> Option<Axis> {
        match self {
            Side::Left | Side::Right => Some(Axis::Row),
            Side::Top | Side::Bottom => Some(Axis::Column),
            Side::Center => None,
        }
    }

    fn after(self) -> bool {
        matches!(self, Side::Right | Side::Bottom | Side::Center)
    }
}

/// How a removal moved the parts after it, to find a path again.
#[derive(Clone, Debug)]
enum PathChange {
    /// `parent`'s child `index` went.
    Removed { parent: Vec<usize>, index: usize },
    /// The row or column at `at` gave way to its only child.
    Collapsed { at: Vec<usize> },
}

impl PathChange {
    fn follow(&self, path: &[usize]) -> Option<Vec<usize>> {
        match self {
            PathChange::Removed { parent, index } => {
                if path.len() > parent.len() && path.starts_with(parent) {
                    let at = path[parent.len()];
                    if at == *index {
                        return None;
                    }
                    let mut moved = path.to_vec();
                    if at > *index {
                        moved[parent.len()] = at - 1;
                    }
                    Some(moved)
                } else {
                    Some(path.to_vec())
                }
            }
            PathChange::Collapsed { at } => {
                if path.len() > at.len() && path.starts_with(at) {
                    let mut moved = at.clone();
                    moved.extend_from_slice(&path[at.len() + 1..]);
                    Some(moved)
                } else {
                    Some(path.to_vec())
                }
            }
        }
    }
}

/// The edited text, or why the edit cannot be made.
pub fn apply(text: &str, edit: &Edit) -> Result<String, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|err| format!("the file does not read as TOML: {err}"))?;
    if doc.get("root").and_then(Item::as_table_like).is_none() {
        return Err("the file has no [root] table".into());
    }
    match edit {
        Edit::Remove { at } => {
            if at.is_empty() {
                return Err("the whole layout cannot be taken out".into());
            }
            remove(&mut doc, at)?;
        }
        Edit::Move { from, to, side } => {
            if from.is_empty() {
                return Err("the whole layout cannot move".into());
            }
            if from == to {
                return Err("a part dropped on itself stays where it is".into());
            }
            if to.starts_with(from) {
                return Err("a part cannot go inside itself".into());
            }
            if reorder(&mut doc, from, to, *side)? {
                return finish(doc);
            }
            let old_axis = parent_axis(&mut doc, from)?;
            let moved = clone_node(&mut doc, from)?;
            let mut target = Some(to.clone());
            for change in remove(&mut doc, from)? {
                target = target.and_then(|path| change.follow(&path));
            }
            let target = target.ok_or("the part to drop beside went with the moved one")?;
            insert(&mut doc, &target, *side, moved, old_axis)?;
        }
        Edit::Add { view, to, side } => {
            let mut part = InlineTable::new();
            part.insert("view", Value::from(view.as_str()));
            insert(&mut doc, to, *side, part, None)?;
        }
    }
    finish(doc)
}

/// The edited text, once it reads as a layout.
fn finish(doc: DocumentMut) -> Result<String, String> {
    let text = doc.to_string();
    // Why read it back: a move can break a rule of the whole layout, such as
    // the terminals inside the rail, and a file herdr then refuses is worse
    // than an edit refused with the reason.
    crate::screen_layout::parse::parse_layout(&text)
        .map_err(|err| format!("the layout would not read: {err}"))?;
    Ok(text)
}

/// The path of the first part showing `view`. Why the first: a view shows
/// once in all but rare layouts, and the drag starts from what is drawn.
pub fn path_of(layout: &Layout, view: &ViewRef) -> Option<Vec<usize>> {
    fn walk(node: &Node, view: &ViewRef, path: &mut Vec<usize>) -> bool {
        match &node.kind {
            NodeKind::Slot(shown, _) => shown == view,
            NodeKind::Split { children, .. } | NodeKind::Stack { children, .. } => {
                for (index, child) in children.iter().enumerate() {
                    path.push(index);
                    if walk(child, view, path) {
                        return true;
                    }
                    path.pop();
                }
                false
            }
        }
    }
    let mut path = Vec::new();
    walk(&layout.root, view, &mut path).then_some(path)
}

/// Runs `f` on the part at `path`.
fn with_node<R>(
    doc: &mut DocumentMut,
    path: &[usize],
    f: impl FnOnce(&mut dyn TableLike) -> Result<R, String>,
) -> Result<R, String> {
    fn walk<R>(
        node: &mut dyn TableLike,
        path: &[usize],
        f: impl FnOnce(&mut dyn TableLike) -> Result<R, String>,
    ) -> Result<R, String> {
        match path.split_first() {
            None => f(node),
            Some((index, rest)) => {
                let child = children(node)?
                    .get_mut(*index)
                    .and_then(Value::as_inline_table_mut)
                    .ok_or_else(|| format!("no part {index} there"))?;
                walk(child, rest, f)
            }
        }
    }
    let root = doc
        .get_mut("root")
        .and_then(Item::as_table_like_mut)
        .ok_or("the file has no [root] table")?;
    walk(root, path, f)
}

fn children(node: &mut dyn TableLike) -> Result<&mut Array, String> {
    if let Some(item) = node.get_mut("children") {
        if item.is_array_of_tables() {
            // Why rewrite them inline: an inline part can move to any list,
            // and a [[…children]] table cannot sit inside an inline one.
            // The comments inside those tables do not survive the rewrite.
            let tables = std::mem::take(item);
            let Ok(Value::Array(mut list)) = tables.into_value() else {
                return Err("the [[…children]] tables do not read as parts".into());
            };
            for child in list.iter_mut() {
                child.decor_mut().set_prefix("\n  ");
                child.decor_mut().set_suffix("");
            }
            list.set_trailing("\n");
            list.set_trailing_comma(true);
            *item = Item::Value(Value::Array(list));
        }
    }
    match node.get_mut("children") {
        Some(Item::Value(Value::Array(children))) => Ok(children),
        _ => Err("that part holds no children".into()),
    }
}

fn kind_of(node: &dyn TableLike) -> Option<String> {
    node.get("type").and_then(Item::as_str).map(str::to_string)
}

/// The kind of list a part joins: a stack drawn without tabs takes no
/// more parts, since nothing would show the new one.
fn list_kind(node: &dyn TableLike) -> Option<String> {
    let kind = kind_of(node);
    let tabbed = node.get("tabs").and_then(Item::as_bool) == Some(true);
    kind.filter(|kind| kind != "stack" || tabbed)
}

fn axis_of(node: &dyn TableLike) -> Option<Axis> {
    match kind_of(node).as_deref() {
        Some("row") => Some(Axis::Row),
        Some("column") => Some(Axis::Column),
        _ => None,
    }
}

fn parent_axis(doc: &mut DocumentMut, path: &[usize]) -> Result<Option<Axis>, String> {
    let (_, parent) = path.split_last().ok_or("the whole layout has no parent")?;
    with_node(doc, parent, |node| Ok(axis_of(node)))
}

fn as_inline(node: &dyn TableLike) -> Result<InlineTable, String> {
    let mut table = InlineTable::new();
    for (key, item) in node.iter() {
        let value = item.clone().into_value().map_err(|_| {
            format!("`{key}` of [root] is a table of its own: edit this file by hand")
        })?;
        table.insert(key, value);
    }
    Ok(table)
}

fn clone_node(doc: &mut DocumentMut, path: &[usize]) -> Result<InlineTable, String> {
    let (index, parent) = path
        .split_last()
        .ok_or("the whole layout cannot be copied")?;
    with_node(doc, parent, |node| {
        children(node)?
            .get(*index)
            .and_then(Value::as_inline_table)
            .cloned()
            .ok_or_else(|| format!("no part {index} there"))
    })
}

/// Takes the part at `path` out, and tidies its row or column after it.
fn remove(doc: &mut DocumentMut, path: &[usize]) -> Result<Vec<PathChange>, String> {
    let mut changes = Vec::new();
    let mut path = path.to_vec();
    loop {
        let Some((index, parent)) = path.split_last() else {
            return Err("the layout needs at least one part".into());
        };
        let (index, parent) = (*index, parent.to_vec());
        let left = with_node(doc, &parent, |node| {
            let removed_id = {
                let list = children(node)?;
                if index >= list.len() {
                    return Err(format!("no part {index} there"));
                }
                let removed = list.remove(index);
                removed
                    .as_inline_table()
                    .and_then(|table| table.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            // Why: a stack shows its first child when `active` names none.
            if removed_id.is_some()
                && node.get("active").and_then(Item::as_str) == removed_id.as_deref()
            {
                node.remove("active");
            }
            Ok(children(node)?.len())
        })?;
        changes.push(PathChange::Removed {
            parent: parent.clone(),
            index,
        });
        match left {
            0 => path = parent,
            1 => {
                if collapse(doc, &parent)? {
                    changes.push(PathChange::Collapsed { at: parent });
                }
                return Ok(changes);
            }
            _ => return Ok(changes),
        }
    }
}

/// Puts a plain row or column's only child in its place. Why only plain
/// ones: an id, a look or a focus group belongs to the container, and the
/// layout may name it.
fn collapse(doc: &mut DocumentMut, at: &[usize]) -> Result<bool, String> {
    let child = with_node(doc, at, |node| {
        let plain =
            axis_of(node).is_some() && node.iter().all(|(key, _)| PLAIN_SPLIT_KEYS.contains(&key));
        if !plain {
            return Ok(None);
        }
        let mut child = children(node)?
            .get(0)
            .and_then(Value::as_inline_table)
            .cloned()
            .ok_or("no part 0 there")?;
        for key in PLACE_KEYS {
            match node
                .get(key)
                .and_then(|item| item.clone().into_value().ok())
            {
                Some(value) => {
                    child.insert(key, value);
                }
                None => {
                    child.remove(key);
                }
            }
        }
        Ok(Some(child))
    })?;
    let Some(mut child) = child else {
        return Ok(false);
    };
    let indent = indent_of(doc, at)?;
    reindent(&mut child, &indent);
    replace(doc, at, child)?;
    Ok(true)
}

/// Puts `part` where the part at `path` is, keeping that place's spacing.
fn replace(doc: &mut DocumentMut, path: &[usize], mut part: InlineTable) -> Result<(), String> {
    match path.split_last() {
        None => {
            let was_table = matches!(doc.get("root"), Some(Item::Table(_)));
            let root = if was_table {
                let mut table = part.into_table();
                table.set_implicit(false);
                Item::Table(table)
            } else {
                part.decor_mut().set_prefix(" ");
                Item::Value(Value::InlineTable(part))
            };
            doc.insert("root", root);
            Ok(())
        }
        Some((index, parent)) => with_node(doc, parent, |node| {
            let list = children(node)?;
            let old = list
                .get(*index)
                .ok_or_else(|| format!("no part {index} there"))?;
            let decor = old.decor().clone();
            *part.decor_mut() = decor;
            list.replace(*index, Value::InlineTable(part));
            Ok(())
        }),
    }
}

/// Whether a part dropped on `side` of a child joins the parent's list,
/// for a parent of this kind.
fn joins_as_sibling(side: Side, parent_kind: Option<&str>) -> bool {
    matches!(
        (side, parent_kind),
        (Side::Center, Some("stack"))
            | (Side::Left | Side::Right, Some("row"))
            | (Side::Top | Side::Bottom, Some("column"))
    )
}

/// Moves a part along its own list, when that is what the drop asks.
/// Why not take it out and put it back: a list of two would give way to the
/// part left behind, and lose its own settings and that part's size.
fn reorder(
    doc: &mut DocumentMut,
    from: &[usize],
    to: &[usize],
    side: Side,
) -> Result<bool, String> {
    let (Some((from_index, parent)), Some((to_index, to_parent))) =
        (from.split_last(), to.split_last())
    else {
        return Ok(false);
    };
    if parent != to_parent {
        return Ok(false);
    }
    with_node(doc, parent, |node| {
        if !joins_as_sibling(side, list_kind(node).as_deref()) {
            return Ok(false);
        }
        let list = children(node)?;
        for index in [from_index, to_index] {
            if *index >= list.len() {
                return Err(format!("no part {index} there"));
            }
        }
        let part = list.remove(*from_index);
        let mut at = if side.after() {
            to_index + 1
        } else {
            *to_index
        };
        if *from_index < at {
            at -= 1;
        }
        // Why formatted: the part keeps its own comments and spacing.
        list.insert_formatted(at, part);
        Ok(true)
    })
}

/// Whether `parts` beside each other along `axis` can each take any size:
/// the rules a layout puts on a resizable row or column, and none that
/// shows as a bar of its own height.
fn can_resize<'a>(axis: Option<Axis>, mut parts: impl Iterator<Item = &'a InlineTable>) -> bool {
    const BARS: [&str; 5] = [
        "builtin:title_bar",
        "builtin:layer_switch",
        "builtin:usage",
        "builtin:tabs",
        "builtin:status",
    ];
    axis.is_some()
        && parts.all(|part| {
            let weighted = part
                .get("size")
                .and_then(Value::as_inline_table)
                .is_some_and(|size| size.contains_key("weight"));
            let folds = part.get("collapsible").and_then(Value::as_bool) == Some(true);
            let bar = axis == Some(Axis::Column)
                && !part.contains_key("size")
                && part
                    .get("view")
                    .and_then(Value::as_str)
                    .is_some_and(|view| BARS.contains(&view));
            !weighted && !folds && !bar
        })
}

/// What a drop beside a part in a row or column does to that list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joins {
    /// The part joins the list as it is.
    Plain,
    /// The part joins, and the list's boundaries drag from now on.
    Resizable,
    /// The list has a part that keeps its size, such as the tab bar, so the
    /// two share a resizable list of their own in its place.
    Apart,
}

fn how_to_join(
    node: &mut dyn TableLike,
    index: usize,
    part: &InlineTable,
) -> Result<Joins, String> {
    let axis = axis_of(node);
    // Why as written: the file's author said whether it resizes.
    if axis.is_none() {
        return Ok(Joins::Plain);
    }
    if let Some(resizable) = node.get("resizable") {
        return Ok(if resizable.as_bool() == Some(true) {
            Joins::Resizable
        } else {
            Joins::Plain
        });
    }
    let list = children(node)?;
    let parts = || list.iter().filter_map(Value::as_inline_table);
    if can_resize(axis, parts().chain([part])) {
        return Ok(Joins::Resizable);
    }
    let target = list
        .get(index)
        .and_then(Value::as_inline_table)
        .ok_or_else(|| format!("no part {index} there"))?;
    // Why without its size: that goes to the new list.
    let mut target = target.clone();
    target.remove("size");
    Ok(if can_resize(axis, [&target, part].into_iter()) {
        Joins::Apart
    } else {
        Joins::Plain
    })
}

/// Puts `part` on `side` of the part at `to`. `came_from` is the axis of
/// the row or column the part left, if it was moved.
fn insert(
    doc: &mut DocumentMut,
    to: &[usize],
    side: Side,
    mut part: InlineTable,
    came_from: Option<Axis>,
) -> Result<(), String> {
    let parent = to.split_last().map(|(_, parent)| parent.to_vec());
    let (parent_kind, list) = match &parent {
        Some(parent) => with_node(doc, parent, |node| Ok((kind_of(node), list_kind(node))))?,
        None => (None, None),
    };
    let lands_in = match side {
        Side::Center => None,
        _ => side.axis(),
    };
    // Why: `size` along a row is a width and along a column a height; a part
    // turned to the other way keeps neither.
    if lands_in.is_some() && came_from.is_some() && lands_in != came_from {
        for key in PLACE_KEYS {
            part.remove(key);
        }
    }
    let sibling_fits = joins_as_sibling(side, list.as_deref());
    // Why the part's own ids too: a moved part is out of the file by now,
    // and a new name must not repeat one it brings back.
    let mut taken = ids(doc);
    value_ids(&Value::InlineTable(part.clone()), &mut taken);
    if side == Side::Center {
        give_id(&mut part, &mut taken);
    }
    let joins = match (sibling_fits, &parent, to.last()) {
        (true, Some(parent), Some(index)) => {
            with_node(doc, parent, |node| how_to_join(node, *index, &part))?
        }
        _ => Joins::Apart,
    };
    if let (false, Some(parent), Some(index)) = (joins == Joins::Apart, &parent, to.last()) {
        let at = if side.after() { index + 1 } else { *index };
        return with_node(doc, parent, |node| {
            let list = children(node)?;
            if *index >= list.len() {
                return Err(format!("no part {index} there"));
            }
            set_spacing_like(&mut part, list, *index);
            // Why formatted: plain insert overwrites the spacing just copied.
            list.insert_formatted(at, Value::InlineTable(part));
            if joins == Joins::Resizable {
                // Why ids: a dragged size is kept under its part's id.
                for part in list.iter_mut().filter_map(Value::as_inline_table_mut) {
                    give_id(part, &mut taken);
                }
                node.insert("resizable", Item::Value(Value::from(true)));
            }
            Ok(())
        });
    }
    // Otherwise the part at `to` and the new one share a new container in
    // its place, which takes over the place's size.
    let mut target = match &parent {
        Some(_) => clone_node(doc, to)?,
        None => with_node(doc, &[], |node| as_inline(node))?,
    };
    let mut wrapper = InlineTable::new();
    match side {
        Side::Center => {
            wrapper.insert("type", Value::from("stack"));
            // Why the target's id in a stack: the new stack is the tab now,
            // and the outer stack's `active` names it by that id.
            let id = match target.remove("id") {
                Some(id) if parent_kind.as_deref() == Some("stack") => id,
                kept => {
                    if let Some(id) = kept {
                        target.insert("id", id);
                    }
                    Value::from(fresh_id("tabs", &mut taken).as_str())
                }
            };
            wrapper.insert("id", id);
            // Why tabs: a stack without them shows one part and gives no
            // way to reach the other.
            wrapper.insert("tabs", Value::from(true));
            give_id(&mut target, &mut taken);
        }
        _ => {
            let axis = if side.axis() == Some(Axis::Row) {
                "row"
            } else {
                "column"
            };
            wrapper.insert("type", Value::from(axis));
        }
    }
    for key in PLACE_KEYS {
        if let Some(value) = target.remove(key) {
            wrapper.insert(key, value);
        }
    }
    let resizes = can_resize(side.axis(), [&target, &part].into_iter());
    if resizes {
        wrapper.insert("resizable", Value::from(true));
    }
    // Why the target's id moves out: the wrapper takes the target's place
    // and size, and the id is what names that size, both for the boundary
    // beside it and for a size a client saved. In a stack the wrapper is
    // the tab now, and the stack's `active` names it by that id. Why a
    // stack elsewhere keeps its own: commands name it to switch its layer.
    if !wrapper.contains_key("id") {
        let in_stack = parent_kind.as_deref() == Some("stack");
        let named = target
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind == "stack");
        match target.remove("id") {
            Some(id) if in_stack || !named => {
                wrapper.insert("id", id);
            }
            kept => {
                if let Some(id) = kept {
                    target.insert("id", id);
                }
                give_id(&mut wrapper, &mut taken);
            }
        }
    }
    // Why after the wrapper took the target's id: the target needs another.
    if resizes {
        give_id(&mut target, &mut taken);
        give_id(&mut part, &mut taken);
    }
    // Why the target's comments go: they stay before the new container,
    // which takes the target's place and its spacing.
    target.decor_mut().set_prefix("");
    let indent = indent_of(doc, to)?;
    let inner = format!("{indent}  ");
    let mut pair = [target, part];
    if !side.after() {
        pair.reverse();
    }
    let mut list = Array::new();
    for mut child in pair {
        let prefix = spacing(Some(&inner), &child);
        child.decor_mut().set_prefix(prefix);
        child.decor_mut().set_suffix("");
        // Why formatted: plain push overwrites the spacing just set.
        list.push_formatted(Value::InlineTable(child));
    }
    list.set_trailing(format!("\n{indent}"));
    list.set_trailing_comma(true);
    wrapper.insert("children", Value::Array(list));
    replace(doc, to, wrapper)
}

/// The spaces before a part's own line, to indent the parts put inside it.
fn indent_of(doc: &mut DocumentMut, path: &[usize]) -> Result<String, String> {
    let Some((index, parent)) = path.split_last() else {
        return Ok(String::new());
    };
    with_node(doc, parent, |node| {
        let prefix = children(node)?
            .get(*index)
            .and_then(|value| value.decor().prefix())
            .and_then(|prefix| prefix.as_str())
            .unwrap_or("");
        Ok(prefix
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .chars()
            .take_while(|c| *c == ' ')
            .collect())
    })
}

/// Indents the lists inside `part` for a part that now starts at `indent`,
/// as a part moved up a level must be. A list on one line stays so.
fn reindent(part: &mut InlineTable, indent: &str) {
    let Some(Value::Array(list)) = part.get_mut("children") else {
        return;
    };
    let one_line = !list.trailing().as_str().unwrap_or("").contains('\n')
        && list.iter().all(|child| {
            !child
                .decor()
                .prefix()
                .and_then(|prefix| prefix.as_str())
                .unwrap_or("")
                .contains('\n')
        });
    if one_line {
        return;
    }
    let inner = format!("{indent}  ");
    for child in list.iter_mut() {
        if let Value::InlineTable(child) = child {
            let prefix = spacing(Some(&inner), child);
            child.decor_mut().set_prefix(prefix);
            reindent(child, &inner);
        }
    }
    list.set_trailing(format!("\n{indent}"));
}

/// Gives `part` the spacing of the part at `index`, so a list written one
/// part a line stays so.
fn set_spacing_like(part: &mut InlineTable, list: &Array, index: usize) {
    let Some(sibling) = list.get(index) else {
        return;
    };
    let theirs = sibling
        .decor()
        .prefix()
        .and_then(|prefix| prefix.as_str())
        .unwrap_or(" ");
    // Why only the indent: the sibling's comments are its own.
    let indent = theirs.rfind('\n').map(|at| &theirs[at + 1..]);
    let prefix = spacing(indent, part);
    part.decor_mut().set_prefix(prefix);
    part.decor_mut().set_suffix("");
}

/// The spacing before `part` in a list indented by `indent` (`None` for a
/// list on one line): the part's own comments, each on its own line, then
/// the indent.
fn spacing(indent: Option<&str>, part: &InlineTable) -> String {
    let own = part
        .decor()
        .prefix()
        .and_then(|prefix| prefix.as_str())
        .unwrap_or("");
    let comments: Vec<&str> = own
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .collect();
    match indent {
        Some(indent) => {
            let mut out = String::from("\n");
            for comment in comments {
                out.push_str(&format!("{indent}{comment}\n"));
            }
            out.push_str(indent);
            out
        }
        // Why a line break: a comment runs to the end of its line.
        None if !comments.is_empty() => format!("\n{}\n", comments.join("\n")),
        None => " ".into(),
    }
}

/// Every `id` in the file.
/// Every `id` in `value`, into `out`.
fn value_ids(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::InlineTable(table) => {
            for (key, value) in table.iter() {
                if key == "id" {
                    if let Some(id) = value.as_str() {
                        out.push(id.to_string());
                    }
                }
                value_ids(value, out);
            }
        }
        Value::Array(list) => list.iter().for_each(|value| value_ids(value, out)),
        _ => {}
    }
}

fn ids(doc: &DocumentMut) -> Vec<String> {
    fn walk_item(item: &Item, out: &mut Vec<String>) {
        match item {
            Item::Table(table) => {
                for (key, item) in table.iter() {
                    if key == "id" {
                        if let Some(id) = item.as_str() {
                            out.push(id.to_string());
                        }
                    }
                    walk_item(item, out);
                }
            }
            Item::ArrayOfTables(tables) => tables
                .iter()
                .for_each(|table| walk_item(&Item::Table(table.clone()), out)),
            Item::Value(value) => value_ids(value, out),
            Item::None => {}
        }
    }
    let mut out = Vec::new();
    walk_item(doc.as_item(), &mut out);
    out
}

/// Gives `part` an id if it has none, from its view's name. Why: a stack's
/// children need ids for its tabs.
fn give_id(part: &mut InlineTable, taken: &mut Vec<String>) {
    if part.get("id").is_some() {
        return;
    }
    let base = part
        .get("view")
        .and_then(Value::as_str)
        .map(|view| view.rsplit([':', '.']).next().unwrap_or(view).to_string())
        .or_else(|| part.get("type").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "part".into());
    let id = fresh_id(&base, taken);
    part.insert("id", Value::from(id.as_str()));
}

fn fresh_id(base: &str, taken: &mut Vec<String>) -> String {
    let id = std::iter::once(base.to_string())
        .chain((2..).map(|n| format!("{base}-{n}")))
        .find(|id| !taken.contains(id))
        .unwrap_or_else(|| base.to_string());
    taken.push(id.clone());
    id
}

/// The views an edit can add for `client`: the built-in ones it draws,
/// then every plugin view a known layout places.
pub fn addable_views(
    store: &super::store::LayoutStore,
    client: super::model::Client,
) -> Vec<String> {
    let mut out: Vec<String> = super::model::BuiltinView::ALL
        .into_iter()
        .filter(|view| view.drawn_by(client))
        .map(|view| ViewRef::Builtin(view).name())
        .collect();
    for choice in store.choices() {
        let Some(Ok(layout)) = store.get(&choice.name) else {
            continue;
        };
        for node in layout.every_node() {
            if let NodeKind::Slot(view @ ViewRef::Plugin { .. }, _) = &node.kind {
                let name = view.name();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out
}

/// A layout file under edit: each change is written to it at once, and
/// undone only while the file still holds what this editor wrote.
#[derive(Clone, Debug)]
pub struct EditFile {
    pub file: std::path::PathBuf,
    /// What this editor last wrote, to tell an outside change from ours.
    written: String,
    /// The texts before each of our changes, the latest last.
    undo: Vec<String>,
}

impl EditFile {
    pub fn open(file: std::path::PathBuf) -> Result<Self, String> {
        let written = std::fs::read_to_string(&file)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        Ok(Self {
            file,
            written,
            undo: Vec::new(),
        })
    }

    /// Makes `edit` to the file. Refused when the file changed outside this
    /// editor: the edit names parts by place, and the places drawn may no
    /// longer be the file's. The refusal takes the file as it is now, so
    /// the next edit, made on the layout drawn from it, goes through.
    pub fn change(&mut self, edit: &Edit) -> Result<(), String> {
        let before = std::fs::read_to_string(&self.file)
            .map_err(|error| format!("{}: {error}", self.file.display()))?;
        if before != self.written {
            // Why the undo goes: going back would undo their change too.
            self.undo.clear();
            self.written = before;
            return Err(format!(
                "{} changed outside this edit; try again on the layout drawn now",
                self.file.display()
            ));
        }
        let after = apply(&before, edit)?;
        write_whole(&self.file, &after)?;
        self.undo.push(before);
        self.written = after;
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Puts back the text before our last change. Refused, and the undo
    /// forgotten, when the file changed outside this editor.
    pub fn undo(&mut self) -> Result<(), String> {
        let Some(previous) = self.undo.last().cloned() else {
            return Err("nothing to undo".into());
        };
        let current = std::fs::read_to_string(&self.file)
            .map_err(|error| format!("{}: {error}", self.file.display()))?;
        if current != self.written {
            // Why take their text: the layout is drawn from it next, and
            // the next edit is made on that.
            self.undo.clear();
            self.written = current;
            return Err(format!("{} changed outside this edit", self.file.display()));
        }
        write_whole(&self.file, &previous)?;
        self.undo.pop();
        self.written = previous;
        Ok(())
    }
}

/// Writes `text` to `file` whole: a reader never sees half of it.
fn write_whole(file: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    // Why a new name each time, made only if absent: two clients open on
    // the same layouts folder can save the same layout at once, and neither
    // may write into the other's file before it moves. Why `.tmp` last: the folder scan
    // reads `*.toml` only.
    let temporary = file.with_extension(format!(
        "toml.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // Why the old file's permissions: a new file takes the umask's, and a
    // private layout must not become readable by others. Why Unix only: on
    // Windows they are a read-only flag, which would leave the temporary
    // file undeletable when the rename fails.
    #[cfg(unix)]
    let permissions = std::fs::metadata(file).ok().map(|meta| meta.permissions());
    #[cfg(not(unix))]
    let permissions: Option<std::fs::Permissions> = None;
    // Why made private: the text is in it before its permissions are set,
    // and a private layout must not be readable even for that moment.
    let written = crate::platform::create_private_state_file(&temporary)
        .and_then(|mut out| out.write_all(text.as_bytes()))
        .and_then(|()| match permissions {
            Some(permissions) => std::fs::set_permissions(&temporary, permissions),
            None => Ok(()),
        });
    if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, file)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(failed(error));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
