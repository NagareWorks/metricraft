//! PromQL's opt-in unquoted names use Unicode category L, not Alphabetic.
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

pub(super) const FEATURE: u32 = 16;

pub(in crate::expression) fn start(c: char, extended: bool) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic() || c == '_';
    }
    extended && c.general_category_group() == GeneralCategoryGroup::Letter
}

pub(in crate::expression) fn continuation(c: char, extended: bool) -> bool {
    start(c, extended) || c.is_ascii_digit() || extended && c == '.'
}

pub(in crate::expression) fn valid(value: &str, colon: bool, extended: bool) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| start(c, extended) || colon && c == ':')
        && chars.all(|c| continuation(c, extended) || colon && c == ':')
}

// Go unicode.IsPrint accepts letters, marks, numbers, punctuation,
// symbols and the ASCII space. Other runes need hex escapes.
pub(in crate::expression) fn printable(c: char) -> bool {
    use GeneralCategoryGroup::*;
    c == ' '
        || matches!(
            c.general_category_group(),
            Letter | Mark | Number | Punctuation | Symbol
        )
}

// Adapted from VictoriaMetrics/metricsql v0.87.6, lexer.go, scanIdent and
// decodeEscapeSequence. Copyright 2019-2020 VictoriaMetrics, Inc. Apache-2.0.
// Borrow the common spelling. Only an escape needs a decoded allocation.
pub(super) fn vm_word(
    source: &str,
    at: usize,
    colon: bool,
) -> Result<(usize, Option<String>), super::ParseError> {
    let mut decoded = None;
    let mut pos = at;
    let mut literal = at;
    while let Some(c) = source[pos..].chars().next() {
        if continuation(c, true) || c == ':' && colon {
            pos += c.len_utf8();
            continue;
        }
        if c != '\\' {
            break;
        }
        let invalid =
            || super::ParseError::new(pos, pos + 1, "invalid MetricsQL identifier escape");
        let tail = &source[pos + 1..];
        let (value, size) = vm_escape(tail).ok_or_else(invalid)?;
        let name = decoded.get_or_insert_with(String::new);
        name.push_str(&source[literal..pos]);
        name.push(value);
        pos += 1 + size;
        literal = pos;
    }
    if let Some(name) = &mut decoded {
        name.push_str(&source[literal..pos]);
    }
    Ok((pos, decoded))
}

// MetricsQL v0.87.6 decodeEscapeSequence reads four digits even after
// uppercase U. Go appends an isolated surrogate as the replacement rune,
// but uses a decoded U+FFFD itself as the invalid-escape sentinel.
fn vm_escape(tail: &str) -> Option<(char, usize)> {
    let c = tail.chars().next()?;
    let width = match c {
        'x' | 'X' => 2,
        'u' | 'U' => 4,
        _ => {
            return (printable(c) && c != char::REPLACEMENT_CHARACTER).then_some((c, c.len_utf8()))
        }
    };
    let digits = tail.get(1..=width)?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(digits, 16).ok()?;
    (n != 0xfffd).then_some((
        char::from_u32(n).unwrap_or(char::REPLACEMENT_CHARACTER),
        width + 1,
    ))
}

// parseIdentList checks the encoded prefix before calling unescapeIdent.
// An invalid escape later in a quoted name stays literal.
pub(super) fn vm_quoted_modifier(raw: &str) -> Option<String> {
    let first = raw.chars().next()?;
    if first == '\\' {
        vm_escape(&raw[1..])?;
    } else if first != ':' && !start(first, true) {
        return None;
    }
    Some(vm_unescape(raw))
}

// Selector labels and quoted metric shorthand use unescapeIdent without
// the modifier list's prefix check. An empty quoted label is valid here.
pub(super) fn vm_unescape(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((head, tail)) = rest.split_once('\\') {
        text.push_str(head);
        if let Some((c, size)) = vm_escape(tail) {
            text.push(c);
            rest = &tail[size..];
        } else {
            text.push('\\');
            rest = tail;
        }
    }
    text.push_str(rest);
    text
}
