//! Produce a scratch regex for syntax validation and empty-label checks.
//! Only the original RE2 expression is stored or sent to a backend.
use super::{ParseErrorKind, Validation};
use std::fmt::Write;

pub(super) struct Pattern {
    pub text: String,
    // In RE2 an empty quoted block resets the consecutive-repeat check
    // without pushing an atom. Offsets refer to the scratch pattern.
    pub boundaries: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Outside,
    Start,
    Negated,
    Item,
    Posix,
}

pub(super) fn translate(source: &str) -> Result<Pattern, (ParseErrorKind, &'static str)> {
    use Class::*;
    let mut text = String::with_capacity(source.len());
    let mut boundaries = Vec::new();
    let mut chars = source.chars();
    let mut class = Outside;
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
                        boundaries.push(text.len());
                        if after.starts_with('?') {
                            // `a+\Q\E?` makes `a+` optional, not lazy.
                            chars.next();
                            text.push_str("{0,1}");
                        }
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
                _ => {
                    text.push('\\');
                    text.push(escape);
                    if matches!(escape, 'x' | 'p' | 'P') {
                        let rest = chars.as_str();
                        let len = if rest.starts_with('{') {
                            rest.find('}').map(|i| i + 1)
                        } else {
                            Some(if escape == 'x' { 2 } else { 1 })
                        };
                        text.push_str(token(&mut chars, len)?);
                    }
                }
            }
            if class != Outside {
                class = Item;
            }
            continue;
        }
        match (class, c) {
            (Outside, '(') if tail.starts_with('?') => {
                let end = tail.find([':', '>', ')']).map(|i| i + 1);
                text.push('(');
                text.push_str(token(&mut chars, end)?);
                continue;
            }
            (Outside, '[') => class = Start,
            (Outside, '{') if !counted(tail) => text.push('\\'),
            (Outside, _) => {}
            (Start, '^') => class = Negated,
            (Posix, ':') if tail.starts_with(']') => {
                chars.next();
                text.push_str(":]");
                class = Item;
                continue;
            }
            (Posix, _) => {}
            (_, '[') if tail.starts_with(':') => class = Posix,
            (Item, ']') => class = Outside,
            _ => class = Item, // A leading ] (also after ^) is literal.
        }
        text.push(c);
    }
    Ok(Pattern { text, boundaries })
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
