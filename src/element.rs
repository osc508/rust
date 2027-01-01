//! What a program's interface is made of (§7).

use serde::{Deserialize, Serialize, Serializer};

/// What an element is. Roles are ARIA's (§7.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs)]
#[non_exhaustive]
pub enum Role {
    #[default]
    Generic,
    Group,
    Region,
    Heading,
    Paragraph,
    Text,
    Separator,
    Toolbar,
    Document,
    Log,
    Status,
    Alert,
    Timer,
    Figure,
    Image,
    Note,
    Code,
    Terminal,
    Button,
    Link,
    Checkbox,
    Radio,
    RadioGroup,
    Switch,
    Textbox,
    Searchbox,
    Combobox,
    Slider,
    SpinButton,
    ProgressBar,
    Meter,
    Scrollbar,
    List,
    ListItem,
    Listbox,
    Option,
    Menu,
    MenuBar,
    MenuItem,
    MenuItemCheckbox,
    MenuItemRadio,
    TabList,
    Tab,
    TabPanel,
    Tree,
    TreeItem,
    Table,
    Grid,
    Row,
    RowGroup,
    Cell,
    GridCell,
    ColumnHeader,
    RowHeader,
    Dialog,
    AlertDialog,
    Tooltip,
}

/// Something that can be done to an element (§9.1). The program's own actions
/// are [`custom_actions`](Element::custom_actions) instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
#[non_exhaustive]
pub enum ActionName {
    Click,
    Focus,
    Expand,
    Collapse,
    Increment,
    Decrement,
    ScrollIntoView,
    ScrollUp,
    ScrollDown,
    ShowContextMenu,
    Dismiss,
    /// Arrives as [`ActionKind::SetValue`](crate::ActionKind::SetValue) or
    /// [`ActionKind::SetNumber`](crate::ActionKind::SetNumber).
    SetValue,
    SetSelection,
}

/// Whether something is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// Off.
    False,
    /// On.
    True,
    /// Partly on. This is only for a `checkbox` or `menuitemcheckbox` that
    /// stands for several others, when only some of them are checked (§7.3).
    /// Terminals take it for false on a `radio`, `menuitemradio` or `switch`.
    Mixed,
}

impl Serialize for Checked {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::False => serializer.serialize_bool(false),
            Self::True => serializer.serialize_bool(true),
            Self::Mixed => serializer.serialize_str("mixed"),
        }
    }
}

/// What an element opens (§7.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Popup {
    /// A menu.
    Menu,
    /// A list to choose from.
    Listbox,
    /// A tree.
    Tree,
    /// A grid.
    Grid,
    /// A dialog.
    Dialog,
}

/// Which way an element runs (§7.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    /// From side to side.
    Horizontal,
    /// Up and down.
    Vertical,
}

/// How changes to an element are announced (§7.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Live {
    /// They aren't.
    Off,
    /// When the screen reader has finished speaking.
    Polite,
    /// At once.
    Assertive,
}

/// A caret, when both ends are the same, or a selection, counted in code
/// points into an element's value (§7.8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    /// Where the selection starts.
    pub anchor: usize,
    /// Where it ends, which is where the caret is.
    pub focus: usize,
}

impl Selection {
    /// A caret after a number of code points, with nothing selected.
    #[must_use]
    pub const fn caret(code_points: usize) -> Self {
        Self {
            anchor: code_points,
            focus: code_points,
        }
    }

    /// Converts indexes into `value`, the element's text, as [`str`] counts them.
    /// They're the same for a caret.
    #[must_use]
    pub fn from_bytes(value: &str, anchor: usize, focus: usize) -> Self {
        let count = |index: usize| {
            let before = value.char_indices().take_while(|(at, _)| *at < index);
            before.count()
        };
        Self {
            anchor: count(anchor),
            focus: count(focus),
        }
    }

    /// The anchor and the focus as indexes into `value`, the element's text. They
    /// can be used to slice it.
    #[must_use]
    pub fn to_bytes(self, value: &str) -> (usize, usize) {
        let index = |code_points: usize| {
            let found = value.char_indices().nth(code_points);
            found.map_or(value.len(), |(at, _)| at)
        };
        (index(self.anchor), index(self.focus))
    }
}

