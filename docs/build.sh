#!/bin/sh
# Builds the pages for https://osc508.github.io/rust/ into target/doc.
set -eu
cd "$(dirname "$0")/.."
rm -rf target/doc
RUSTDOCFLAGS="-D warnings --html-in-header docs/head.html --html-before-content docs/bar.html" \
  cargo doc --no-deps --locked
# Only its owner can read this, which GitHub Pages refuses.
rm -f target/doc/.lock
# The crate's page is one folder down.
cat > target/doc/index.html <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>OSC 508 for Rust</title>
<meta http-equiv="refresh" content="0; url=osc508/index.html">
<a href="osc508/index.html">OSC 508 for Rust</a>
</html>
HTML
