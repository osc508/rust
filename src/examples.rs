//! The spec's shared examples of trees and what's sent for them. The file is a
//! copy of <https://github.com/osc508/spec/blob/main/tests/trees.json>.

use crate::{
    element::{Checked, CustomAction, Element, Live, Role, Selection},
    tree::{Compiled, Ids, Presentation, Region, Tree},
};
use serde_json::Value;

#[test]
fn follows_the_shared_examples() {
    let examples: Vec<Value> = serde_json::from_str(include_str!("../tests/trees.json")).unwrap();
    for example in &examples {
        let name = &example["name"];
        let tree = tree(&example["tree"]);
        assert_eq!(crate::format(&tree), example["format"], "{name}");
        let mut ids = Ids::default();
        let sent = Compiled::new(&tree, &mut ids, 2000, true).unwrap();
        let update = sent.full("t", 1).unwrap();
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
        "pressed",
        "busy",
        "disabled",
        "required",
        "invalid",
        "protected",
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
        "active",
        "sel",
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
        actions: serde_json::from_value(list("actions").into()).unwrap(),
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
        busy: flag("busy"),
        disabled: flag("disabled"),
        required: flag("required"),
        invalid: flag("invalid"),
        protected: flag("protected"),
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
            bounds.try_into().unwrap()
        }),
        selection: json["sel"].is_object().then(|| Selection {
            anchor: count(&json["sel"]["anchor"]).unwrap(),
            focus: count(&json["sel"]["focus"]).unwrap(),
        }),
        labelled_by: keys("labelled_by"),
        described_by: keys("described_by"),
        controls: keys("controls"),
        active_descendant: text("active"),
    }
}
