//! Trees as text, for tests (§11.5).

use crate::{
    element::{Checked, Element},
    tree::Tree,
};
use serde::Serialize;

/// Writes a tree out for a test to compare, one element to a line, without a
/// terminal (§11.5):
///
/// ```text
/// group "Files"
///   option "main.rs" selected 1/2 [click] *
/// ```
///
/// The focus is marked with a star. Don't log the result: it has everything
/// that's on screen in it (§12.4).
#[must_use]
pub fn format(tree: &Tree) -> String {
    let mut lines = Vec::new();
    write(&tree.root, &tree.focus, 0, &mut lines);
    lines.join("\n")
}

fn write(element: &Element, focus: &str, depth: usize, lines: &mut Vec<String>) {
    let mut parts = vec![name(&element.role)];
    let mut text = |prefix: &str, text: Option<&str>| {
        parts.extend(text.map(|text| prefix.to_owned() + &json(&text)));
    };
    text("", element.label.as_deref().filter(|text| !text.is_empty()));
    let value = element.value.as_deref();
    text(
        "value=",
        value.map(|value| if element.protected { "" } else { value }),
    );
    let placeholder = element.placeholder.as_deref();
    text("placeholder=", placeholder.filter(|text| !text.is_empty()));
    if let Some(description) = element.description.as_ref().filter(|text| !text.is_empty()) {
        parts.push(format!("({description})"));
    }
    if element.selected == Some(true) {
        parts.push("selected".into());
    }
    if let Some(checked) = element.checked {
        let checked = match checked {
            Checked::False => "false",
            Checked::True => "true",
            Checked::Mixed => "mixed",
        };
        parts.push(format!("checked={checked}"));
    }
    parts.extend(element.pressed.map(|pressed| format!("pressed={pressed}")));
    let expanded = element.expanded;
    parts.extend(expanded.map(|open| if open { "expanded" } else { "collapsed" }.into()));
    for (state, shown) in [
        ("busy", element.busy),
        ("disabled", element.disabled),
        ("required", element.required),
        ("invalid", element.invalid),
        ("protected", element.protected),
        ("multiselectable", element.multiselectable),
        ("readonly", element.readonly),
    ] {
        if shown {
            parts.push(state.into());
        }
    }
    parts.extend(element.level.map(|level| format!("level={level}")));
    if let Some(pos) = element.pos {
        let size = element.size.map_or("?".into(), |size| size.to_string());
        parts.push(format!("{pos}/{size}"));
    }
    let selection = element.selection;
    parts.extend(selection.map(|selection| format!("caret={}", selection.focus)));
    let mut actions: Vec<String> = element.actions.iter().map(name).collect();
    actions.extend(element.custom_actions.iter().map(|a| a.label.clone()));
    if !actions.is_empty() {
        parts.push(format!("[{}]", actions.join(", ")));
    }
    if !focus.is_empty() && element.key == focus {
        parts.push("*".into());
    }
    lines.push("  ".repeat(depth) + &parts.join(" "));
    for child in &element.children {
        write(child, focus, depth + 1, lines);
    }
}

/// Text in quotes, with what's in it escaped.
fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// A role's or an action's name in the protocol.
fn name(value: &impl Serialize) -> String {
    json(value).trim_matches('"').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Role, tree::tests::list};

    #[test]
    fn writes_a_tree_out() {
        let mut tree = list(&["a", "b"]);
        tree.root.label = Some("Files".into());
        tree.root.children[1].selected = Some(true);
        assert_eq!(
            format(&tree),
            "listbox \"Files\"\n  option \"a\" [click] *\n  option \"b\" selected [click]"
        );
        tree.root = Element {
            role: Role::Textbox,
            label: Some("Key".into()),
            value: Some("hunter2".into()),
            protected: true,
            ..Element::default()
        };
        assert_eq!(format(&tree), "textbox \"Key\" value=\"\" protected");
    }
}
