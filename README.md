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
works with any TUI framework. It follows [draft 0.3.26 of the
spec](https://osc508.github.io/specification/0.3.26/).

```sh
cargo add osc508
```

The protocol is a draft, so expect breaking changes in 0.x releases. It
works on Linux, macOS and Windows. Elsewhere the crate builds but never finds a
terminal, so programs carry on without it.

The [API documentation](https://osc508.github.io/libraries/rust/latest/) covers every type.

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
        label: Some("Files".into()),
        children: vec![Element {
            label: Some("main.rs, modified".into()),
            selected: Some(true),
            pos: Some(1),
            size: Some(1),
            actions: vec![ActionName::Click],
            ..Element::new(Role::Option, "file:main.rs")
        }],
        ..Element::new(Role::Listbox, "files")
    };
    let tree = Tree { root: files, focus: "file:main.rs".into(), ..Tree::default() };
    if let Err(error) = client.publish(&tree) {
        log_error(error);
    }
}
for action in client.drain_actions() {
    println!("{:?} {}", action.kind, action.key);
}
# fn log_error(_: osc508::Error) {}
```

## Handling input

Pass everything your program reads from the terminal through `client.feed`
before you handle it yourself.

OSC 508 is two-way, so the terminal sends messages back to your program. They
arrive mixed in with key presses. The client needs to see them to know when to
send the accessibility tree, and when the user has clicked something.

`feed` returns `true` when the input was for the client, so your own input
handling can skip it:

```rust,ignore
let input = read_input();

if !client.feed(input) {
    // Not an OSC 508 message, so handle it as usual.
    handle_key(input);
}
```

### With crossterm

crossterm drops OSC 508 messages before your program sees them. Use our [patched
version](https://github.com/osc508/crossterm/tree/osc508) with the
`unknown-sequences` feature, which passes them on as `Event::Sequence`:

```rust,ignore
match event::read()? {
    // For the client
    Event::Sequence(sequence) => {
        client.feed(&sequence.to_bytes());
    }
    // For your program
    Event::Key(key) => handle_key(key),
    _ => {}
}
```

## Opening other programs and exiting

Some programs hand the terminal over to another one for a while, such as when
lazygit opens your editor to write a commit message. Tell the client before you
do that, and again when you're back:

```rust,ignore
client.suspend();
open_editor();
client.resume();
```

While the client is suspended, the terminal stops showing your program's
accessibility tree and stops sending it messages. Without this, a screen reader
could keep describing your program while the editor is open, and leftover OSC
508 messages could end up in the editor as if the user had typed them.

When your program exits, the client does the same cleanup as it's dropped. If
you exit with `std::process::exit`, nothing gets dropped, so call
`client.suspend()` first.

Suspending and dropping wait for the terminal's last messages. That's usually
instant, but can take up to a second. Make sure nothing else is reading input
during that time.
