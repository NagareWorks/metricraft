//! Persistent selectors. Adding a matcher shares the existing chain and name.
use super::{identifier, quote_len, valid_name, Result};
use std::sync::Arc;

// VM treats an empty earlier name as unset, but a later empty name
// conflicts with an existing nonempty one.
pub(super) fn check_exact_name(previous: &str, next: &str) -> Result<()> {
    if !previous.is_empty() && previous != next {
        return Err("conflicting exact metric names".into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Selector {
    pub name: Arc<str>,
    pub matchers: Option<Arc<Matcher>>,
}

#[derive(Debug)]
pub(super) struct Matcher {
    pub previous: Option<Arc<Matcher>>,
    pub label: Box<str>,
    pub op: &'static str,
    pub value: Box<str>,
    pub bytes: usize,
    pub count: usize,
    pub excludes_empty: bool,
}

impl Selector {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            matchers: None,
        }
    }

    pub fn with_matcher(&self, label: &str, op: &str, value: &str) -> Result<Self> {
        if !valid_name(label) {
            return Err("invalid label name".into());
        }
        let op = match op {
            "=" => "=",
            "!=" => "!=",
            "=~" => "=~",
            "!~" => "!~",
            _ => return Err("invalid matcher operator".into()),
        };
        let own_excludes_empty = if self.name.is_empty() {
            match op {
                "=" => !value.is_empty(),
                "!=" => value.is_empty(),
                "=~" | "!~" => {
                    let re = regex::Regex::new(&unquote_re2(value))
                        .map_err(|e| format!("invalid selector regex: {e}"))?;
                    re.is_match("") == (op == "!~")
                }
                _ => unreachable!(),
            }
        } else {
            true
        };
        let excludes_empty =
            own_excludes_empty || self.matchers.as_ref().is_some_and(|m| m.excludes_empty);
        let bytes = (if identifier(label, false) {
            label.len()
        } else {
            quote_len(label)
        })
        .saturating_add(op.len())
        .saturating_add(quote_len(value));
        let (bytes, count) = match &self.matchers {
            Some(previous) => (
                bytes.saturating_add(1).saturating_add(previous.bytes),
                previous.count.saturating_add(1),
            ),
            None => (bytes, 1),
        };
        Ok(Self {
            name: self.name.clone(),
            matchers: Some(Arc::new(Matcher {
                previous: self.matchers.clone(),
                label: label.into(),
                op,
                value: value.into(),
                bytes,
                count,
                excludes_empty,
            })),
        })
    }

    pub fn prom_valid(&self) -> bool {
        !self.name.is_empty() || self.matchers.as_ref().is_some_and(|m| m.excludes_empty)
    }

    pub fn body_bytes(&self) -> usize {
        let metric = if self.name.is_empty() {
            0
        } else {
            9usize.saturating_add(quote_len(&self.name))
        };
        metric
            .saturating_add(self.matchers.as_ref().map_or(0, |m| m.bytes))
            .saturating_add(usize::from(metric > 0 && self.matchers.is_some()))
    }

    pub fn output_bytes(&self) -> usize {
        let matcher_bytes = self.matchers.as_ref().map_or(0, |m| m.bytes);
        if !self.name.is_empty() && identifier(&self.name, true) {
            self.name.len().saturating_add(if self.matchers.is_some() {
                matcher_bytes.saturating_add(2)
            } else {
                0
            })
        } else {
            let metric = if self.name.is_empty() {
                0
            } else {
                9usize.saturating_add(quote_len(&self.name))
            };
            metric
                .saturating_add(matcher_bytes)
                .saturating_add(2)
                .saturating_add(usize::from(metric != 0 && self.matchers.is_some()))
        }
    }
}

// Translate Go/RE2 quoting and octal escapes for the empty-value check;
// preserve the user's actual RE2
// pattern in the emitted query. Escaped backslashes never open a quoted block.
pub(super) fn unquote_re2(pattern: &str) -> String {
    let mut result = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('Q') => {
                let mut literal = String::new();
                while let Some(c) = chars.next() {
                    // RE2 ends at the first \E, even in a run of backslashes.
                    if c == '\\' && chars.peek() == Some(&'E') {
                        chars.next();
                        break;
                    }
                    literal.push(c);
                }
                result.push_str(&regex::escape(&literal));
            }
            Some(c @ '0'..='7') => {
                let mut digits = String::from(c);
                for _ in 0..2 {
                    if chars.peek().is_some_and(|c| matches!(c, '0'..='7')) {
                        digits.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                }
                if c == '0' || digits.len() == 3 {
                    let value = u32::from_str_radix(&digits, 8).unwrap();
                    result.push_str(&format!("\\x{{{value:x}}}"));
                } else {
                    // Leave nonzero short forms for the caller's regex validator.
                    result.push('\\');
                    result.push_str(&digits);
                }
            }
            Some(c) => {
                result.push('\\');
                result.push(c);
            }
            None => result.push('\\'),
        }
    }
    result
}

impl Drop for Matcher {
    fn drop(&mut self) {
        // Only dismantle nodes whose last owner is being released. Shared nodes
        // are never modified, and concurrent releases cannot lose a last owner.
        let mut next = self.previous.take();
        while let Some(arc) = next {
            match Arc::into_inner(arc) {
                Some(mut matcher) => next = matcher.previous.take(),
                None => break,
            }
        }
    }
}
