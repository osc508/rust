use crate::tree::MAX_TEXT;

/// Takes one escape sequence, after its escape character, off the start of some
/// text. One that never ends loses only its first character.
fn after_escape(text: &str) -> &str {
    let bytes = text.as_bytes();
    let skip = |from: usize, kind: std::ops::RangeInclusive<u8>| {
        from + bytes[from..]
            .iter()
            .take_while(|byte| kind.contains(byte))
            .count()
    };
    let end = |at: usize, kind: std::ops::RangeInclusive<u8>| {
        bytes
            .get(at)
            .is_some_and(|byte| kind.contains(byte))
            .then_some(at + 1)
    };
    let sequence = match bytes.first() {
        Some(b'[') => end(skip(skip(1, b'0'..=b'?'), b' '..=b'/'), b'@'..=b'~'),
        Some(b']' | b'P' | b'X' | b'^' | b'_') => bytes
            .iter()
            .position(|byte| matches!(byte, 0x07 | 0x1b))
            .and_then(|at| match (bytes[at], bytes.get(at + 1)) {
                (0x07, _) => Some(at + 1),
                (_, Some(b'\\')) => Some(at + 2),
                _ => None,
            }),
        _ => None,
    };
    let sequence = sequence.or_else(|| end(skip(0, b' '..=b'/'), b'0'..=b'~'));
    &text[sequence.unwrap_or(0)..]
}

/// Text as one line, for a label. It takes out what only means something to the
/// eye: colors and other escape sequences, box drawing and blocks, a braille
/// pattern on its own, which is a frame of a spinner, and the spaces and line
/// breaks that line things up.
#[must_use]
pub fn one_line(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        plain.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        rest = after_escape(after);
        if rest.len() == after.len() {
            plain.push(' '); // like any other control character
        }
    }
    plain.push_str(rest);
    let gap = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '\u{2500}'..='\u{259f}');
    let spinner = |word: &str| {
        let mut characters = word.chars();
        matches!(characters.next(), Some('\u{2800}'..='\u{28ff}')) && characters.next().is_none()
    };
    let words: Vec<&str> = plain
        .split(gap)
        .filter(|word| !word.is_empty() && !spinner(word))
        .collect();
    words.join(" ")
}

/// Splits text into parts that each fit into one label or one announcement,
/// which are cut off otherwise. It splits at line ends or spaces if it can, and
/// drops the spaces there. Empty text has no parts.
#[must_use]
pub fn split_text(text: &str) -> Vec<&str> {
    const SPACES: [char; 6] = ['\t', '\n', '\x0b', '\x0c', '\r', ' '];
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let window = &rest[..end];
        let cut = if rest[end..].starts_with(SPACES) {
            end
        } else {
            window
                .rfind('\n')
                .filter(|line| *line >= MAX_TEXT / 2)
                .or_else(|| window.rfind(SPACES))
                .unwrap_or(end)
        };
        parts.push(rest[..cut].trim_end_matches(SPACES));
        rest = rest[cut..].trim_start_matches(SPACES);
    }
    parts.push(rest);
    parts.retain(|part| !part.is_empty());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_text_one_line() {
        for (text, line) in [
            ("", ""),
            ("  a \n\t b  ", "a b"),
            ("\x1b[1;31mred\x1b[0m text", "red text"),
            ("\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x07", "link"),
            ("\x1b(Bx", "x"),
            ("\x1b]never ends", "never ends"),
            ("a\x1bé\x1b", "a é"),
            ("│ a ──── b │", "a b"),
            ("█████░░ 50%", "50%"),
            ("⠋ Loading ⠙⠥ x", "Loading ⠙⠥ x"),
            ("a\u{a0}\u{3000}b\u{7}c", "a b c"),
            ("● on ✓", "● on ✓"),
        ] {
            assert_eq!(one_line(text), line, "{text:?}");
        }
    }

    #[test]
    fn splits_long_text() {
        let r = |text: &str, count: usize| text.repeat(count);
        for (text, parts) in [
            (String::new(), &[] as &[String]),
            (" kept  ".into(), &[" kept  ".into()]),
            (r("word ", 300), &[r("word ", 204) + "word", r("word ", 95)]),
            (
                r("a", 600) + "\n" + &r("b b", 200),
                &[r("a", 600), r("b b", 200)],
            ),
            (
                "a\n".to_owned() + &r("bb ", 400),
                &["a\n".to_owned() + &r("bb ", 340) + "bb", r("bb ", 59)],
            ),
            ("a".to_owned() + &r("\n", 2000), &["a".into()]),
            (r("é", 1000), &[r("é", 512), r("é", 488)]),
            (
                "x".to_owned() + &r("é", 600),
                &["x".to_owned() + &r("é", 511), r("é", 89)],
            ),
            (r("😀", 300), &[r("😀", 256), r("😀", 44)]),
        ] {
            assert_eq!(split_text(&text), parts);
        }
    }
}
