//! The limits on a tree, and what changed between two of them (§7, §8).

use crate::{
    client::ActionKind,
    element::{ActionName, Element, Role, Selection},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    fmt::{self, Write as _},
};

/// Limits that hold whatever the terminal advertises (§13).
const MAX_DEPTH: usize = 64;
/// The most children an element can have.
const MAX_CHILDREN: usize = 2000;
/// The longest label, description or name, in bytes.
pub(crate) const MAX_TEXT: usize = 1024;
/// The longest value, in bytes.
const MAX_VALUE: usize = 16 * 1024;
/// The most custom actions on one element.
const MAX_CUSTOM_ACTIONS: usize = 16;

/// A program's whole interface, as it is on screen now.
#[derive(Clone, Debug)]
pub struct Tree {
    /// The outermost element.
    pub root: Element,
    /// The key of the element the user's attention is on. Empty, or missing
    /// from the tree, means the root.
    pub focus: String,
    /// The part of the screen an inline program draws in, which bounds are
    /// relative to. `None` for a fullscreen program.
    pub region: Option<Region>,
    /// Whether the tree stands in for the terminal's text or adds to it.
    pub presentation: Presentation,
}

impl Default for Tree {
    /// A fullscreen program's tree, with nothing in it.
    fn default() -> Self {
        Self {
            root: Element::new(Role::Generic, ""),
            focus: String::new(),
            region: None,
            presentation: Presentation::default(),
        }
    }
}

/// What a tree does to the terminal's own text (§11.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Presentation {
    /// The tree stands in for the text, for fullscreen programs.
    #[default]
    Replace,
    /// The tree adds to the text, for programs that are mostly output.
    Supplement,
}

/// The rows of the screen that an inline program draws in (§7.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Region {
    /// How many rows.
    pub rows: u16,
    /// Which of them the cursor is on once a frame is drawn, from 0. `None`
    /// means the last one, where most inline programs leave it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u16>,
}

/// Whether an element's value can have more than one line.
fn has_lines(element: &Element) -> bool {
    element.multiline || matches!(element.role, Role::Document | Role::Code | Role::Log)
}

/// An element as it's sent, with text that fits the limits (§13) and the rules
/// on it (§12.1). Leaves its children and relationships out.
pub(crate) fn cleaned(element: &Element) -> Element {
    let text = |text: &Option<String>| {
        let text = text.as_ref().filter(|text| !text.is_empty());
        text.map(|text| clean(text, MAX_TEXT, false))
    };
    let count = |number: Option<usize>| number.filter(|number| *number > 0);
    // JSON has no others.
    let finite = |number: Option<f64>| number.filter(|number| number.is_finite());
    let mut custom_actions = element.custom_actions.clone();
    custom_actions.retain(|action| action.id != 0); // from 1 (§9.2)
    custom_actions.truncate(MAX_CUSTOM_ACTIONS);
    for action in &mut custom_actions {
        action.label = clean(&action.label, MAX_TEXT, false);
    }
    let value = element
        .value
        .as_ref()
        .filter(|_| !element.secret) // never sent (§12.3)
        .map(|value| clean(value, MAX_VALUE, has_lines(element)));
    // Offsets are in code points, and can't go past the end (§7.8).
    let length = value.as_deref().map_or(0, |value| value.chars().count());
    let selection = element
        .selection
        .filter(|_| !element.secret)
        .map(|selection| Selection {
            anchor: selection.anchor.min(length),
            focus: selection.focus.min(length),
        });
    Element {
        key: element.key.clone(),
        children: Vec::new(),
        label: text(&element.label),
        description: text(&element.description),
        placeholder: text(&element.placeholder),
        lang: text(&element.lang),
        value,
        selection,
        actions: element.actions.clone(),
        custom_actions,
        labelled_by: Vec::new(),
        described_by: Vec::new(),
        controls: Vec::new(),
        active_descendant: None,
        num: finite(element.num),
        min: finite(element.min),
        max: finite(element.max),
        step: finite(element.step),
        pos: count(element.pos),
        size: count(element.size),
        level: count(element.level),
        rows: count(element.rows),
        cols: count(element.cols),
        ..*element
    }
}

