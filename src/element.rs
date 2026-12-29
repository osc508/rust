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
    /// Partly on.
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
    /// Whether it's loading.
    #[serde(skip_serializing_if = "is_false")]
    pub busy: bool,
    /// Whether it can't be used now.
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
    /// Whether it has to be filled in.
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
