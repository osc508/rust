# Changelog

The protocol is a draft, so expect breaking changes in 0.x releases.

## [0.5.1](https://github.com/osc508/rust/releases/tag/v0.5.1) - 2027-01-01

- `orientation` on an element says that it runs another way than is usual for its role, such as `Some(Orientation::Vertical)` on a slider that goes up and down. It tells people which arrow keys to press. `format` writes it as `orientation=vertical`. It needs a terminal that follows draft 0.3.28, and others ignore it.

## [0.5.0](https://github.com/osc508/rust/releases/tag/v0.5.0) - 2026-12-31

- **Breaking:** `hidden` on an element is gone, and the spec no longer has it. Leave the element out of the tree instead, which does the same and sends less.
- `Element::connect_list` connects a text field to the list that it filters, and says where the focus belongs: on the field while the user types, and on an item once they've gone to it. Programs did this by hand before, and it's easy to get wrong.
- `has_popup` on an element says that it opens a menu, listbox, tree, grid or dialog, such as `Some(Popup::Menu)` on a button that opens a menu. Without it, screen readers don't say that there's a menu. `format` writes it as `has_popup=menu`. It needs a terminal that follows the next draft of the spec, and others ignore it.
- `one_line` makes text one line for a label: it takes out colors and other escape sequences, box drawing, spinners and the spaces that line things up. `split_text` splits text that's too long for one label or announcement, at line ends or spaces, where it would be cut off otherwise. Neither happens by itself, because indentation means something in code.
- `Selection::caret` describes a caret, without giving its place twice. `Selection::from_bytes` and `Selection::to_bytes` convert between code points, which the protocol counts in, and indexes into a Rust string.
- The documentation says which roles can be required and disabled, and that "mixed" is only for check boxes and menu items that work like them.

## [0.4.1](https://github.com/osc508/rust/releases/tag/v0.4.1) - 2026-12-31

- `hidden` on an element keeps it, and everything inside it, from screen readers. Leaving the element out does the same and sends less, so use it only where that's hard.
- `Bounds::clip` cuts bounds to the screen or a pane, and gives `None` if nothing of them is left. `Bounds::union` is the smallest rectangle around two. Programs did this by hand before.

## [0.4.0](https://github.com/osc508/rust/releases/tag/v0.4.0) - 2026-12-29

- **Update this together with your terminal.** The terminal now gives each session a key, and ignores sequences that don't repeat it. The library does that for you, and your code doesn't change. Programs built with earlier versions are read as plain text in terminals that follow this draft, and this version still works in terminals from before it.
- **Security:** Text printed in the terminal could give a screen reader a false description of the screen. It couldn't run commands. Update Ectoplasm, and update fzf, lazygit and OpenCode at the same time, or they'll be read as plain text.
- **Breaking:** `Client::probe` reads the terminal's key, so it now starts the session itself. Call it after your program switches to the screen it draws on. `Client::resume` reads the next key, so call it before anything else reads the terminal.

It follows [draft 0.3.25 of the spec](https://osc508.github.io/specification/0.3.25/).

## [0.3.0](https://github.com/osc508/rust/releases/tag/v0.3.0) - 2026-12-29

- **Breaking:** `protected` on an element is now `secret`, and so is the field that's sent and the word `format` writes. A terminal that only knows `protected` presents the field as an ordinary one, but its value still isn't sent.
- **Breaking:** the active descendant is sent as `active_descendant` instead of `active`, and the selection as `selection` instead of `sel`. Your code doesn't change, but a terminal that only knows the old names ignores the new ones.
- **Breaking:** `Element::new` takes the role as well as the key, so an element can't go without one by mistake. Change `Element { role: Role::Button, ..Element::new("ok") }` to `Element { ..Element::new(Role::Button, "ok") }`. `Element` no longer has a `Default`, but `Tree` still does.
- **Breaking:** an action's value is part of what it is. `action.name` is now `action.kind`, an `ActionKind`, and `action.value`, `num`, `selection` and `custom_id` are gone. Match on `ActionKind::SetValue(text)`, `SetNumber(number)`, `SetSelection(selection)` or `Custom(id)` instead.
- **Breaking:** `ActionName::Custom` is gone. In an element's `actions` it did nothing. List custom actions in `custom_actions`, as before.

It follows [draft 0.3.22 of the spec](https://osc508.github.io/specification/0.3.22/).

## [0.2.0](https://github.com/osc508/rust/releases/tag/v0.2.0) - 2026-12-26

- **Breaking:** an element's `bounds` are a `Bounds` with `col`, `row`, `cols` and `rows`, instead of an array. Change `[2, 0, 10, 1]` to `Bounds { col: 2, row: 0, cols: 10, rows: 1 }`.
- **Breaking:** `Error::DuplicateKey` and `Error::Json` are gone. Nothing returned them.

It follows [draft 0.3.19 of the spec](https://osc508.github.io/specification/0.3.19/).

## [0.1.2](https://github.com/osc508/rust/releases/tag/v0.1.2) - 2026-12-23

- It works on Windows. Before, it never found a terminal there, so programs sent nothing.
- `Client::clear` is new. It says that there's no tree right now, such as on a screen your program can't describe yet, without ending the session.
- `announce` returns a `Result`, like `publish`, so you can tell when the terminal can't be written to. The compiler warns about calls that don't use it.
- Empty labels, counts of 0, regions without rows and cursors outside the region aren't sent.
- An incremental update has only the fields that changed.
- `format` writes the tree as it's sent, and includes `num`. Tests that compare its output may need updating.
- Actions for ids that no element can have are ignored. Some used to reach the wrong element.
- An action with one parameter that has no value is no longer dropped whole.

It follows [draft 0.3.18 of the spec](https://osc508.github.io/specification/0.3.18/).

## [0.1.1](https://github.com/osc508/rust/releases/tag/v0.1.1) - 2026-12-22

- Two elements with the same key are no longer an error. The second one is named after its place in the tree, so the rest of the tree still gets through. `Error::DuplicateKey` is deprecated.
- Numbers that JSON can't have (NaN and infinity) are left out.
- Text that a screen reader or agent puts in a field no longer has control characters in it. Line breaks and tabs stay if the field is multiline.

It follows [draft 0.3.13 of the spec](https://osc508.github.io/specification/0.3.13/).

## [0.1.0](https://github.com/osc508/rust/releases/tag/v0.1.0) - 2026-12-22

The first release. It follows [draft 0.3.12 of the spec](https://osc508.github.io/specification/0.3.12/).