/// A value as JSON.
pub(crate) fn json(value: &impl Serialize) -> String {
    // It only fails for maps with odd keys and for impls that fail themselves,
    // and nothing in a tree is either.
    serde_json::to_string(value).expect("a tree can be written as JSON")
}

/// A region that terminals take (§8.6). One without rows is no region, and a
/// cursor outside it is on the last row.
fn bounded(region: Region) -> Option<Region> {
    let cursor = region.cursor.filter(|cursor| *cursor < region.rows);
    (region.rows > 0).then_some(Region { cursor, ..region })
}

/// Replaces each control character with a space, and cuts the text to size
/// without splitting a character.
pub(crate) fn clean(text: &str, limit: usize, lines: bool) -> String {
    const ELLIPSIS: char = '…';
    let mut text: String = text
        .chars()
        .map(|c| match c {
            '\n' | '\t' if lines => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    if text.len() > limit {
        let mut cut = limit - ELLIPSIS.len_utf8();
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push(ELLIPSIS);
    }
    text
}

/// Why a tree can't be sent. All but [`Error::Write`] are bugs in the program:
/// the terminal would turn the tree down too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// It's nested too deeply.
    TooDeep,
    /// It has more nodes than the terminal takes.
    TooManyNodes,
    /// An element has too many children.
    TooManyChildren,
    /// The update is larger than the terminal takes.
    TooLarge,
    /// The terminal can't be written to.
    Write,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooDeep => "the tree is more than 64 levels deep",
            Self::TooManyNodes => "the tree has more nodes than the terminal takes",
            Self::TooManyChildren => "an element has more than 2000 children",
            Self::TooLarge => "the update is larger than the terminal takes",
            Self::Write => "the terminal can't be written to",
        })
    }
}

impl std::error::Error for Error {}

/// A node as it goes on the wire.
#[derive(Serialize)]
struct Wire<'a> {
    id: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<u32>,
    #[serde(flatten)]
    element: &'a Element,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labelled_by: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    described_by: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    controls: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_descendant: Option<u32>,
}

/// Gives elements node ids, which stay the same for as long as their keys do.
#[derive(Debug, Default)]
pub(crate) struct Ids {
    /// The ids given out.
    ids: HashMap<String, u32>,
    /// The last one.
    last: u32,
}

impl Ids {
    fn get(&mut self, key: &str) -> u32 {
        if let Some(id) = self.ids.get(key) {
            return *id;
        }
        self.last += 1; // from 1, because 0 is reserved (§7.2)
        self.ids.insert(key.to_owned(), self.last);
        self.last
    }

    /// Drops ids that have been gone a while, so scrolling through a long
    /// history doesn't keep every row of it.
    fn forget(&mut self, current: &Compiled) {
        if self.ids.len() >= 4096 + 4 * current.nodes.len() {
            self.ids.retain(|_, id| current.nodes.contains_key(id));
        }
    }
}

/// A node that's ready to compare and send.
#[derive(Debug)]
struct Node {
    /// The element's key.
    key: String,
    /// The node as JSON.
    json: String,
    /// The actions it accepts.
    actions: Vec<ActionName>,
    /// The custom actions it accepts.
    custom_actions: Vec<u16>,
    /// Whether its value can have more than one line.
    lines: bool,
}

/// An element that has been given its id.
struct Placed<'a> {
    element: &'a Element,
    /// The element's own key, or the one it gets for its place.
    key: String,
    id: u32,
    children: Vec<u32>,
}

/// Gives `element` and everything inside it ids, parents first, and returns its
/// own. `fallback` is its key if it doesn't have one.
fn place<'a>(
    element: &'a Element,
    fallback: &str,
    depth: usize,
    max_nodes: usize,
    ids: &mut Ids,
    placed: &mut HashMap<String, u32>,
    all: &mut Vec<Placed<'a>>,
) -> Result<u32, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::TooDeep);
    }
    if element.children.len() > MAX_CHILDREN {
        return Err(Error::TooManyChildren);
    }
    if placed.len() >= max_nodes {
        return Err(Error::TooManyNodes);
    }
    // A second element with a key is named after its place, so that the rest of
    // the tree still gets through.
    let mut key = if element.key.is_empty() || placed.contains_key(&element.key) {
        fallback.to_owned()
    } else {
        element.key.clone()
    };
    while placed.contains_key(&key) {
        key.push('\0');
    }
    let id = ids.get(&key);
    placed.insert(key.clone(), id);
    let index = all.len();
    all.push(Placed {
        element,
        key: key.clone(),
        id,
        children: Vec::new(),
    });
    let mut children = Vec::with_capacity(element.children.len());
    for (index, child) in element.children.iter().enumerate() {
        let fallback = format!("{key}\0/{index}");
        children.push(place(
            child,
            &fallback,
            depth + 1,
            max_nodes,
            ids,
            placed,
            all,
        )?);
    }
    all[index].children = children;
    Ok(id)
}

