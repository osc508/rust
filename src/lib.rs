#![doc = include_str!("../README.md")]
// Nothing here logs what a tree says (§12.4).

mod client;
mod element;
mod format;
#[cfg(test)]
mod shared;
mod tree;
mod tty;
mod wire;

pub use client::{Action, ActionKind, Client, Priority};
pub use element::{
    ActionName, Bounds, Checked, CustomAction, Element, Live, Popup, Role, Selection,
};
pub use format::format;
pub use tree::{Error, Presentation, Region, Tree};
