# osc508 for Rust

The program side of [OSC 508](https://osc508.github.io), the Semantic Tree
Protocol, for Rust TUIs. It follows draft 0.3.12 of
[the specification](https://osc508.github.io/spec/).

A program describes its interface as a tree of controls after each frame. The
library gives them stable ids, sends only what changed, answers the terminal's
requests for a whole tree, and passes back the actions that screen readers and
agents ask for. It doesn't know about any TUI framework.

```sh
cargo add osc508
```

The protocol is a draft, so expect breaking changes in 0.x releases. On Windows
the crate builds but never finds a terminal, so programs carry on without it.

```rust,no_run
use osc508::{ActionName, Client, Element, Role, Terminal, Tree};

// Once the terminal is in raw mode:
let client = Client::start("myapp", Terminal::ask());

// For every sequence that the framework reads and doesn't know:
client.hear(b"\x1b[?2508;2$y");

// After each frame:
let files = Element {
    role: Role::Listbox,
    label: Some("Files".into()),
    children: vec![Element {
        role: Role::Option,
        label: Some("main.rs, modified".into()),
        selected: Some(true),
        actions: vec![ActionName::Click],
        ..Element::new("file:main.rs")
    }],
    ..Element::new("files")
};
client.publish(Tree { root: files, focus: "file:main.rs".into(), ..Tree::default() })?;
for action in client.drain_actions() {
    println!("{:?} {}", action.name, action.key);
}
# Ok::<(), osc508::Error>(())
```

## Hearing the terminal

Everything travels in-band, as escape sequences on the terminal itself. The
program's input parser has to pass on the sequences it doesn't know, as the
[OSC 508 crossterm patch](https://github.com/osc508/crossterm/tree/osc508) does
with its `unknown-sequences` feature. `Terminal::ask` asks whether the terminal
supports the protocol, and every such sequence goes to `Client::hear`:

```rust,ignore
// In the event loop:
if let Event::Sequence(sequence) = event {
    client.hear(&sequence.to_bytes());
}
```

The session starts when the terminal says that it supports the protocol. It asks
for numeric and text actions, answers `demand`, stops on `idle` and sends only
what changed. With a terminal that doesn't support it, the client sends nothing.

## Without hearing it

A program whose input parser can't pass sequences on calls `probe` instead,
before anything else reads the terminal's input:

```rust,ignore
let probe = osc508::probe();
// probe.unread is what was typed in the meantime.
let client = Client::start("myapp", probe.terminal);
```

After that this only writes to the terminal. It can't hear the terminal ask for
a tree, so it sends a whole one whenever something changes, and offers no
actions. The terminal still sends `CSI ?` sequences of its own at any time, so
the program's input parser has to skip those that it doesn't know. crossterm
0.29 doesn't: it swallows every key until the next `c` or `u`, so programs on it
can't use the protocol.

## Suspending and exiting

Call `Client::suspend` before handing the terminal to another program, such as an
editor, and `Client::resume` afterwards. The session ends when the client is
dropped. Suspending and dropping read the terminal's last messages, for up to a
second, so that they don't reach the next program. Do both while nothing else
reads the terminal's input.
