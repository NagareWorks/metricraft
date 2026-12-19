//! Shared decimal conversion and dialect-specific literal boundaries.
use super::{ParseErrorKind as Error, Parser, Result, Value};

// Prometheus 3.15 treats e/E at scan boundaries as exponents even in hex.
// In particular, 0xE+2 is a sum, while 0x1E+2 is one invalid numeric token.
pub(super) fn hex_end(
    source: &str,
    start: usize,
) -> std::result::Result<usize, (usize, &'static str)> {
    let bytes = source.as_bytes();
    let mut pos = start + 2;
    let mut exponent = false;
    if bytes.get(pos) == Some(&b'_') {
        pos += 1;
    }
    if bytes.get(pos).is_some_and(u8::is_ascii_hexdigit) {
        pos += 1;
    }
    while let Some(&c) = bytes.get(pos) {
        match c {
            b'.' => return Err((pos + 1, "fractional hexadecimal literals are not allowed")),
            b'e' | b'E' | b'_' => {
                if c != b'_' {
                    if exponent {
                        return Err((pos + 1, "repeated exponent in hexadecimal literal"));
                    }
                    exponent = true;
                }
                pos += 1;
                if c != b'_' && bytes.get(pos).is_some_and(|c| matches!(c, b'+' | b'-')) {
                    pos += 1;
                }
                if bytes
                    .get(pos)
                    .is_none_or(|c| matches!(c, b'.' | b'_' | b'e' | b'E'))
                {
                    return Err((pos, "invalid hexadecimal numeric separator or exponent"));
                }
            }
            c if c.is_ascii_hexdigit() => {
                while bytes.get(pos).is_some_and(u8::is_ascii_hexdigit) {
                    pos += 1;
                }
            }
            c if c.is_ascii_alphanumeric() => return Err((pos + 1, "invalid hexadecimal digit")),
            _ => break,
        }
    }
    Ok(pos)
}

pub(super) fn number(text: &str) -> std::result::Result<f64, &'static str> {
    if text.eq_ignore_ascii_case("inf") {
        return Ok(f64::INFINITY);
    }
    if text.eq_ignore_ascii_case("nan") {
        return Ok(f64::NAN);
    }
    let hex = text.starts_with("0x") || text.starts_with("0X");
    for (i, byte) in text.bytes().enumerate() {
        if byte == b'_' {
            let digit = |b: u8| {
                if hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
            };
            if !(i == 2 && hex || i > 0 && digit(text.as_bytes()[i - 1]))
                || !text.as_bytes().get(i + 1).is_some_and(|b| digit(*b))
            {
                return Err("invalid numeric separator");
            }
        }
    }
    let clean = text.replace('_', "");
    if hex {
        return i64::from_str_radix(&clean[2..], 16)
            .map(|v| v as f64)
            .map_err(|_| "invalid hexadecimal integer");
    }
    // Prometheus tries signed base-0 integers first, then decimal floating point.
    if clean.starts_with('0') && clean.len() > 1 && clean.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(value) = i64::from_str_radix(&clean, 8) {
            return Ok(value as f64);
        }
    }
    if let Ok(value) = clean.parse::<f64>() {
        return if value.is_finite() {
            Ok(value)
        } else {
            Err("numeric literal overflow")
        };
    }
    if text.contains('_') {
        return Err("numeric separators are not allowed in durations");
    }
    duration(text)
}

fn duration(text: &str) -> std::result::Result<f64, &'static str> {
    let mut rest = text;
    let mut previous = 8;
    let mut milliseconds = 0u64;
    while !rest.is_empty() {
        let count = rest.bytes().take_while(|c| c.is_ascii_digit()).count();
        let amount = rest[..count]
            .parse::<u64>()
            .map_err(|_| "invalid duration literal")?;
        rest = &rest[count..];
        let (unit, rank, factor) = if rest.starts_with("ms") {
            ("ms", 1, 1)
        } else {
            match rest.as_bytes().first() {
                Some(b'y') => ("y", 7, 31_536_000_000),
                Some(b'w') => ("w", 6, 604_800_000),
                Some(b'd') => ("d", 5, 86_400_000),
                Some(b'h') => ("h", 4, 3_600_000),
                Some(b'm') => ("m", 3, 60_000),
                Some(b's') => ("s", 2, 1000),
                _ => return Err("invalid numeric or duration literal"),
            }
        };
        if rank >= previous {
            return Err("duration units must be unique and descending");
        }
        previous = rank;
        rest = &rest[unit.len()..];
        milliseconds = amount
            .checked_mul(factor)
            .and_then(|v| milliseconds.checked_add(v))
            .ok_or("duration overflow")?;
    }
    if previous == 8 || milliseconds > (i64::MAX as u64 / 1_000_000) {
        return Err("duration out of range");
    }
    // Match Go time.Duration.Seconds(): round the fractional seconds first,
    // then add whole seconds. One division can change comparison results.
    Ok((milliseconds / 1000) as f64 + (milliseconds % 1000) as f64 / 1000.0)
}

// VM tries durations first. After that, a size unit may touch a word
// operator. Read the longest multiplier (1KiBif up, 1Kiif up).
fn multiplier(bytes: &[u8]) -> Option<(usize, f64)> {
    let power = match bytes.first()?.to_ascii_lowercase() {
        b'k' => 1,
        b'm' => 2,
        b'g' => 3,
        b't' => 4,
        _ => return None,
    };
    let binary = matches!(bytes.get(1), Some(b'i' | b'I'));
    let end = 1 + usize::from(binary);
    let len = end + usize::from(matches!(bytes.get(end), Some(b'b' | b'B')));
    let base: f64 = if binary { 1024.0 } else { 1000.0 };
    Some((len, base.powi(power)))
}

