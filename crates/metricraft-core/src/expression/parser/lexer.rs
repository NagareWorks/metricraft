//! Bounded UTF-8 lexer. Tokens borrow source text; only decoded text allocates.
use super::{Mode, ParseError, ParseErrorKind};

#[derive(Debug)]
pub(super) enum Value<'a> {
    Word(&'a str),
    Escaped(String),
    QuotedIdent(Box<ParseError>),
    Number(&'a str),
    String(String),
    Symbol(&'a str),
    End,
}

#[derive(Debug)]
pub(super) struct Token<'a> {
    pub value: Value<'a>,
    pub start: usize,
    pub end: usize,
}

impl Token<'_> {
    pub fn text(&self) -> &str {
        match &self.value {
            Value::Word(s) | Value::Number(s) | Value::Symbol(s) => s,
            _ => "",
        }
    }
}

pub(super) fn lex(
    source: &str,
    limit: usize,
    extended_names: bool,
    mode: Mode,
) -> Result<Vec<Token<'_>>, ParseError> {
    let mut tokens = Vec::new();
    let mut pos = 0;
    let mut brackets = 0usize;
    while pos < source.len() {
        let c = source[pos..].chars().next().unwrap();
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            pos += 1;
            continue;
        }
        if c == '#' {
            pos += source[pos..]
                .find(|c| c == '\n' || mode == Mode::PromQl && c == '\r')
                .unwrap_or(source.len() - pos);
            continue;
        }
        if tokens.len() >= limit {
            return Err(ParseError::kind(
                ParseErrorKind::Limit,
                pos,
                pos,
                "token limit exceeded",
            ));
        }
        let start = pos;
        let value = if matches!(c, '"' | '\'' | '`') {
            match string(source, start, c, mode) {
                Ok((value, end)) => {
                    pos = end;
                    Value::String(value)
                }
                // A valid VM label may have escapes that a string cannot
                // decode. Leave that decision to the identifier context.
                Err(error) if mode == Mode::MetricsQl => {
                    let Some(end) = quoted_end(source, start, c) else {
                        return Err(error);
                    };
                    pos = end;
                    Value::QuotedIdent(Box::new(error))
                }
                Err(error) => return Err(error),
            }
        } else if c.is_ascii_digit()
            || c == '.'
                && source
                    .as_bytes()
                    .get(pos + 1)
                    .is_some_and(u8::is_ascii_digit)
        {
            let duration_end = if mode == Mode::MetricsQl {
                vm_duration_end(source.as_bytes(), start)?
            } else {
                start
            };
            if duration_end > start {
                pos = duration_end;
            } else if mode == Mode::MetricsQl
                && source[pos..]
                    .get(..2)
                    .is_some_and(|s| matches!(s, "0x" | "0X" | "0b" | "0B" | "0o" | "0O"))
            {
                return Err(ParseError::kind(
                    ParseErrorKind::Unsupported,
                    start,
                    start + 2,
                    "MetricsQL non-decimal literal parsing is not implemented yet",
                ));
            } else if source[pos..].starts_with("0x") || source[pos..].starts_with("0X") {
                pos = super::numbers::hex_end(source, pos)
                    .map_err(|(end, message)| ParseError::new(start, end, message))?;
            } else {
                pos += 1;
                while pos < source.len() {
                    let b = source.as_bytes()[pos];
                    if mode == Mode::MetricsQl && b.is_ascii_alphabetic() {
                        let len = vm_multiplier_len(&source.as_bytes()[pos..]);
                        if len > 0 {
                            pos += len;
                            // An adjacent identifier must be a modifier or an
                            // operator. In particular, .5ms cannot become an
                            // unsupported .5m followed by an unrelated s.
                            let rest = &source[pos..];
                            let word = rest
                                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                                .next()
                                .unwrap_or_default();
                            if !word.is_empty()
                                && ![
                                    "if",
                                    "ifnot",
                                    "default",
                                    "and",
                                    "atan2",
                                    "or",
                                    "unless",
                                    "offset",
                                    "keep_metric_names",
                                ]
                                .iter()
                                .any(|op| word.eq_ignore_ascii_case(op))
                            {
                                return Err(ParseError::new(
                                    start,
                                    pos + word.len(),
                                    "invalid numeric suffix",
                                ));
                            }
                            break;
                        }
                    }
                    // VM numbers may touch an operator. The words and,
                    // atan2, or, unless and offset start outside its unit
                    // alphabet. Keep d and i attached for durations.
                    if mode == Mode::MetricsQl
                        && matches!(b.to_ascii_lowercase(), b'a' | b'o' | b'u')
                    {
                        break;
                    }
                    if b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_')
                        || matches!(b, b'+' | b'-')
                            && matches!(source.as_bytes()[pos - 1], b'e' | b'E')
                    {
                        pos += 1;
                    } else {
                        break;
                    }
                }
            }
            Value::Number(&source[start..pos])
        } else if mode == Mode::MetricsQl
            && (c == '\\' || super::names::start(c, true) || c == ':' && brackets == 0)
        {
            let (end, decoded) = super::names::vm_word(source, start, brackets == 0, false)?;
            pos = end;
            match decoded {
                Some(s) => Value::Escaped(s),
                None => Value::Word(&source[start..pos]),
            }
        } else if super::names::start(c, extended_names) || c == ':' && brackets == 0 {
            pos += c.len_utf8();
            while let Some(c) = source[pos..].chars().next() {
                if super::names::continuation(c, extended_names) || c == ':' && brackets == 0 {
                    pos += c.len_utf8();
                } else {
                    break;
                }
            }
            Value::Word(&source[start..pos])
        } else {
            if mode == Mode::MetricsQl && (c == '$' || c == '.' || !c.is_ascii()) {
                return Err(ParseError::kind(
                    ParseErrorKind::Unsupported,
                    start,
                    start + c.len_utf8(),
                    "MetricsQL extended identifiers and placeholders are not implemented yet",
                ));
            }
            let two = source.get(pos..pos + 2).unwrap_or("");
            if matches!(two, "==" | "!=" | "=~" | "!~" | ">=" | "<=" | "</" | ">/") {
                pos += 2;
            } else if "{}()[],:@+-*/%^=<>".contains(c) {
                if c == '[' {
                    brackets += 1;
                }
                if c == ']' {
                    brackets = brackets.saturating_sub(1);
                }
                pos += 1;
            } else {
                return Err(ParseError::new(
                    start,
                    start + c.len_utf8(),
                    "unexpected character",
                ));
            }
            Value::Symbol(&source[start..pos])
        };
        tokens.push(Token {
            value,
            start,
            end: pos,
        });
    }
    tokens.push(Token {
        value: Value::End,
        start: pos,
        end: pos,
    });
    Ok(tokens)
}

