//! Persistent selectors. Adding a matcher shares the existing chain and name.
use super::{identifier, quote_len, valid_name, Mode, Result};
use std::sync::Arc;

// VM treats an empty earlier name as unset, but a later empty name
// conflicts with an existing nonempty one.
pub(super) fn check_exact_name(previous: &[u8], next: &[u8]) -> Result<()> {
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
    pub label: Box<[u8]>,
    pub op: &'static str,
    pub value: Box<[u8]>,
    bytes: usize,
    vm_bytes: usize,
    pub count: usize,
    pub excludes_empty: bool,
    has_name_filter: bool,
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
        self.with_fields(label.as_bytes(), op, value.as_bytes())
    }

    pub fn with_fields(&self, label: &[u8], op: &str, value: &[u8]) -> Result<Self> {
        let op = match op {
            "=" => "=",
            "!=" => "!=",
            "=~" => "=~",
            "!~" => "!~",
            _ => return Err("invalid matcher operator".into()),
        };
        let text = std::str::from_utf8(value).ok();
        // Prometheus skips RE2 for a literal or a disjunction of literals.
        // A regex requiring compilation must have valid UTF-8 even on a
        // named metric. The rendering pass rejects all byte regexes in VM.
        if text.is_none()
            && matches!(op, "=~" | "!~")
            && value.iter().any(|b| br"\.+*?()[]{}^$".contains(b))
        {
            return Err("invalid UTF-8 in regular expression".into());
        }
        let own_excludes_empty = if self.name.is_empty() {
            match op {
                "=" => !value.is_empty(),
                "!=" => value.is_empty(),
                "=~" | "!~" => {
                    let empty = match text {
                        Some(s) => super::parser::regex::matches_empty(s)?,
                        None => value.split(|&b| b == b'|').any(<[u8]>::is_empty),
                    };
                    empty == (op == "!~")
                }
                _ => unreachable!(),
            }
        } else {
            true
        };
        let excludes_empty =
            own_excludes_empty || self.matchers.as_ref().is_some_and(|m| m.excludes_empty);
        // Cache each chain total. Extending either dialect stays O(1) in
        // the number of matchers already shared with the original selector.
        let (prom, vm) = match std::str::from_utf8(label) {
            Ok(name) => super::render::selector_label_sizes(name),
            Err(_) => {
                let size = super::render::byte_string_len(label);
                (size, size)
            }
        };
        let suffix = op
            .len()
            .saturating_add(text.map_or_else(|| super::render::byte_string_len(value), quote_len));
        let mut bytes = prom.saturating_add(suffix);
        let mut vm_bytes = vm.saturating_add(suffix);
        let mut count = 1;
        if let Some(previous) = &self.matchers {
            bytes = bytes.saturating_add(1).saturating_add(previous.bytes);
            vm_bytes = vm_bytes.saturating_add(1).saturating_add(previous.vm_bytes);
            count = previous.count.saturating_add(1);
        }
        Ok(Self {
            name: self.name.clone(),
            matchers: Some(Arc::new(Matcher {
                previous: self.matchers.clone(),
                label: label.into(),
                op,
                value: value.into(),
                bytes,
                vm_bytes,
                count,
                excludes_empty,
                has_name_filter: label == b"__name__" || self.has_name_filter(),
            })),
        })
    }

    // PromQL only permits another __name__ matcher when the leading
    // metric is written inside the braces. Keep chain extension O(1).
    pub fn has_name_filter(&self) -> bool {
        self.matchers.as_ref().is_some_and(|m| m.has_name_filter)
    }

    pub fn prom_valid(&self) -> bool {
        !self.name.is_empty() || self.matchers.as_ref().is_some_and(|m| m.excludes_empty)
    }

    fn matcher_bytes(&self, mode: Mode) -> usize {
        self.matchers.as_ref().map_or(0, |m| match mode {
            Mode::PromQl => m.bytes,
            Mode::MetricsQl => m.vm_bytes,
        })
    }

    pub fn body_bytes(&self, mode: Mode) -> usize {
        let metric = if self.name.is_empty() {
            0
        } else {
            9usize.saturating_add(quote_len(&self.name))
        };
        metric
            .saturating_add(self.matcher_bytes(mode))
            .saturating_add(usize::from(metric > 0 && self.matchers.is_some()))
    }

    pub fn output_bytes(&self, mode: Mode) -> usize {
        let matcher_bytes = self.matcher_bytes(mode);
        if !self.name.is_empty()
            && identifier(&self.name, true)
            && !(mode == Mode::PromQl && self.has_name_filter())
        {
            self.name.len().saturating_add(if self.matchers.is_some() {
                matcher_bytes.saturating_add(2)
            } else {
                0
            })
        } else {
            self.body_bytes(mode).saturating_add(2)
        }
    }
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
