//! The limits on a tree, and what changed between two of them (§7, §8).

use crate::element::{ActionName, Element, Role};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fmt,
};

/// Limits that hold whatever the terminal advertises (§14).
const MAX_DEPTH: usize = 64;
/// The most children an element can have.
const MAX_CHILDREN: usize = 2000;
/// The longest label, description or name, in bytes.
const MAX_TEXT: usize = 1024;
/// The longest value, in bytes.
const MAX_VALUE: usize = 16 * 1024;
/// The most custom actions on one element.
const MAX_CUSTOM_ACTIONS: usize = 16;

/// A program's whole interface, as it is on screen now.
#[derive(Clone, Debug)]
pub struct Tree {
    /// The outermost element.
    pub root: Element,
    /// The key of the element the user's attention is on. The root stands in
    /// for one that isn't in the tree.
    pub focus: String,
    /// The part of the screen an inline program draws in, which bounds are
    /// relative to. `None` for a fullscreen program.
    pub region: Option<Region>,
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

/// Makes an element's text fit the limits (§14) and the rules on it (§13.1).
/// Leaves its children out.
fn cleaned(element: &Element) -> Element {
    let text = |text: &Option<String>| text.as_ref().map(|text| clean(text, MAX_TEXT, false));
    let lines =
        element.multiline || matches!(element.role, Role::Document | Role::Code | Role::Log);
    let mut custom_actions = element.custom_actions.clone();
    custom_actions.truncate(MAX_CUSTOM_ACTIONS);
    for action in &mut custom_actions {
        action.label = clean(&action.label, MAX_TEXT, false);
    }
    Element {
        key: element.key.clone(),
        children: Vec::new(),
        label: text(&element.label),
        description: text(&element.description),
        placeholder: text(&element.placeholder),
        value: element
            .value
            .as_ref()
            .filter(|_| !element.protected) // never sent (§13.3)
            .map(|value| clean(value, MAX_VALUE, lines)),
        actions: element.actions.clone(),
        custom_actions,
        ..*element
    }
}

/// Replaces each control character with a space, and cuts the text to size
/// without splitting a character.
fn clean(text: &str, limit: usize, lines: bool) -> String {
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

/// Why a tree can't be sent. These are bugs in the program: the terminal would
/// turn the tree down too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// It's nested too deeply.
    TooDeep,
    /// It has more nodes than the terminal takes.
    TooManyNodes,
    /// An element has too many children.
    TooManyChildren,
    /// Two elements have the same key.
    DuplicateKey,
    /// The update is larger than the terminal takes.
    TooLarge,
    /// It can't be written as JSON.
    Json,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooDeep => "the tree is more than 64 levels deep",
            Self::TooManyNodes => "the tree has more nodes than the terminal takes",
            Self::TooManyChildren => "an element has more than 2000 children",
            Self::DuplicateKey => "two elements have the same key",
            Self::TooLarge => "the update is larger than the terminal takes",
            Self::Json => "the tree can't be written as JSON",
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
        if self.ids.len() > 4096 + 4 * current.nodes.len() {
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
        let root = ids.get(&tree.root.key);
        let mut compiled = Self {
            root,
            focus: root,
            nodes: HashMap::new(),
            order: Vec::new(),
            region: serde_json::to_string(&tree.region).map_err(|_| Error::Json)?,
        };
        let mut placed = HashSet::from([tree.root.key.as_str()]);
        let mut waiting = vec![(&tree.root, 1)];
        while let Some((element, depth)) = waiting.pop() {
            let children = &element.children;
            if depth > MAX_DEPTH {
                return Err(Error::TooDeep);
            }
            if children.len() > MAX_CHILDREN {
                return Err(Error::TooManyChildren);
            }
            if !children.iter().all(|child| placed.insert(&child.key)) {
                return Err(Error::DuplicateKey);
            }
            if placed.len() > max_nodes {
                return Err(Error::TooManyNodes);
            }
            waiting.extend(children.iter().rev().map(|child| (child, depth + 1)));

            let id = ids.get(&element.key);
            if element.key == tree.focus {
                compiled.focus = id;
            }
            let mut element = cleaned(element);
            if !actions {
                element.actions.clear();
                element.custom_actions.clear();
            }
            let wire = Wire {
                id,
                children: children.iter().map(|child| ids.get(&child.key)).collect(),
                element: &element,
            };
            let node = Node {
                json: serde_json::to_string(&wire).map_err(|_| Error::Json)?,
                key: element.key,
                actions: element.actions,
                custom_actions: element.custom_actions.iter().map(|a| a.id).collect(),
            };
            compiled.nodes.insert(id, node);
            compiled.order.push(id);
        }
        ids.forget(&compiled);
        Ok(compiled)
    }

    /// The payload of an update that stands on its own.
    pub(crate) fn full(&self, name: &str, seq: u64) -> Result<String, Error> {
        let name = serde_json::to_string(&clean(name, MAX_TEXT, false)).map_err(|_| Error::Json)?;
        let nodes: Vec<&str> = self.order.iter().map(|id| &*self.nodes[id].json).collect();
        Ok(format!(
            r#"{{"seq":{seq},"full":true,"root":{},"focus":{},"name":{name},"region":{},"nodes":[{}]}}"#,
            self.root,
            self.focus,
            self.region,
            nodes.join(",")
        ))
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
        let region = self.region != old.region;
        if nodes.is_empty() && self.root == old.root && self.focus == old.focus && !region {
            return None;
        }
        let region = if region {
            format!(r#""region":{},"#, self.region)
        } else {
            String::new()
        };
        let json = format!(
            r#"{{"seq":{seq},"root":{},"focus":{},{region}"nodes":[{}]}}"#,
            self.root,
            self.focus,
            nodes.join(",")
        );
        Some((json, nodes.len() == self.order.len()))
    }

    /// The key of the element with this id, if it listed the action. Terminals
    /// aren't meant to send others, so one that does is ignored.
    pub(crate) fn accepts(&self, id: u32, action: ActionName, custom: Option<u16>) -> Option<&str> {
        let node = self.nodes.get(&id)?;
        let listed = if action == ActionName::Custom {
            custom.is_some_and(|custom| node.custom_actions.contains(&custom))
        } else {
            node.actions.contains(&action)
        };
        listed.then_some(&*node.key)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::element::CustomAction;

    /// A list of options named after their places, the first of them focused.
    pub(crate) fn list(labels: &[&str]) -> Tree {
        let options = labels.iter().enumerate().map(|(i, label)| Element {
            role: Role::Option,
            label: Some((*label).into()),
            actions: vec![ActionName::Click],
            ..Element::new(format!("option {i}"))
        });
        Tree {
            root: Element {
                role: Role::Listbox,
                children: options.collect(),
                ..Element::new("list")
            },
            focus: "option 0".into(),
            region: None,
        }
    }

    #[test]
    fn sends_only_what_changed() {
        let mut ids = Ids::default();
        let one = Compiled::new(&list(&["a", "b", "c"]), &mut ids, 2000, true).unwrap();
        assert_eq!(
            one.full("t", 1).unwrap(),
            concat!(
                r#"{"seq":1,"full":true,"root":1,"focus":2,"name":"t","region":null,"nodes":["#,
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
                    r#"{"seq":2,"root":1,"focus":2,"nodes":["#,
                    r#"{"id":3,"role":"option","label":"B","actions":["click"]}]}"#
                )
                .into(),
                false
            )
        );
        assert_eq!(two.since(&two, 3), None);
        assert_eq!(two.accepts(3, ActionName::Click, None), Some("option 1"));
        assert_eq!(two.accepts(1, ActionName::Click, None), None);
        assert_eq!(two.accepts(9, ActionName::Click, None), None);
    }

    #[test]
    fn sends_bounds_and_their_changes() {
        let mut ids = Ids::default();
        let mut tree = list(&["a"]);
        tree.root.children[0].bounds = Some([2, 0, 10, 1]);
        let one = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert!(
            one.full("t", 1)
                .unwrap()
                .contains(r#""label":"a","actions":["click"],"bounds":[2,0,10,1]}"#)
        );
        tree.root.children[0].bounds = Some([2, 1, 10, 1]);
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
            r#"{"seq":3,"root":1,"focus":2,"region":{"rows":5,"cursor":0},"nodes":[]}"#
        );
        tree.region = Some(Region {
            rows: 5,
            cursor: None,
        });
        let cursor_at_end = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        assert!(
            cursor_at_end
                .full("t", 4)
                .unwrap()
                .contains(r#""region":{"rows":5},"#)
        );
    }

    #[test]
    fn offers_no_actions_when_none_can_be_delivered() {
        let compiled = Compiled::new(&list(&["a"]), &mut Ids::default(), 2000, false).unwrap();
        assert!(!compiled.full("test", 1).unwrap().contains("actions"));
        assert!(compiled.accepts(2, ActionName::Click, None).is_none());
    }

    #[test]
    fn accepts_only_its_own_custom_actions() {
        let mut tree = list(&["a"]);
        tree.root.custom_actions = vec![CustomAction {
            id: 4,
            label: "Clear".into(),
        }];
        let compiled = Compiled::new(&tree, &mut Ids::default(), 2000, true).unwrap();
        let accepts = |custom| compiled.accepts(1, ActionName::Custom, custom);
        assert_eq!(accepts(Some(4)), Some("list"));
        assert_eq!(accepts(Some(5)), None);
        assert_eq!(accepts(None), None);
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

        let mut repeated = list(&["a"]);
        repeated.root.children[0].children = vec![Element::new("list")];
        assert_eq!(compile(&repeated), Err(Error::DuplicateKey));

        let mut deep = Element::new("0");
        for key in 1..65 {
            deep = Element {
                children: vec![deep],
                ..Element::new(key.to_string())
            };
        }
        let deep = Tree {
            root: deep,
            focus: String::new(),
            region: None,
        };
        let compiled = Compiled::new(&deep, &mut Ids::default(), 2000, true);
        assert_eq!(compiled.map(|_| ()), Err(Error::TooDeep));
    }

    #[test]
    fn cleans_text() {
        assert_eq!(clean("a\tb\nc\u{1b}", 100, false), "a b c ");
        assert_eq!(clean("a\tb\nc\u{1b}", 100, true), "a\tb\nc ");
        assert_eq!(clean("ééééé", 9, false), "ééé…");
        let secret = Element {
            role: Role::Textbox,
            value: Some("hunter2".into()),
            protected: true,
            ..Element::new("password")
        };
        assert_eq!(cleaned(&secret).value, None);
    }
}