// A multiplier can touch the next operator (1MiBif up). Read its
// longest spelling before deciding where the identifier starts.
pub(super) fn vm_multiplier_len(bytes: &[u8]) -> usize {
    match bytes {
        [b'k' | b'K' | b'm' | b'M' | b'g' | b'G' | b't' | b'T', rest @ ..] => match rest {
            [b'i' | b'I', b'b' | b'B', ..] => 3,
            [b'i' | b'I' | b'b' | b'B', ..] => 2,
            _ => 1,
        },
        _ => 0,
    }
}

// VM reads a duration before it tries an ordinary number. End at the
// last whole component, so 1sif and 1sdefault leave the operator intact.
// A contiguous minus can start a component even in front of an identifier.
pub(super) fn vm_duration_end(bytes: &[u8], start: usize) -> Result<usize, ParseError> {
    let mut end = start;
    loop {
        let signed = end != start && bytes.get(end) == Some(&b'-');
        let mut i = end + usize::from(signed);
        let digits = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == digits && !signed {
            break;
        }
        if bytes.get(i) == Some(&b'.') {
            i += 1;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        let size = match &bytes[i..] {
            [b'm' | b'M', b's' | b'S', ..] => 2,
            // Mi and MB are size multipliers. A standalone M is a million.
            [b'm', b'i' | b'I' | b'b' | b'B', ..] => break,
            [b'm', ..] => 1,
            [unit, ..]
                if matches!(
                    unit.to_ascii_lowercase(),
                    b's' | b'h' | b'd' | b'w' | b'y' | b'i'
                ) =>
            {
                1
            }
            _ => break,
        };
        // The sign on a later component belongs to this same token. VM
        // allows -.5m there, but not an empty or non-finite magnitude.
        if !std::str::from_utf8(&bytes[digits..i])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(f64::is_finite)
        {
            return Err(ParseError::new(end, i + size, "invalid duration magnitude"));
        }
        end = i + size;
    }
    Ok(end)
}

fn quoted_end(source: &str, start: usize, quote: char) -> Option<usize> {
    let mut chars = source[start + 1..].char_indices();
    while let Some((offset, c)) = chars.next() {
        if c == quote {
            return Some(start + offset + 2);
        }
        if c == '\\' {
            chars.next()?;
        }
    }
    None
}

fn string(
    source: &str,
    start: usize,
    quote: char,
    mode: Mode,
) -> Result<(String, usize), ParseError> {
    let mut bytes = Vec::new();
    let mut pos = start + 1;
    let error = |end, message| ParseError::new(start, end, message);
    while pos < source.len() {
        let c = source[pos..].chars().next().unwrap();
        pos += c.len_utf8();
        if mode == Mode::PromQl && c == '\u{fffd}' {
            return Err(error(
                pos,
                "literal replacement character is rejected by PromQL; use a Unicode escape",
            ));
        }
        if c == quote {
            if mode == Mode::MetricsQl
                && quote == '`'
                && source.as_bytes().get(pos - 2) == Some(&b'\\')
            {
                return Err(ParseError::kind(
                    ParseErrorKind::Unsupported,
                    start,
                    pos,
                    "escaped raw-string delimiters are not supported",
                ));
            }
            return String::from_utf8(bytes)
                .map(|value| (value, pos))
                .map_err(|_| {
                    ParseError::kind(
                        ParseErrorKind::Unsupported,
                        start,
                        pos,
                        "non-UTF-8 string bytes cannot be represented by the AST",
                    )
                });
        }
        if c != '\\' || quote == '`' {
            if mode == Mode::MetricsQl && quote == '`' && c == '\r' {
                continue;
            }
            if quote != '`' && c == '\n' {
                return Err(error(pos, "newline in quoted string"));
            }
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        let escape = source[pos..]
            .chars()
            .next()
            .ok_or_else(|| error(pos, "unterminated escape"))?;
        pos += escape.len_utf8();
        let decoded = match escape {
            'a' => Some(7),
            'b' => Some(8),
            'f' => Some(12),
            'n' => Some(10),
            'r' => Some(13),
            't' => Some(9),
            'v' => Some(11),
            '\\' => Some(b'\\'),
            q if q == quote => Some(q as u8),
            _ => None,
        };
        if let Some(byte) = decoded {
            bytes.push(byte);
            continue;
        }
        let (width, radix, begin) = match escape {
            'x' => (2, 16, pos),
            'u' => (4, 16, pos),
            'U' => (8, 16, pos),
            '0'..='7' => (3, 8, pos - 1),
            _ => return Err(error(pos, "invalid string escape")),
        };
        let end = begin + width;
        let digits = source
            .get(begin..end)
            .ok_or_else(|| error(pos, "incomplete string escape"))?;
        if !digits.bytes().all(|byte| {
            if radix == 16 {
                byte.is_ascii_hexdigit()
            } else {
                matches!(byte, b'0'..=b'7')
            }
        }) {
            return Err(error(end, "invalid string escape digits"));
        }
        let n =
            u32::from_str_radix(digits, radix).map_err(|_| error(end, "invalid string escape"))?;
        pos = end;
        if matches!(escape, 'u' | 'U') {
            let c = char::from_u32(n).ok_or_else(|| error(end, "invalid Unicode scalar"))?;
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            bytes.push(u8::try_from(n).map_err(|_| error(end, "byte escape exceeds 255"))?);
        }
    }
    Err(error(pos, "unterminated string"))
}