/// A rectangle of cells, relative to the program's region: the whole screen for
/// a fullscreen program (§7.5). Terminals use it to show what a screen reader is
/// reading, so give it to the focused element and to those that take actions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Bounds {
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

impl Bounds {
    /// The part that's inside `to`, such as the screen or the pane that the
    /// element is in. `None` if no cell of it is.
    #[must_use]
    pub fn clip(self, to: Self) -> Option<Self> {
        let (col, cols) = shared((self.col, self.cols), (to.col, to.cols))?;
        let (row, rows) = shared((self.row, self.rows), (to.row, to.rows))?;
        Some(Self {
            col,
            row,
            cols,
            rows,
        })
    }

    /// The smallest rectangle around both, such as for a label and the field
    /// next to it. One without cells doesn't count.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        if other.is_empty() {
            return self;
        }
        if self.is_empty() {
            return other;
        }
        let (col, cols) = around((self.col, self.cols), (other.col, other.cols));
        let (row, rows) = around((self.row, self.rows), (other.row, other.rows));
        Self {
            col,
            row,
            cols,
            rows,
        }
    }

    fn is_empty(self) -> bool {
        self.cols == 0 || self.rows == 0
    }
}

/// The cells that two spans share, each given as a start and a length.
fn shared(a: (u16, u16), b: (u16, u16)) -> Option<(u16, u16)> {
    let start = a.0.max(b.0);
    let length = (a.1.saturating_sub(start - a.0)).min(b.1.saturating_sub(start - b.0));
    (length > 0).then_some((start, length))
}

/// The span from where the first of two starts to where the last ends.
fn around(a: (u16, u16), b: (u16, u16)) -> (u16, u16) {
    let start = a.0.min(b.0);
    let length = (a.1.saturating_add(a.0 - start)).max(b.1.saturating_add(b.0 - start));
    (start, length)
}

impl Serialize for Bounds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        [self.col, self.row, self.cols, self.rows].serialize(serializer)
    }
}

/// An action of the program's own (§9.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CustomAction {
    /// From 1 to 65535. An action with 0 isn't sent.
    pub id: u16,
    /// What users are told it does.
    pub label: String,
}