/// A tree with node ids, ready to compare and send.
#[derive(Debug)]
pub(crate) struct Compiled {
    /// The root's id.
    root: u32,
    /// The focused node's id.
    focus: u32,
    /// The nodes by id.
    nodes: HashMap<u32, Node>,
    /// The ids, parents first.
    order: Vec<u32>,
    /// The region as JSON, `null` for none.
    region: String,
    /// The presentation as JSON.
    presentation: String,
}

impl Compiled {
    /// Gives `tree` ids and checks it against the limits. Without `actions`,
    /// elements offer none, because nothing could deliver them.
    pub(crate) fn new(
        tree: &Tree,
        ids: &mut Ids,
        max_nodes: usize,
        actions: bool,
    ) -> Result<Self, Error> {
        // Every element first, because relationships can point forwards.
        let mut placed = HashMap::new();
        let mut all = Vec::new();
        let root = place(
            &tree.root,
            "\0root",
            1,
            max_nodes,
            ids,
            &mut placed,
            &mut all,
        )?;
        let mut compiled = Self {
            root,
            focus: placed.get(&tree.focus).copied().unwrap_or(root),
            nodes: HashMap::new(),
            order: Vec::new(),
            region: json(&tree.region.and_then(bounded)),
            presentation: json(&tree.presentation),
        };

        // Keys of elements that aren't in the tree are left out.
        let related = |keys: &[String]| -> Vec<u32> {
            keys.iter()
                .filter_map(|key| placed.get(key).copied())
                .collect()
        };
        for Placed {
            element: original,
            key,
            id,
            children,
        } in all
        {
            let labelled_by = related(&original.labelled_by);
            let described_by = related(&original.described_by);
            let controls = related(&original.controls);
            let active_descendant = original.active_descendant.as_ref();
            let active_descendant = active_descendant.and_then(|key| placed.get(key).copied());
            let mut element = cleaned(original);
            if !actions {
                element.actions.clear();
                element.custom_actions.clear();
            }
            let wire = Wire {
                id,
                children,
                element: &element,
                labelled_by,
                described_by,
                controls,
                active_descendant,
            };
            let node = Node {
                json: json(&wire),
                key,
                actions: element.actions,
                custom_actions: element.custom_actions.iter().map(|a| a.id).collect(),
                lines: has_lines(original),
            };
            compiled.nodes.insert(id, node);
            compiled.order.push(id);
        }
        ids.forget(&compiled);
        Ok(compiled)
    }

    /// The payload of an update that stands on its own.
    pub(crate) fn full(&self, name: &str, seq: u64) -> String {
        let name = json(&clean(name, MAX_TEXT, false));
        let nodes: Vec<&str> = self.order.iter().map(|id| &*self.nodes[id].json).collect();
        format!(
            r#"{{"seq":{seq},"full":true,"root":{},"focus":{},"name":{name},"presentation":{},"region":{},"nodes":[{}]}}"#,
            self.root,
            self.focus,
            self.presentation,
            self.region,
            nodes.join(",")
        )
    }

