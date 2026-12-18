//! Per-conjunction normalization from MetricsQL expandWithExpr. Do this
//! once the full list is available, before a later binding adds filters.
use super::{branches, selector, Resolver};
use crate::expression::{Expr, Kind, Mode, Result, Selector, Type};
use std::collections::HashSet;

impl Resolver {
    pub(super) fn wrap(&mut self, s: Selector) -> Result<Expr> {
        // Node construction measures the escaped name for both dialects.
        self.charge(s.name.len() + 1)?;
        Ok(Expr::new(
            Kind::Selector(s),
            Type::Instant,
            Some(Mode::MetricsQl),
        ))
    }

    pub(in super::super) fn unique(&mut self, expr: &Expr) -> Result<Expr> {
        let base = selector(expr)?;
        let Some(head) = &base.matchers else {
            return Ok(expr.clone());
        };
        if head.count == 1 && base.name.is_empty() {
            return Ok(expr.clone());
        }
        self.charge(base.name.len() + head.count)?;
        let mut seen = HashSet::new();
        if !base.name.is_empty() {
            seen.insert((b"__name__".as_slice(), "=", base.name.as_bytes()));
        }
        let mut chain = Vec::with_capacity(head.count);
        let mut cursor = Some(head.as_ref());
        while let Some(m) = cursor {
            self.charge(m.label.len() + m.value.len())?;
            chain.push(m);
            cursor = m.previous.as_deref();
        }
        // Share the entire prefix up to the first duplicate.
        let mut rebuilt: Option<Selector> = None;
        for m in chain.into_iter().rev() {
            if !seen.insert((m.label.as_ref(), m.op, m.value.as_ref())) {
                if rebuilt.is_none() {
                    rebuilt = Some(Selector {
                        name: base.name.clone(),
                        matchers: m.previous.clone(),
                    });
                }
            } else if let Some(out) = &mut rebuilt {
                *out = out.with_fields(&m.label, m.op, &m.value)?;
            }
        }
        match rebuilt {
            Some(out) => self.wrap(out),
            None => Ok(expr.clone()),
        }
    }

    pub(super) fn name<'a>(&mut self, s: &'a Selector) -> Result<Option<&'a [u8]>> {
        let mut cursor = s.matchers.as_deref();
        while let Some(m) = cursor {
            self.charge(1)?;
            if m.label.as_ref() == b"__name__" && m.op == "=" {
                self.charge(m.value.len())?;
                return Ok(Some(&m.value));
            }
            cursor = m.previous.as_deref();
        }
        self.charge(s.name.len())?;
        Ok((!s.name.is_empty()).then_some(s.name.as_bytes()))
    }

    // Even a name which doesn't refer to a WITH variable must reach each
    // unnamed branch before an enclosing selector adds its own __name__ test.
    pub(in super::super) fn normalize(&mut self, expr: &Expr) -> Result<Expr> {
        let groups = branches(expr);
        if groups.len() == 1 {
            return self.unique(&groups[0]);
        }
        self.charge(groups.len())?;
        let mut common = None;
        let mut mixed = false;
        for group in groups {
            if let Some(name) = self.name(selector(group)?)?.filter(|s| !s.is_empty()) {
                if let Some(other) = common {
                    mixed |= other != name;
                }
                common = Some(name);
            }
        }
        let mut changed = false;
        let mut result = Vec::with_capacity(groups.len());
        for group in groups {
            let mut next = self.unique(group)?;
            let s = selector(&next)?;
            if let Some(name) =
                common.filter(|_| !mixed && s.name.is_empty() && !s.has_name_filter())
            {
                self.charge(name.len())?;
                next = self.wrap(s.with_fields(b"__name__", "=", name)?)?;
            }
            changed |= !next.shares_node(group);
            result.push(next);
        }
        if changed {
            self.union(result)
        } else {
            Ok(expr.clone())
        }
    }
}