/// One control, and what's inside it (§7.3). Empty text isn't sent, except for
/// `value`, and neither are counts of 0.
#[derive(Clone, Debug, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct Element {
    /// Names the element, and has to be the same from one tree to the next for
    /// the terminal to see it as the same element. Use something that belongs to
    /// the thing shown, such as a file's path, rather than its row. Keys are
    /// unique in the whole tree, and aren't sent. An element with an empty one
    /// is named after its parent and its place in it, and so is one whose key is
    /// already taken.
    ///
    /// Items in a list need a key. Without one, an item that scrolls into
    /// another's place looks like the same item with a new label (§7.2).
    #[serde(skip)]
    pub key: String,
    /// What's inside it, in reading order.
    #[serde(skip)]
    pub children: Vec<Element>,
    /// What it is.
    pub role: Role,
    /// Its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What it holds, such as a text field's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// More about it than its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What a text field shows while it's empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Its language, as a BCP 47 tag, when it's not its parent's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// What can be done to it. The terminal offers nothing else.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionName>,
    /// What else can be done to it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_actions: Vec<CustomAction>,
    /// Whether it's selected. `None` if it can't be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    /// Whether it's checked. `None` if it can't be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    /// Whether a toggle button is down. `None` for other elements.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressed: Option<bool>,
    /// Whether it's open. `None` if it doesn't open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    /// What it opens, such as a menu for a button that opens one. `None` if it
    /// doesn't open anything of the kind. `expanded` says whether that's open
    /// now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_popup: Option<Popup>,
    /// Which way it runs, if that isn't the usual way for its role. It tells
    /// people which arrow keys to press. A `slider`, `tablist`, `toolbar`,
    /// `menubar` and `separator` are usually horizontal. A `scrollbar`,
    /// `listbox`, `menu` and `tree` are usually vertical, and a `radiogroup`
    /// has no usual way. Other roles can't have it (§7.3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<Orientation>,
    /// Whether it's loading.
    #[serde(skip_serializing_if = "is_false")]
    pub busy: bool,
    /// Whether it can't be used now. Only for a `button`, `link`, `checkbox`,
    /// `switch`, `radio`, `radiogroup`, `textbox`, `searchbox`, `combobox`,
    /// `listbox`, `option`, `slider`, `spinbutton`, `scrollbar`, `menu`,
    /// `menubar`, `menuitem`, `menuitemcheckbox`, `menuitemradio`, `tablist`,
    /// `tab`, `tree`, `treeitem`, `grid`, `row`, `gridcell`, `columnheader`,
    /// `rowheader`, `group`, `toolbar`, or a `separator` that can have the
    /// focus (§7.3).
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
    /// Whether it has to be filled in. Only for a `checkbox`, `switch`,
    /// `radiogroup`, `textbox`, `searchbox`, `combobox`, `listbox`, `tree`,
    /// `spinbutton`, `gridcell`, `columnheader` or `rowheader` (§7.3). A choice
    /// between radio buttons is required as a whole, so set it on the
    /// `radiogroup` and not on each `radio`.
    #[serde(skip_serializing_if = "is_false")]
    pub required: bool,
    /// Whether what's in it isn't valid.
    #[serde(skip_serializing_if = "is_false")]
    pub invalid: bool,
    /// Whether it holds a secret. Its value is never sent.
    #[serde(skip_serializing_if = "is_false")]
    pub secret: bool,
    /// Whether its value can have more than one line.
    #[serde(skip_serializing_if = "is_false")]
    pub multiline: bool,
    /// Whether several of the things in it can be selected.
    #[serde(skip_serializing_if = "is_false")]
    pub multiselectable: bool,
    /// Whether its value can't be changed.
    #[serde(skip_serializing_if = "is_false")]
    pub readonly: bool,
    /// A slider's or progress bar's value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num: Option<f64>,
    /// The least that `num` can be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// The most that `num` can be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// How much `num` changes at a time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// Its place in its list, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pos: Option<usize>,
    /// How long its list is, with what isn't on screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<usize>,
    /// How deep it is in a tree, or a heading's level, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<usize>,
    /// How many rows a table has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// How many columns a table has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cols: Option<usize>,
    /// The row that a cell is in, from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    /// The column that a cell is in, from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col: Option<usize>,
    /// How changes to it are announced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    /// Where it is on screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    /// The caret or selection in its value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    /// The keys of the elements that name it.
    #[serde(skip)]
    pub labelled_by: Vec<String>,
    /// The keys of the elements that describe it.
    #[serde(skip)]
    pub described_by: Vec<String>,
    /// The keys of the elements it controls.
    #[serde(skip)]
    pub controls: Vec<String>,
    /// The key of its active descendant, when that isn't the tree's focus.
    #[serde(skip)]
    pub active_descendant: Option<String>,
}

/// Whether to leave a flag out.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(flag: &bool) -> bool {
    !flag
}

impl Element {
    /// Connects a text field to the list that it filters (§7.10), and gives the
    /// key to use as [`Tree::focus`](crate::Tree::focus).
    ///
    /// `list` is `None` while the list isn't showing. `current` is the key of the
    /// item that Enter would choose. `at_item` is whether the user went to that
    /// item, such as with the arrow keys. It has to be false again as soon as a
    /// key edits the text or moves the caret, because screen readers only echo
    /// typing while the field has the focus.
    ///
    /// This sets the field's `controls` and `active_descendant`, and `expanded`
    /// if it's a combobox. An item that isn't in the list doesn't count.
    #[must_use]
    pub fn connect_list(
        &mut self,
        list: Option<&Self>,
        current: Option<&str>,
        at_item: bool,
    ) -> String {
        if self.role == Role::Combobox {
            self.expanded = Some(list.is_some());
        }
        self.controls = list.iter().map(|list| list.key.clone()).collect();
        let current = current.filter(|key| list.is_some_and(|list| list.shows(key)));
        self.active_descendant = current.filter(|_| !at_item).map(Into::into);
        match current {
            Some(item) if at_item => item.into(),
            _ => self.key.clone(),
        }
    }

    /// Whether something inside has the key.
    fn shows(&self, key: &str) -> bool {
        let mut children = self.children.iter();
        children.any(|child| child.key == key || child.shows(key))
    }

