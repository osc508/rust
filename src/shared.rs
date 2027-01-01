//! The spec's shared examples: what a terminal sends, and what a program sends
//! for a tree.

use crate::{
    client::ActionKind,
    element::{Bounds, Checked, CustomAction, Element, Live, Orientation, Popup, Role, Selection},
    tree::{Compiled, Ids, Presentation, Region, Tree},
    wire::{Event, Scanner, parse},
};
use serde_json::{Value, json};

/// The spec's shared examples of what a terminal sends. The file is a copy
/// of <https://github.com/osc508/spec/blob/main/tests/replies.json>.
#[test]
fn follows_the_shared_replies() {
    let examples: Vec<Value> = serde_json::from_str(include_str!("../tests/replies.json")).unwrap();
    let mut wrong = Vec::new();
    for example in &examples {
        let lines = example["node"]["multiline"] == true;
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        for read in example["reads"].as_array().unwrap() {
            let (sequences, _) = scanner.scan(read.as_str().unwrap().as_bytes());
            found.extend(sequences.iter().filter_map(|sequence| parse(sequence)));
        }
        let found: Vec<Value> = found
            .into_iter()
            .map(|event| match event {
                Event::Supported(supported) => json!({"supported": supported}),
                Event::Capabilities(limits) => {
                    let mut found = json!({
                        "kind": "capabilities",
                        "chunk": limits.chunk,
                        "message": limits.message,
                        "nodes": limits.nodes,
                    });
                    if let Some(key) = limits.key {
                        found["key"] = key.to_string().into();
                    }
                    found
                }
                Event::Demand(resync) => json!({"kind": "demand", "reason": u8::from(resync)}),
                Event::Idle => json!({"kind": "idle"}),
                Event::Action { node, action } => {
                    let name = match &action.kind {
                        ActionKind::Custom(_) => json!("custom"),
                        kind => json!(kind.name()),
                    };
                    let mut found = json!({"kind": "action", "node": node, "action": name});
                    match action.kind {
                        ActionKind::Custom(id) => found["custom_id"] = id.into(),
                        ActionKind::SetValue(value) => {
                            found["value"] = crate::tree::typed(&value, lines).into();
                        }
                        ActionKind::SetNumber(num) => found["num"] = num.into(),
                        ActionKind::SetSelection(selection) => {
                            found["anchor"] = selection.anchor.into();
                            found["focus"] = selection.focus.into();
                        }
                        _ => {}
                    }
                    found
                }
            })
            .collect();
        // Every number as a float, so that 42 and 42.0 are the same.
        let same = |value: &Value| {
            let mut value = value.clone();
            for message in value.as_array_mut().unwrap() {
                for field in message.as_object_mut().unwrap().values_mut() {
                    if let Some(number) = field.as_f64() {
                        *field = number.into();
                    }
                }
            }
            value
        };
        let found = Value::from(found);
        if same(&found) != same(&example["expect"]) {
            wrong.push(format!("{}: {found}", example["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The spec's shared examples of trees and what's sent for them. The file is a
/// copy of <https://github.com/osc508/spec/blob/main/tests/trees.json>.
#[test]
fn follows_the_shared_trees() {
    let examples: Vec<Value> = serde_json::from_str(include_str!("../tests/trees.json")).unwrap();
    for example in &examples {
        let name = &example["name"];
        let tree = tree(&example["tree"]);
        assert_eq!(crate::format(&tree), example["format"], "{name}");
        let mut ids = Ids::default();
        let sent = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        let update = sent.full("t", 1);
        assert_eq!(parsed(&update), floats(&example["update"]), "{name}");
        if example.get("then").is_some() {
            let next = Compiled::new(&self::tree(&example["then"]), &mut ids, 2000, true);
            let change = next.unwrap().since(&sent, 2);
            let change = change.map_or(Value::Null, |(json, _)| parsed(&json));
            assert_eq!(change, floats(&example["change"]), "{name}");
        }
    }
}

fn parsed(json: &str) -> Value {
    floats(&serde_json::from_str(json).unwrap())
}

/// Every number as a float, so that 42 and 42.0 are the same.
fn floats(value: &Value) -> Value {
    match value {
        Value::Number(number) => number.as_f64().into(),
        Value::Array(values) => values.iter().map(floats).collect(),
        Value::Object(fields) => fields.iter().map(|(k, v)| (k.clone(), floats(v))).collect(),
        other => other.clone(),
    }
}

/// A tree as the examples write it.
fn tree(json: &Value) -> Tree {
    Tree {
        root: element(&json["root"]),
        focus: json["focus"].as_str().unwrap_or_default().into(),
        region: json["region"].is_object().then(|| Region {
            rows: small(&json["region"]["rows"]).unwrap(),
            cursor: small(&json["region"]["cursor"]),
        }),
        presentation: match json["presentation"].as_str() {
            Some("supplement") => Presentation::Supplement,
            _ => Presentation::Replace,
        },
    }
}

fn small(json: &Value) -> Option<u16> {
    json.as_u64().map(|number| number.try_into().unwrap())
}

#[allow(clippy::too_many_lines)]
fn element(json: &Value) -> Element {
    let known = [
        "role",
        "key",
        "label",
        "value",
        "description",
        "placeholder",
        "lang",
        "children",
        "actions",
        "custom_actions",
        "selected",
        "checked",
        "expanded",
        "has_popup",
        "orientation",
        "pressed",
        "busy",
        "disabled",
        "required",
        "invalid",
        "secret",
        "multiline",
        "multiselectable",
        "readonly",
        "num",
        "min",
        "max",
        "step",
        "pos",
        "size",
        "level",
        "rows",
        "cols",
        "row",
        "col",
        "live",
        "labelled_by",
        "described_by",
        "controls",
        "active_descendant",
        "selection",
        "bounds",
    ];
    for field in json.as_object().unwrap().keys() {
        assert!(known.contains(&field.as_str()), "{field}");
    }
    let text = |field: &str| json[field].as_str().map(String::from);
    let flag = |field: &str| json[field] == true;
    let state = |field: &str| json[field].as_bool();
    let number = |field: &str| json[field].as_f64();
    let count = |json: &Value| json.as_u64().map(|n| usize::try_from(n).unwrap());
    let list = |field: &str| json[field].as_array().cloned().unwrap_or_default();
    let keys = |field: &str| {
        let keys = list(field);
        keys.iter()
            .map(|key| key.as_str().unwrap().into())
            .collect()
    };
    let role = match json["role"].as_str().unwrap() {
        "button" => Role::Button,
        "cell" => Role::Cell,
        "checkbox" => Role::Checkbox,
        "code" => Role::Code,
        "combobox" => Role::Combobox,
        "group" => Role::Group,
        "heading" => Role::Heading,
        "listbox" => Role::Listbox,
        "meter" => Role::Meter,
        "option" => Role::Option,
        "slider" => Role::Slider,
        "text" => Role::Text,
        "textbox" => Role::Textbox,
        role => panic!("add {role} here"),
    };
    Element {
        key: text("key").unwrap_or_default(),
        role,
        children: list("children").iter().map(element).collect(),
        label: text("label"),
        value: text("value"),
        description: text("description"),
        placeholder: text("placeholder"),
        lang: text("lang"),
        // An example lists "custom", which isn't sent. The type rules it out here.
        actions: list("actions")
            .into_iter()
            .filter(|action| action != "custom")
            .map(|action| serde_json::from_value(action).unwrap())
            .collect(),
        custom_actions: list("custom_actions")
            .iter()
            .map(|action| CustomAction {
                id: small(&action["id"]).unwrap(),
                label: action["label"].as_str().unwrap().into(),
            })
            .collect(),
        selected: state("selected"),
        checked: match &json["checked"] {
            checked if checked == "mixed" => Some(Checked::Mixed),
            checked => checked.as_bool().map(|checked| {
                if checked {
                    Checked::True
                } else {
                    Checked::False
                }
            }),
        },
        pressed: state("pressed"),
        expanded: state("expanded"),
        has_popup: json["has_popup"].as_str().map(|popup| match popup {
            "menu" => Popup::Menu,
            "listbox" => Popup::Listbox,
            "tree" => Popup::Tree,
            "grid" => Popup::Grid,
            "dialog" => Popup::Dialog,
            popup => panic!("add {popup} here"),
        }),
        orientation: json["orientation"].as_str().map(|way| match way {
            "horizontal" => Orientation::Horizontal,
            "vertical" => Orientation::Vertical,
            way => panic!("add {way} here"),
        }),
        busy: flag("busy"),
        disabled: flag("disabled"),
        required: flag("required"),
        invalid: flag("invalid"),
        secret: flag("secret"),
        multiline: flag("multiline"),
        multiselectable: flag("multiselectable"),
        readonly: flag("readonly"),
        num: number("num"),
        min: number("min"),
        max: number("max"),
        step: number("step"),
        pos: count(&json["pos"]),
        size: count(&json["size"]),
        level: count(&json["level"]),
        rows: count(&json["rows"]),
        cols: count(&json["cols"]),
        row: count(&json["row"]),
        col: count(&json["col"]),
        live: match json["live"].as_str() {
            None => None,
            Some("off") => Some(Live::Off),
            Some("polite") => Some(Live::Polite),
            Some(_) => Some(Live::Assertive),
        },
        bounds: json["bounds"].as_array().map(|bounds| {
            let bounds: Vec<u16> = bounds.iter().filter_map(small).collect();
            let [col, row, cols, rows] = bounds.try_into().unwrap();
            Bounds {
                col,
                row,
                cols,
                rows,
            }
        }),
        selection: json["selection"].is_object().then(|| Selection {
            anchor: count(&json["selection"]["anchor"]).unwrap(),
            focus: count(&json["selection"]["focus"]).unwrap(),
        }),
        labelled_by: keys("labelled_by"),
        described_by: keys("described_by"),
        controls: keys("controls"),
        active_descendant: text("active_descendant"),
    }
}
