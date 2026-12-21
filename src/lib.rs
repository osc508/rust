#![doc = include_str!("../README.md")]
// Nothing here logs what a tree says (§13.4).

#[cfg(not(unix))]
compile_error!("osc508 needs Unix");

mod client;
mod element;
mod inband;
mod socket;
mod tree;

pub use client::Client;
pub use element::{ActionName, Checked, CustomAction, Element, Live, Role, Selection};
pub use inband::{Probe, Terminal, probe};
pub use tree::{Error, Presentation, Region, Tree};

/// The protocol version spoken.
const VERSION: u32 = 1;

/// What the terminal can take (§5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Capabilities {
    /// The largest message, in bytes of JSON.
    message: usize,
    /// The most nodes in a tree.
    nodes: usize,
}

impl Capabilities {
    /// What every terminal has to accept (§14).
    const MINIMUM: Self = Self {
        message: 256 * 1024,
        nodes: 2000,
    };
}

/// Something a screen reader or an agent asked the program to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    /// The key of the element to act on.
    pub key: String,
    /// What to do to it. Only what the element listed arrives here.
    pub name: ActionName,
    /// What goes with it.
    pub data: ActionData,
}

/// What goes with an action that isn't just a name.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct ActionData {
    /// Which custom action.
    pub id: Option<u16>,
    /// A text field's new value.
    pub value: Option<String>,
    /// A slider's new value.
    pub num: Option<f64>,
    /// Where a caret or selection starts.
    pub anchor: Option<usize>,
    /// Where it ends.
    pub focus: Option<usize>,
}

/// Something from the terminal, or about the connection to it (§5).
#[derive(Debug)]
enum Event {
    /// The terminal can be reached through this.
    Connected(socket::Outbox),
    /// It's gone, and its session with it.
    Disconnected,
    /// What it can take.
    Capabilities(Capabilities),
    /// It wants a full tree, and then updates. `true` if it's because it
    /// turned an update down, not because a consumer started wanting trees.
    Demand(bool),
    /// It wants no trees for now.
    Idle,
    /// A consumer wants something done to a node.
    Action {
        /// The node's id on the wire.
        node: u32,
        /// What to do to it.
        name: ActionName,
        /// What goes with it.
        data: ActionData,
    },
}
