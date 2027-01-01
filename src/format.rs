//! Trees as text, for tests (§11.5).

use crate::{
    element::{Checked, Element},
    tree::{Tree, cleaned, json},
};
use serde::Serialize;

/// Writes a tree out as it would be sent, for a test to compare, one element to
/// a line, without a terminal (§11.5):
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

fn write(original: &Element, focus: &str, depth: usize, lines: &mut Vec<String>) {
    let element = &cleaned(original);
    let mut parts = vec![name(&element.role)];
    let mut text = |prefix: &str, text: Option<&str>| {
        parts.extend(text.map(|text| prefix.to_owned() + &json(&text)));
    };
    text("", element.label.as_deref());
    let secret = original.value.as_ref().filter(|_| element.secret);
    text("value=", element.value.as_deref().or(secret.map(|_| "")));
    text("placeholder=", element.placeholder.as_deref());
    if let Some(description) = &element.description {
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
    let popup = element.has_popup;
    parts.extend(popup.map(|popup| format!("has_popup={}", name(&popup))));
    let orientation = element.orientation;
    parts.extend(orientation.map(|way| format!("orientation={}", name(&way))));
    for (state, shown) in [
        ("busy", element.busy),
        ("disabled", element.disabled),
        ("required", element.required),
        ("invalid", element.invalid),
        ("secret", element.secret),
        ("multiselectable", element.multiselectable),
        ("readonly", element.readonly),
    ] {
        if shown {
            parts.push(state.into());
        }
    }
    parts.extend(element.level.map(|level| format!("level={level}")));
    parts.extend(element.num.map(|num| format!("num={num}")));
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
    for child in &original.children {
        write(child, focus, depth + 1, lines);
    }
}

/// What the protocol calls a role, an action, a popup or an orientation.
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
            label: Some("Key".into()),
            value: Some("hunter2".into()),
            secret: true,
            ..Element::new(Role::Textbox, "")
        };
        assert_eq!(format(&tree), "textbox \"Key\" value=\"\" secret");
    }
}
