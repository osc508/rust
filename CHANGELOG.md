# Changelog

The protocol is a draft, so expect breaking changes in 0.x releases.

## [0.1.2](https://github.com/osc508/rust/releases/tag/v0.1.2) - 2026-12-23

- It works on Windows. Before, it never found a terminal there, so programs sent nothing.
- `Client::clear` is new. It says that there's no tree right now, such as on a screen your program can't describe yet, without ending the session.
- `announce` returns a `Result`, like `publish`, so you can tell when the terminal can't be written to. The compiler warns about calls that don't use it.
- Empty labels, counts of 0, regions without rows and cursors outside the region aren't sent.
- An incremental update has only the fields that changed.
- `format` writes the tree as it's sent, and includes `num`. Tests that compare its output may need updating.
- Actions for ids that no element can have are ignored. Some used to reach the wrong element.
- An action with one parameter that has no value is no longer dropped whole.

It follows [draft 0.3.18 of the spec](https://osc508.github.io/spec/).

## [0.1.1](https://github.com/osc508/rust/releases/tag/v0.1.1) - 2026-12-22

- Two elements with the same key are no longer an error. The second one is named after its place in the tree, so the rest of the tree still gets through. `Error::DuplicateKey` is deprecated.
- Numbers that JSON can't have (NaN and infinity) are left out.
- Text that a screen reader or agent puts in a field no longer has control characters in it. Line breaks and tabs stay if the field is multiline.

It follows [draft 0.3.13 of the spec](https://osc508.github.io/spec/).

## [0.1.0](https://github.com/osc508/rust/releases/tag/v0.1.0) - 2026-12-22

The first release. It follows [draft 0.3.12 of the spec](https://osc508.github.io/spec/).
