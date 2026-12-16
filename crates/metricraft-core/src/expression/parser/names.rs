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
    quoted: bool,
) -> Result<(usize, Option<String>), super::ParseError> {
    let mut decoded = None;
    let mut pos = at;
    let mut literal = at;
    while let Some(c) = source[pos..].chars().next() {
        if (quoted && c != '\\') || continuation(c, true) || c == ':' && colon {
            pos += c.len_utf8();
            continue;
        }
        if c != '\\' {
            break;
        }
        let invalid =
            || super::ParseError::new(pos, pos + 1, "invalid MetricsQL identifier escape");
        let tail = &source[pos + 1..];
        let code = tail.chars().next().ok_or_else(invalid)?;
        let width = match code {
            'x' | 'X' => 2,
            'u' | 'U' => 4,
            _ => 0,
        };
        let (value, size) = if width == 0 {
            if !printable(code) {
                return Err(invalid());
            }
            (code, code.len_utf8())
        } else {
            let digits = tail
                .get(1..=width)
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(invalid)?;
            let n = u32::from_str_radix(digits, 16).map_err(|_| invalid())?;
            (char::from_u32(n).ok_or_else(invalid)?, width + 1)
        };
        if value.is_control() || value == char::REPLACEMENT_CHARACTER {
            return Err(invalid());
        }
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
