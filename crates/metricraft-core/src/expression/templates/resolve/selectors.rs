mod normalize;
use super::{Resolver, Scope, Step, Template};
use crate::expression::{syntax, Expr, Extra, Kind, Mode, Result, Selector, Validation};

fn branches(expr: &Expr) -> &[Expr] {
    match &expr.0.kind {
        Kind::Extra(Extra::Selectors(items, ..)) => items,
        _ => std::slice::from_ref(expr),
    }
}

fn selector(expr: &Expr) -> Result<&Selector> {
    match &expr.0.kind {
        Kind::Selector(s) => Ok(s),
        _ => Err("expected a resolved selector".into()),
    }
}

impl Resolver {
    pub(super) fn union(&mut self, mut items: Vec<Expr>) -> Result<Expr> {
        if items.len() == 1 {
            return Ok(items.remove(0));
        }
        // Complexity measures every quoted name again when an intermediate
        // union is flattened, even for leaves sharing the same name Arc.
        for item in &items {
            self.charge(selector(item)?.name.len() + 1)?;
        }
        Expr::apply("selector_or", "", "", &items)
    }

    // Extend a persistent chain. Do not copy the existing matcher prefix.
    fn append(&mut self, base: &Expr, extra: &Expr, strip: bool) -> Result<Expr> {
        let base = selector(base)?;
        let mut out = base.clone();
        let added = selector(extra)?;
        if !added.name.is_empty() && !strip {
            return Err("expected unnamed additional filters".into());
        }
        let mut items = Vec::new();
        let mut cursor = added.matchers.as_deref();
        while let Some(m) = cursor {
            self.charge(m.label.len() + m.value.len() + 1)?;
            if !(strip && m.label.as_ref() == b"__name__" && m.op == "=" && !m.value.is_empty()) {
                items.push(m);
            }
            cursor = m.previous.as_deref();
        }
        let empty_name = items
            .iter()
            .any(|m| m.label.as_ref() == b"__name__" && m.op == "=" && m.value.is_empty());
        // Keep the added list as the persistent prefix if the base already
        // carries its name as a matcher. The empty name must be read first.
        if empty_name && base.has_name_filter() && !strip {
            out = added.clone();
            out.name = base.name.clone();
            items.clear();
            let mut cursor = base.matchers.as_deref();
            while let Some(m) = cursor {
                self.charge(m.label.len() + m.value.len() + 1)?;
                items.push(m);
                cursor = m.previous.as_deref();
            }
        }
        for m in items.into_iter().rev() {
            out = out.with_fields(&m.label, m.op, &m.value)?;
        }
        // An empty exact-name constraint has to precede the actual name.
        // The upstream pretty-printer itself emits invalid input in reverse.
        if empty_name && !out.name.is_empty() {
            self.charge(out.name.len())?;
            let name = std::mem::take(&mut out.name);
            out = out.with_fields(b"__name__", "=", name.as_bytes())?;
        }
        self.wrap(out)
    }

    // VM merges additional filters below the rollup, distributing over one
    // set of alternatives. A zero-branch binding silently loses the filters.
    pub(super) fn selection(&mut self, base: &Expr, filters: &Expr) -> Result<Expr> {
        let mut target = base.clone();
        let mut parents = Vec::new();
        while matches!(
            &target.0.kind,
            Kind::Range(..)
                | Kind::At(..)
                | Kind::Offset(..)
                | Kind::Subquery { .. }
                | Kind::Extra(Extra::At(..))
        ) {
            self.charge(1)?;
            parents.push(target.clone());
            target = target.children().remove(0);
        }
        let from = branches(&target);
        let added = branches(filters);
        self.charge(added.len() + from.len())?;
        let empty = |v: &Expr| syntax::selector_counts(v) == Some((1, 1));
        // VM's {} has zero groups. An OR of bare references to it
        // adds no filters and therefore just returns the original binding.
        let distribute =
            added.len() > 1 && matches!(target.0.kind, Kind::Selector(_)) && !empty(&target);
        if !distribute && added.iter().all(empty) {
            return Ok(base.clone());
        }
        if added.len() > 1 && (from.len() > 1 || empty(&target)) {
            return Err("cannot merge two lists of alternatives".into());
        }
        if empty(&target) {
            return Ok(base.clone());
        }
        let mut groups = Vec::new();
        for item in from {
            for next in added {
                let merged = self.append(item, next, false)?;
                groups.push(self.unique(&merged)?);
            }
        }
        let mut result = self.union(groups)?;
        for parent in parents.into_iter().rev() {
            self.charge(super::time::literal_cost(&parent))?;
            let mut parts = parent.children();
            parts[0] = result;
            result = parent.rebuild_children(parts, Validation::Strict, Mode::MetricsQl)?;
        }
        Ok(result)
    }

    // Resolve a selector as a whole. VM substitutes a common metric only
    // after evaluating every branch, never by expanding alternatives alone.
    pub(super) fn materialize(&mut self, expr: &Expr, args: &[Expr]) -> Result<Expr> {
        let mut items = Vec::new();
        if matches!(expr.0.kind, Kind::Extra(Extra::Selectors(..))) {
            // Child unions have already been flattened in postorder.
            for arg in args {
                let group = branches(arg);
                self.charge(group.len())?;
                items.extend_from_slice(group);
            }
        } else {
            for base in branches(&args[0]) {
                self.charge(1)?;
                let next = match &expr.0.kind {
                    Kind::Extra(Extra::FilterRef(..)) => self.append(base, &args[1], false)?,
                    Kind::Extra(Extra::Matcher(_, label, op, ..)) => {
                        let value =
                            super::literal(&args[1]).ok_or("expected a literal matcher value")?;
                        self.charge(value.len() + label.len() + 1)?;
                        self.wrap(selector(base)?.with_fields(label.as_bytes(), op, value)?)?
                    }
                    _ => return Err("invalid selector fragment".into()),
                };
                items.push(next);
            }
        }
        self.union(items)
    }

    pub(super) fn substitute(
        &mut self,
        filters: &Expr,
        scope: Scope,
    ) -> Result<Option<(Step, Expr)>> {
        let mut common = None;
        let mut mixed = false;
        for group in branches(filters) {
            let s = selector(group)?;
            let local = self.name(s)?;
            match local {
                Some([]) => return Ok(None),
                Some(name) => {
                    if let Some(prev) = common {
                        mixed |= prev != name;
                    }
                    common = Some(name)
                }
                None if s.has_name_filter() => return Ok(None),
                _ => {}
            }
        }
        let Some(name) = common
            .filter(|_| !mixed)
            .and_then(|n| std::str::from_utf8(n).ok())
        else {
            return Ok(None);
        };
        let Some((target, prefix)) = self.lookup(scope, name)? else {
            return Ok(None);
        };
        if matches!(&target.0.kind,Kind::Template(Template::Definition(sig,_)) if sig.arity()>0) {
            return Ok(None);
        }
        let empty = self.wrap(Selector::new(""))?;
        let mut rest = Vec::new();
        for group in branches(filters) {
            rest.push(self.append(&empty, group, true)?);
        }
        Ok(Some((
            self.invoke(target, prefix, Vec::new())?,
            self.union(rest)?,
        )))
    }
}