    /// The payload of an update from an earlier tree to this one, and whether
    /// it has every node. `None` if nothing changed. Nodes that have gone are
    /// left for the terminal to notice (§8.3).
    pub(crate) fn since(&self, old: &Self, seq: u64) -> Option<(String, bool)> {
        let nodes: Vec<&str> = self
            .order
            .iter()
            .filter(|id| old.nodes.get(id).map(|n| &n.json) != Some(&self.nodes[id].json))
            .map(|id| &*self.nodes[id].json)
            .collect();
        let mut json = format!(r#"{{"seq":{seq}"#);
        let unchanged = json.len();
        if self.root != old.root {
            let _ = write!(json, r#","root":{}"#, self.root);
        }
        if self.focus != old.focus {
            let _ = write!(json, r#","focus":{}"#, self.focus);
        }
        if self.presentation != old.presentation {
            let _ = write!(json, r#","presentation":{}"#, self.presentation);
        }
        if self.region != old.region {
            let _ = write!(json, r#","region":{}"#, self.region);
        }
        if !nodes.is_empty() {
            let _ = write!(json, r#","nodes":[{}]"#, nodes.join(","));
        }
        if json.len() == unchanged {
            return None;
        }
        json.push('}');
        Some((json, nodes.len() == self.order.len()))
    }

    /// The key of the element with this id, if it listed the action. Terminals
    /// aren't meant to send others, so one that does is ignored.
    pub(crate) fn accepts(&self, id: u32, action: &ActionKind) -> Option<&str> {
        let node = self.nodes.get(&id)?;
        let listed = match action {
            ActionKind::Custom(id) => node.custom_actions.contains(id),
            action => action
                .name()
                .is_some_and(|name| node.actions.contains(&name)),
        };
        listed.then_some(&*node.key)
    }

    /// Takes the control characters out of text for the program to put in an
    /// element, except for those that somebody could have typed into it.
    pub(crate) fn typed(&self, id: u32, text: &str) -> String {
        typed(text, self.nodes.get(&id).is_some_and(|node| node.lines))
    }
}

/// Text without control characters, except for line breaks and tabs if it can
/// have `lines`.
pub(crate) fn typed(text: &str, lines: bool) -> String {
    text.chars()
        .filter(|c| !c.is_control() || (lines && matches!(c, '\n' | '\t')))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::element::{Bounds, CustomAction};

    /// A list of options named after their places, the first of them focused.
    pub(crate) fn list(labels: &[&str]) -> Tree {
        let options = labels.iter().enumerate().map(|(i, label)| Element {
            label: Some((*label).into()),
            actions: vec![ActionName::Click],
            ..Element::new(Role::Option, format!("option {i}"))
        });
        Tree {
            root: Element {
                children: options.collect(),
                ..Element::new(Role::Listbox, "list")
            },
            focus: "option 0".into(),
            region: None,
            presentation: Presentation::Replace,
        }
    }

    #[test]
    fn sends_only_what_changed() {
        let mut ids = Ids::default();
        let one = Compiled::new(&list(&["a", "b", "c"]), &mut ids, 2000, true).unwrap();
        assert_eq!(
            one.full("t", 1),
            concat!(
                r#"{"seq":1,"full":true,"root":1,"focus":2,"name":"t","presentation":"replace","region":null,"nodes":["#,
                r#"{"id":1,"children":[2,3,4],"role":"listbox"},"#,
                r#"{"id":2,"role":"option","label":"a","actions":["click"]},"#,
                r#"{"id":3,"role":"option","label":"b","actions":["click"]},"#,
                r#"{"id":4,"role":"option","label":"c","actions":["click"]}]}"#
            )
        );
        let two = Compiled::new(&list(&["a", "B", "c"]), &mut ids, 2000, true).unwrap();
        assert_eq!(
            two.since(&one, 2).unwrap(),
            (
                concat!(
                    r#"{"seq":2,"nodes":["#,
                    r#"{"id":3,"role":"option","label":"B","actions":["click"]}]}"#
                )
                .into(),
                false
            )
        );
        assert_eq!(two.since(&two, 3), None);
        assert_eq!(two.accepts(3, &ActionKind::Click), Some("option 1"));
        assert_eq!(two.accepts(1, &ActionKind::Click), None);
        assert_eq!(two.accepts(9, &ActionKind::Click), None);
    }

    #[test]
    fn sends_bounds_and_their_changes() {
        let mut ids = Ids::default();
        let mut tree = list(&["a"]);
        tree.root.children[0].bounds = Some(Bounds {
            col: 2,
            row: 0,
            cols: 10,
            rows: 1,
        });
        let one = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert!(
            one.full("t", 1)
                .contains(r#""label":"a","actions":["click"],"bounds":[2,0,10,1]}"#)
        );
        tree.root.children[0].bounds = Some(Bounds {
            col: 2,
            row: 1,
            cols: 10,
            rows: 1,
        });
        let two = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        let (update, _) = two.since(&one, 2).unwrap();
        assert!(update.contains(r#""bounds":[2,1,10,1]"#) && !update.contains("region"));

        tree.region = Some(Region {
            rows: 5,
            cursor: Some(0),
        });
        let inline = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert_eq!(
            inline.since(&two, 3).unwrap().0,
            r#"{"seq":3,"region":{"rows":5,"cursor":0}}"#
        );
        tree.region = Some(Region {
            rows: 5,
            cursor: None,
        });
        let cursor_at_end = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert!(
            cursor_at_end
                .full("t", 4)
                .contains(r#""region":{"rows":5},"#)
        );
    }

    #[test]
    fn offers_no_actions_when_none_can_be_delivered() {
        let compiled = Compiled::new(&list(&["a"]), &mut Ids::default(), 2000, false).unwrap();
        assert!(!compiled.full("test", 1).contains("actions"));
        assert!(compiled.accepts(2, &ActionKind::Click).is_none());
    }

    #[test]
    fn accepts_only_its_own_custom_actions() {
        let mut tree = list(&["a"]);
        tree.root.custom_actions = vec![CustomAction {
            id: 4,
            label: "Clear".into(),
        }];
        let compiled = Compiled::new(&tree, &mut Ids::default(), 2000, true).unwrap();
        let accepts = |action| compiled.accepts(1, &action);
        assert_eq!(accepts(ActionKind::Custom(4)), Some("list"));
        assert_eq!(accepts(ActionKind::Custom(5)), None);
        assert_eq!(accepts(ActionKind::Click), None);
    }

    #[test]
    fn writes_names_the_way_the_protocol_does() {
        let json = |role| serde_json::to_string(&role).unwrap();
        assert_eq!(json(Role::MenuItemCheckbox), r#""menuitemcheckbox""#);
        assert_eq!(json(Role::SpinButton), r#""spinbutton""#);
        let action = serde_json::to_string(&ActionName::ShowContextMenu).unwrap();
        assert_eq!(action, r#""show_context_menu""#);
    }

    #[test]
    fn refuses_trees_the_terminal_would() {
        let compile = |tree: &Tree| Compiled::new(tree, &mut Ids::default(), 3, true).map(|_| ());
        assert_eq!(compile(&list(&["a", "b"])), Ok(()));
        assert_eq!(compile(&list(&["a", "b", "c"])), Err(Error::TooManyNodes));

        let mut deep = Element::new(Role::Group, "0");
        for key in 1..65 {
            deep = Element {
                children: vec![deep],
                ..Element::new(Role::Group, key.to_string())
            };
        }
        let deep = Tree {
            root: deep,
            focus: String::new(),
            region: None,
            presentation: Presentation::Replace,
        };
        let compiled = Compiled::new(&deep, &mut Ids::default(), 2000, true);
        assert_eq!(compiled.map(|_| ()), Err(Error::TooDeep));
    }

    #[test]
    fn names_elements_without_a_key_after_their_place() {
        let mut tree = list(&["a", "b"]);
        for option in &mut tree.root.children {
            option.key.clear();
        }
        let mut ids = Ids::default();
        let one = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert_eq!(one.nodes.len(), 3);
        let two = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert_eq!(two.since(&one, 2), None);
    }

    #[test]
    fn names_elements_after_their_place_if_their_key_is_taken() {
        let mut tree = list(&["a", "b", "c"]);
        tree.root.children[2].key = "option 0".into();
        let mut ids = Ids::default();
        let one = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert_eq!(one.nodes.len(), 4);
        assert_eq!(one.focus, 2);
        assert_eq!(one.accepts(2, &ActionKind::Click), Some("option 0"));
        assert_eq!(one.accepts(4, &ActionKind::Click), Some("list\0/2"));
        let two = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert_eq!(two.since(&one, 2), None);
    }

    #[test]
    fn leaves_out_numbers_that_json_cant_have() {
        let mut tree = list(&["a"]);
        tree.root.num = Some(f64::NAN);
        tree.root.min = Some(0.5);
        tree.root.max = Some(f64::INFINITY);
        let compiled = Compiled::new(&tree, &mut Ids::default(), 2000, true).unwrap();
        let json = compiled.full("t", 1);
        assert!(json.contains(r#""min":0.5"#));
        assert!(!json.contains(r#""num""#) && !json.contains(r#""max""#));
    }

    #[test]
    fn takes_control_characters_out_of_values_set_from_outside() {
        let mut tree = list(&["a", "b"]);
        tree.root.children[1].multiline = true;
        let compiled = Compiled::new(&tree, &mut Ids::default(), 2000, true).unwrap();
        let value = "ls\n\t\u{1b}[2J\u{9b}rm\r";
        assert_eq!(compiled.typed(2, value), "ls[2Jrm");
        assert_eq!(compiled.typed(3, value), "ls\n\t[2Jrm");
    }

    #[test]
    fn sends_relationships_selections_and_presentation() {
        let mut tree = list(&["a", "b"]);
        tree.presentation = Presentation::Supplement;
        tree.root.labelled_by = vec!["option 1".into(), "gone".into()];
        tree.root.active_descendant = Some("option 0".into());
        tree.root.children[0].value = Some("héj".into());
        tree.root.children[0].selection = Some(Selection {
            anchor: 1,
            focus: 9,
        });
        tree.root.children[0].lang = Some("sv".into());
        tree.root.children[0].invalid = true;
        tree.root.children[1].custom_actions = vec![
            CustomAction {
                id: 0,
                label: "Zero".into(),
            },
            CustomAction {
                id: 1,
                label: "One".into(),
            },
        ];
        let compiled = Compiled::new(&tree, &mut Ids::default(), 2000, true).unwrap();
        let json = compiled.full("t", 1);
        assert!(json.contains(r#""presentation":"supplement""#));
        assert!(json.contains(r#""labelled_by":[3],"active_descendant":2"#));
        assert!(json.contains(r#""lang":"sv","#));
        assert!(json.contains(r#""invalid":true"#));
        assert!(json.contains(r#""selection":{"anchor":1,"focus":3}"#));
        assert!(json.contains(r#""custom_actions":[{"id":1,"label":"One"}]"#));
        let plain = Tree {
            presentation: Presentation::Replace,
            ..tree
        };
        let replaced = Compiled::new(&plain, &mut Ids::default(), 2000, true).unwrap();
        let (update, _) = replaced.since(&compiled, 2).unwrap();
        assert!(update.contains(r#""presentation":"replace""#));
    }

    /// Scrolling through a long history doesn't keep every row of it.
    #[test]
    fn forgets_ids_that_are_gone() {
        let mut ids = Ids::default();
        for row in 0..5000 {
            let tree = Tree {
                root: Element::new(Role::Row, format!("row {row}")),
                ..Tree::default()
            };
            Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        }
        assert!(ids.ids.len() < 4200);
        assert_eq!(ids.last, 5000);
    }

    #[test]
    fn refuses_an_element_with_too_many_children() {
        let mut tree = Tree::default();
        tree.root.children = vec![Element::new(Role::Generic, ""); MAX_CHILDREN + 1];
        let compiled = Compiled::new(&tree, &mut Ids::default(), 10_000, true);
        assert_eq!(compiled.map(|_| ()), Err(Error::TooManyChildren));
    }

    #[test]
    fn cleans_text() {
        assert_eq!(clean("a\tb\nc\u{1b}", 100, false), "a b c ");
        assert_eq!(clean("a\tb\nc\u{1b}", 100, true), "a\tb\nc ");
        assert_eq!(clean("ééééé", 9, false), "ééé…");
        let secret = Element {
            value: Some("hunter2".into()),
            secret: true,
            ..Element::new(Role::Textbox, "password")
        };
        assert_eq!(cleaned(&secret).value, None);
        let empty = Element {
            value: Some(String::new()),
            ..Element::new(Role::Textbox, "field")
        };
        assert!(
            serde_json::to_string(&cleaned(&empty))
                .unwrap()
                .contains(r#""value":"""#)
        );
    }
}
