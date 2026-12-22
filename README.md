# OSC 508 for Rust

[OSC 508](https://osc508.github.io) is a draft escape sequence protocol that
lets a terminal program describe its interface using semantics similar to ARIA
alongside each frame it draws. OSC 508 support gives assistive technology such
as screen readers access to a semantic tree representation of the UI instead of
a grid of characters.

This library adds OSC 508 support to terminal programs written in Rust. After
each frame, give it an accessibility tree that describes what's on screen. It
sends the terminal only what changed, sends the whole tree again when the
terminal asks, and passes user actions, such as clicks, back to the program. It
works with any TUI framework. It follows [draft 0.3.12 of the
spec](https://osc508.github.io/spec/).

```sh
cargo add osc508
```

The protocol is a draft, so expect breaking changes in 0.x releases. On Windows
the crate builds but never finds a terminal, so programs carry on without it.

```rust,no_run
use osc508::{ActionName, Client, Element, Role, Tree};

// Once the terminal is in raw mode:
let client = Client::start("myapp");

// For everything the program reads from the terminal:
# let input = b"";
client.feed(input);

// After each frame:
if client.wanted() {
    let files = Element {
        role: Role::Listbox,
        label: Some("Files".into()),
        children: vec![Element {
            role: Role::Option,
            label: Some("main.rs, modified".into()),
            selected: Some(true),
            pos: Some(1),
            size: Some(1),
            actions: vec![ActionName::Click],
            ..Element::new("file:main.rs")
        }],
        ..Element::new("files")
    };
    client.publish(&Tree { root: files, focus: "file:main.rs".into(), ..Tree::default() })?;
}
for action in client.drain_actions() {
    println!("{:?} {}", action.name, action.key);
}
# Ok::<(), osc508::Error>(())
```

## Hearing the terminal

Everything travels in-band, as escape sequences on the terminal itself.
`Client::start` opens the terminal and asks whether it supports the protocol.
Pass what the program reads from the terminal to `Client::feed`, split anywhere.
`feed` returns whether the input was nothing but the protocol's, so a program
that passes whole sequences can drop those.

A program on a framework that reads the terminal itself needs the framework to
pass on the sequences it doesn't know, as the
[OSC 508 crossterm patch](https://github.com/osc508/crossterm/tree/osc508) does
with its `unknown-sequences` feature:

```rust,ignore
// In the event loop:
if let Event::Sequence(sequence) = event {
    client.feed(&sequence.to_bytes());
}
```

A program that waits for something other than the terminal's input can set a
callback with `Client::set_waker`, for when the terminal wants a tree or an
action has arrived.

## Without hearing it

A program whose input parser can't pass sequences on calls `Client::probe`
instead, before anything else reads the terminal's input:

```rust,ignore
let (client, unread) = Client::probe("myapp"); // unread was typed meanwhile
```

After that this only writes to the terminal. It can't hear the terminal ask for
a tree, so trees are always wanted, it sends a whole one whenever something
changes, and it offers no actions. The terminal still sends `CSI ?` sequences of
its own at any time, so the program's input parser has to skip those that it
doesn't know. crossterm 0.29 doesn't: it swallows every key until the next `c` or
`u`, so programs on it can't use the protocol.

## Suspending and exiting

Call `Client::suspend` before handing the terminal to another program, such as an
editor, and `Client::resume` afterwards. The session ends when the client is
dropped. Suspending and dropping read the terminal's last messages, for up to a
second, so that they don't reach the next program. Do both while nothing else
reads the terminal's input.

## Testing a program

`format` writes a tree out for snapshot tests (§11.5). Nothing in the library
logs what a tree says.