    /// An element with nothing but a role and a key, to fill in the rest of.
    pub fn new(role: Role, key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            children: Vec::new(),
            role,
            label: None,
            value: None,
            description: None,
            placeholder: None,
            lang: None,
            actions: Vec::new(),
            custom_actions: Vec::new(),
            selected: None,
            checked: None,
            pressed: None,
            expanded: None,
            has_popup: None,
            orientation: None,
            busy: false,
            disabled: false,
            required: false,
            invalid: false,
            secret: false,
            multiline: false,
            multiselectable: false,
            readonly: false,
            num: None,
            min: None,
            max: None,
            step: None,
            pos: None,
            size: None,
            level: None,
            rows: None,
            cols: None,
            row: None,
            col: None,
            live: None,
            bounds: None,
            selection: None,
            labelled_by: Vec::new(),
            described_by: Vec::new(),
            controls: Vec::new(),
            active_descendant: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(col: u16, row: u16, cols: u16, rows: u16) -> Bounds {
        Bounds {
            col,
            row,
            cols,
            rows,
        }
    }

    #[test]
    fn clips_bounds() {
        let pane = bounds(10, 5, 20, 10);
        for (from, expected) in [
            (bounds(12, 6, 3, 1), Some(bounds(12, 6, 3, 1))),
            (bounds(0, 0, 80, 24), Some(pane)),
            (bounds(5, 14, 10, 4), Some(bounds(10, 14, 5, 1))),
            (bounds(25, 3, 10, 4), Some(bounds(25, 5, 5, 2))),
            (bounds(30, 5, 5, 1), None),
            (bounds(10, 0, 5, 5), None),
            (bounds(12, 6, 0, 1), None),
            (bounds(9, 6, u16::MAX, 1), Some(bounds(10, 6, 20, 1))),
        ] {
            assert_eq!(from.clip(pane), expected, "{from:?}");
            assert_eq!(pane.clip(from), expected, "{from:?}");
        }
    }

    #[test]
    fn connects_a_list() {
        let list = Element {
            children: vec![
                Element::new(Role::Option, "a"),
                Element {
                    children: vec![Element::new(Role::Option, "b")],
                    ..Element::new(Role::Group, "more")
                },
            ],
            ..Element::new(Role::Listbox, "list")
        };
        for (shown, current, at_item, focus, active) in [
            (true, Some("a"), false, "field", Some("a")),
            (true, Some("a"), true, "a", None),
            (true, Some("b"), true, "b", None),
            (true, Some("gone"), true, "field", None),
            (true, None, true, "field", None),
            (false, Some("a"), true, "field", None),
        ] {
            let list = shown.then_some(&list);
            let mut field = Element::new(Role::Combobox, "field");
            assert_eq!(field.connect_list(list, current, at_item), focus);
            assert_eq!(field.active_descendant.as_deref(), active);
            assert_eq!(field.controls, if shown { vec!["list"] } else { vec![] });
            assert_eq!(field.expanded, Some(shown));
        }
        let mut field = Element::new(Role::Textbox, "field");
        assert_eq!(field.connect_list(Some(&list), Some("a"), false), "field");
        assert_eq!(field.expanded, None);
    }

    #[test]
    fn joins_bounds() {
        let label = bounds(2, 3, 6, 1);
        for (other, expected) in [
            (bounds(10, 3, 20, 1), bounds(2, 3, 28, 1)),
            (bounds(0, 5, 4, 2), bounds(0, 3, 8, 4)),
            (bounds(3, 3, 1, 1), label),
            (bounds(50, 50, 0, 1), label),
            (bounds(1, 3, u16::MAX, 1), bounds(1, 3, u16::MAX, 1)),
        ] {
            assert_eq!(label.union(other), expected, "{other:?}");
            assert_eq!(other.union(label), expected, "{other:?}");
        }
    }
}

#[cfg(test)]
mod selection_tests {
    use super::Selection;

    #[test]
    fn converts_selections() {
        let value = "a😀b";
        let selection = |anchor, focus| Selection { anchor, focus };
        assert_eq!(Selection::caret(3), selection(3, 3));
        assert_eq!(Selection::from_bytes(value, 1, 5), selection(1, 2));
        assert_eq!(Selection::from_bytes(value, 0, 99), selection(0, 3));
        assert_eq!(selection(2, 9).to_bytes(value), (5, 6));
    }
}
