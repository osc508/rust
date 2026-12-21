# osc508 for Rust

The program side of [OSC 508](https://osc508.github.io), the Semantic Tree
Protocol, for Rust TUIs on Unix. It follows draft 0.3.2, with 0.3.3's chunk
index.

A program describes its interface as a tree of controls after each frame. The
library gives them stable ids, sends only what changed, answers the terminal's
requests for a whole tree, and passes back the actions that screen readers and
agents ask for. It doesn't know about any TUI framework.

```rust,no_run
use osc508::{ActionName, Client, Element, Role, Tree};

let client = Client::start("myapp", None);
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

## Transports

- The socket is always used. It's the one named by `OSC508_SOCKET`, or at the
  platform's well-known path. Multiplexers drop the escape sequences, so it's
  the only way under zellij and tmux. It reconnects when the terminal restarts.
- To also use escape sequences on the terminal itself, call `probe` before
  anything else reads the terminal's input, and pass what it finds to
  `Client::start`.

This only writes to the terminal after the probe. It can't hear the terminal
ask for a tree, so it sends a whole one whenever something changes, and actions
only arrive over the socket. The terminal sends `CSI ?` sequences of its own at
any time, so the program's input parser has to skip those that it doesn't know.
crossterm 0.29 doesn't: it swallows every key until the next `c` or `u`.
