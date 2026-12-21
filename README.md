# osc508 for Rust

The program side of [OSC 508](https://osc508.github.io), the Semantic Tree
Protocol, for Rust TUIs on Unix. It follows draft 0.3.8.

A program describes its interface as a tree of controls after each frame. The
library gives them stable ids, sends only what changed, answers the terminal's
requests for a whole tree, and passes back the actions that screen readers and
agents ask for. It doesn't know about any TUI framework.

```rust,no_run
use osc508::{ActionName, Client, Element, Role, Tree};

// Before anything else reads the terminal's input:
let client = Client::start("myapp", osc508::probe().terminal);
// Wake the event loop here, and take the actions there.
client.set_waker(|| {});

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

Everything travels in-band, as escape sequences on the terminal itself. Call
`probe` before anything else reads the terminal's input, and pass what it finds
to `Client::start`. Without a terminal that supports the protocol, the client
sends nothing.

By default this only writes to the terminal after the probe. It can't hear the
terminal ask for a tree, so it sends a whole one whenever something changes, and
offers no actions. The terminal sends `CSI ?` sequences of its own at any time,
so the program's input parser has to skip those that it doesn't know. crossterm
0.29 doesn't: it swallows every key until the next `c` or `u`, so programs on it
can't use the protocol.

If the program's input parser passes on the sequences it doesn't know, as the
OSC 508 crossterm patch does with its `unknown-sequences` feature, the program
can hear the terminal in-band. Give `Client::start` the probed terminal's
`listen()`, and hand every such sequence to `Client::hear`:

```rust,ignore
let terminal = osc508::probe().terminal.map(osc508::Terminal::listen);
let client = Client::start("myapp", terminal);
// In the event loop:
if let Event::Sequence(sequence) = event {
    client.hear(&sequence.to_bytes());
}
```

The session then asks for numeric and text actions, answers `demand`, stops on
`idle` and sends only what changed.
