//! Produce a scratch regex for syntax validation and empty-label checks.
//! Only the original RE2 expression is stored or sent to a backend.
use super::{ParseErrorKind, Validation};
use std::fmt::Write;

pub(super) struct Pattern {
    pub text: String,
    // Empty quoted blocks and bare flag groups reset the repeat check
    // without pushing an atom. Offsets refer to the scratch pattern.
    pub boundaries: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Outside,
    Start,
    Negated,
    Scalar,
    RangeEnd,
    Complete,
}

pub(super) fn translate(source: &str) -> Result<Pattern, (ParseErrorKind, &'static str)> {
    use Class::*;
    let mut text = String::with_capacity(source.len());
    let mut boundaries = Vec::new();
    let mut chars = source.chars();
    let mut class = Outside;
    // After a failed scan no later [: can have a closing :].
    let mut posix_possible = true;
    while let Some(c) = chars.next() {
        let tail = chars.as_str();
        if c == '\\' {
            let Some(escape) = chars.next() else {
                return Err((Validation, "trailing regex escape"));
            };
            match escape {
                'Q' if class != Outside => {
                    return Err((
                        Validation,
                        "RE2 quoting is not allowed inside character classes",
                    ))
                }
                'Q' => {
                    // The first \E closes the block, even in a run of backslashes.
                    let rest = chars.as_str();
                    let (literal, after) = rest.split_once(r"\E").unwrap_or((rest, ""));
                    chars = after.chars();
                    if literal.is_empty() {
                        boundary(&mut chars, &mut text, &mut boundaries);
                    } else {
                        text.push_str(&regex::escape(literal));
                    }
                }
                '0'..='7' => {
                    let mut n = escape.to_digit(8).unwrap();
                    let mut digits = 1;
                    while digits < 3 {
                        let Some(next) = chars.clone().next().and_then(|v| v.to_digit(8)) else {
                            break;
                        };
                        chars.next();
                        digits += 1;
                        n = n * 8 + next;
                    }
                    if digits == 1 && escape != '0' {
                        return Err((Validation, "RE2 does not support backreferences"));
                    }
                    write!(text, r"\x{{{n:x}}}").unwrap();
                }
                'x' | 'p' | 'P' => {
                    let rest = chars.as_str();
                    let len = if rest.starts_with('{') {
                        rest.find('}').map(|i| i + 1)
                    } else {
                        Some(if escape == 'x' { 2 } else { 1 })
                    };
                    let body = token(&mut chars, len)?;
                    if escape == 'x' {
                        text.push_str(r"\x");
                        text.push_str(body);
                    } else {
                        if !super::properties::known(body) {
                            return Err((Validation, "unknown RE2 Unicode property"));
                        }
                        // This buffer only checks structure and nullability.
                        // Every property consumes one rune on success, even
                        // when Go and Rust have different Unicode tables.
                        text.push_str(r"\p{Cc}");
                    }
                }
                _ => {
                    text.push('\\');
                    text.push(escape);
                }
            }
            if class != Outside {
                class = if matches!(escape, 'p' | 'P' | 'd' | 'D' | 's' | 'S' | 'w' | 'W') {
                    if class == RangeEnd {
                        return Err((Validation, "class cannot end a regex character range"));
                    }
                    Complete
                } else if class == RangeEnd {
                    Complete
                } else {
                    Scalar
                };
            }
            continue;
        }
        match (class, c) {
            (Outside, '(') if tail.starts_with('?') => {
                let end = tail.find([':', '>', ')']).map(|i| i + 1);
                let header = token(&mut chars, end)?;
                if opens_group(header)? {
                    text.push_str("(?:");
                } else {
                    boundary(&mut chars, &mut text, &mut boundaries);
                }
                continue;
            }
            (Outside, '[') => class = Start,
            (Outside, '{') if !counted(tail) => text.push('\\'),
            (Outside, _) => {}
            (Start, '^') => class = Negated,
            (Scalar | Complete, ']') => class = Outside,
            (Scalar, '-') if !tail.starts_with(']') => class = RangeEnd,
            _ => {
                if c == '[' && class != RangeEnd && posix_possible && tail.starts_with(':') {
                    if let Some(end) = tail[1..].find(":]") {
                        let name = &tail[1..1 + end];
                        if !super::properties::posix(name) {
                            return Err((Validation, "unknown RE2 POSIX class"));
                        }
                        text.push('[');
                        text.push_str(token(&mut chars, Some(end + 3))?);
                        class = Complete;
                        continue;
                    }
                    posix_possible = false;
                }
                class = if class == RangeEnd { Complete } else { Scalar };
                // RE2 has no nested sets or set operations. A leading ] is
                // literal, and a dash after a class or range starts a new atom.
                if matches!(c, '[' | ']' | '-' | '&' | '~') {
                    write!(text, r"\x{:02x}", c as u32).unwrap();
                    continue;
                }
            }
        }
        text.push(c);
    }
    Ok(Pattern { text, boundaries })
}

// Empty blocks do not create an atom. In `a+(?i)?` and `a+\Q\E?` the
// final ? applies to a+ instead of changing its greediness.
fn boundary(chars: &mut std::str::Chars<'_>, text: &mut String, boundaries: &mut Vec<usize>) {
    boundaries.push(text.len());
    if chars.as_str().starts_with('?') {
        chars.next();
        text.push_str("{0,1}");
    }
}

// Capture names and flags affect the backend's matching or submatches,
// but not whether the expression matches the empty string. Keep their
// original spelling in the AST. Only grouping survives in the scratch text.
fn opens_group(header: &str) -> Result<bool, (ParseErrorKind, &'static str)> {
    if let Some(name) = header
        .strip_prefix("?P<")
        .or_else(|| header.strip_prefix("?<"))
    {
        if let Some(name) = name.strip_suffix('>') {
            if !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return Ok(true);
            }
        }
        return Err((Validation, "invalid RE2 capture name"));
    }

    let flags = &header[1..];
    if let Some(flags) = flags.strip_suffix([':', ')']) {
        let valid = |s: &str| s.bytes().all(|c| matches!(c, b'i' | b'm' | b's' | b'U'));
        let (on, off) = flags.split_once('-').unwrap_or((flags, ""));
        if !flags.ends_with('-') && valid(on) && valid(off) {
            return Ok(header.ends_with(':'));
        }
    }
    Err((Validation, "invalid RE2 group flags"))
}

// An escape or group header is a single token. Dropping an empty
// quoted block inside it would turn invalid input such as \x\Q\E41
// into a valid hex escape.
fn token<'a>(
    chars: &mut std::str::Chars<'a>,
    len: Option<usize>,
) -> Result<&'a str, (ParseErrorKind, &'static str)> {
    let rest = chars.as_str();
    let part = len
        .and_then(|len| rest.get(..len))
        .filter(|s| !s.contains('\\'))
        .ok_or((Validation, "incomplete regex escape or group header"))?;
    *chars = rest[part.len()..].chars();
    Ok(part)
}

// Go treats a malformed count, including a multi-digit number starting
// with 0, as literal text. A well-formed count must still pass range checks.
fn counted(tail: &str) -> bool {
    fn number(input: &str) -> Option<&str> {
        let rest = input.trim_start_matches(|c: char| c.is_ascii_digit());
        let n = input.len() - rest.len();
        (n > 0 && (n == 1 || !input.starts_with('0'))).then_some(rest)
    }
    let Some(rest) = number(tail) else {
        return false;
    };
    match rest.strip_prefix(',') {
        Some(upper) => upper.starts_with('}') || number(upper).is_some_and(|s| s.starts_with('}')),
        None => rest.starts_with('}'),
    }
}
