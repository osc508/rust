#![doc = include_str!("../README.md")]
// Nothing here logs what a tree says (§12.4).

mod client;
mod element;
#[cfg(test)]
mod examples;
mod format;
mod tree;
mod tty;
mod wire;

pub use client::{Action, Client, Priority};
pub use element::{ActionName, Checked, CustomAction, Element, Live, Role, Selection};
pub use format::format;
pub use tree::{Error, Presentation, Region, Tree};