fn prefix(bytes: &[u8]) -> Option<u32> {
    match bytes {
        [b'0', b'x' | b'X', ..] => Some(16),
        [b'0', b'o' | b'O', ..] => Some(8),
        [b'0', b'b' | b'B', ..] => Some(2),
        _ => None,
    }
}

// Only validated, finite template numbers reach this check. A shared
// argument can appear in many windows, so don't reparse its digits per use.
pub(in super::super) fn vm_seconds_spelling(text: &str) -> bool {
    prefix(text.as_bytes()).is_none()
        && !text.as_bytes().last().is_some_and(u8::is_ascii_alphabetic)
}

pub(super) fn vm_number_end(bytes: &[u8], start: usize) -> usize {
    let digits = |mut i| {
        while matches!(bytes.get(i), Some(b'0'..=b'9' | b'_')) {
            i += 1;
        }
        i
    };
    match prefix(&bytes[start..]) {
        Some(16) => {
            // E is a hex digit, even immediately before a sign.
            let mut i = start + 2;
            while bytes.get(i).is_some_and(u8::is_ascii_hexdigit) {
                i += 1;
            }
            return i;
        }
        Some(_) => return digits(start + 2),
        None => {}
    }
    let mut end = digits(start);
    if bytes.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if let Some((len, _)) = multiplier(&bytes[end..]) {
        return end + len;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        end += 1;
        if matches!(bytes.get(end), Some(b'+' | b'-')) {
            end += 1;
        }
        end = digits(end);
    }
    end
}

fn vm_scalar(text: &str) -> std::result::Result<f64, &'static str> {
    if let Some(radix) = prefix(text.as_bytes()) {
        let digits = text[2..].strip_prefix('_').unwrap_or(&text[2..]);
        if digits.split('_').any(str::is_empty) {
            return Err("invalid numeric separator");
        }
        return i64::from_str_radix(&digits.replace('_', ""), radix)
            .map(|value| value as f64)
            .map_err(|_| "invalid or overflowing integer");
    }
    if text.eq_ignore_ascii_case("inf") || text.eq_ignore_ascii_case("nan") {
        return number(text);
    }
    let magnitude = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = &text.as_bytes()[magnitude.len()..];
    let factor = if unit.is_empty() {
        1.0
    } else {
        // A leading zero followed by a digit selects Go's base-0 path.
        // Its float fallback accepts decimals but never size units.
        if matches!(text.as_bytes(), [b'0', b'0'..=b'9', ..])
            || !magnitude
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'_'))
        {
            return Err("invalid multiplier magnitude");
        }
        multiplier(unit)
            .filter(|(len, _)| *len == unit.len())
            .ok_or("invalid numeric suffix")?
            .1
    };
    if magnitude
        .split_once(['e', 'E'])
        .is_some_and(|(_, e)| e.contains('_'))
    {
        return Err("numeric separators are not allowed in MetricsQL exponents");
    }
    let mut value = number(magnitude)?;
    // Only an actual digit in the second byte selects octal. 0_10 is ten.
    if magnitude.starts_with("0_") {
        value = magnitude
            .replace('_', "")
            .parse()
            .map_err(|_| "invalid decimal literal")?;
    }
    Ok(value * factor)
}

// Builder literals normalize to a scalar usable in either dialect. Only
// consume a single token, even if the prefix is a valid query on its own.
pub(in super::super) fn extended_numeric(
    input: &str,
) -> Option<std::result::Result<f64, &'static str>> {
    let text = input.strip_prefix(['-', '+']).unwrap_or(input);
    let bytes = text.as_bytes();
    let value = match prefix(bytes) {
        Some(16) if hex_end(text, 0).is_ok_and(|end| end == text.len()) => number(text),
        Some(_) if vm_number_end(bytes, 0) == text.len() => vm_scalar(text),
        Some(_) => Err("invalid or incomplete base-prefixed integer"),
        None => {
            let magnitude = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let unit = &bytes[magnitude.len()..];
            // A bare lowercase m denotes minutes in both query languages.
            if unit == b"m" || multiplier(unit).is_none() {
                return None;
            }
            if magnitude.is_empty()
                || !magnitude.bytes().any(|c| c.is_ascii_digit())
                || vm_number_end(bytes, 0) != text.len()
            {
                return Some(Err("invalid size literal"));
            }
            vm_scalar(text)
        }
    };
    Some(value.and_then(|n| {
        if !n.is_finite() {
            return Err("numeric literal overflow");
        }
        Ok(if input.starts_with('-') { -n } else { n })
    }))
}

impl Parser<'_> {
    pub(super) fn vm_number(&self, start: usize, text: &str) -> Result<f64> {
        vm_scalar(text)
            .map_err(|message| super::ParseError::new(start, start + text.len(), message))
    }

    pub(super) fn signed_number(&mut self) -> Result<f64> {
        let negative = self.eat("-");
        if !negative {
            self.eat("+");
        }
        let text = self.current().text();
        if !matches!(self.current().value, Value::Number(_))
            && !text.eq_ignore_ascii_case("inf")
            && !text.eq_ignore_ascii_case("nan")
        {
            return Err(self.error(Error::Syntax, "expected a numeric or duration literal"));
        }
        let value = if self.mode == super::Mode::MetricsQl {
            self.vm_number(self.current().start, text)?
        } else {
            number(text).map_err(|message| self.error(Error::Syntax, message))?
        };
        self.index += 1;
        Ok(if negative { -value } else { value })
    }
}
