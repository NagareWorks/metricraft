//! A shared list can block propagation of a sibling's metric name. Keep
//! the unresolved slots until a caller supplies their actual filters.
use super::{
    binding, regex::Budget, resolve_slot, syntax::Extra, Expr, Kind, Requirements, Result, Scope,
    Target, TypeChecks,
};
use std::collections::HashMap;

pub(super) type Slot<'a> = (&'a Expr, usize);
pub(in crate::expression) type Pending<'a> = HashMap<*const Expr, Vec<Condition<'a>>>;
pub(in crate::expression) struct Condition<'a> {
    metric: Target<'a>,
    bare: bool,
    filters: Vec<Slot<'a>>,
}

fn charge(budget: &mut Budget, n: usize) -> Result<()> {
    budget.charge(n, n, "WITH name propagation exceeds max_output_bytes")
}

impl<'a> TypeChecks<'a> {
    pub(in crate::expression) fn filter_parameters(
        &self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
        out: &mut Vec<Slot<'a>>,
        budget: &mut Budget,
    ) -> Result<()> {
        let Some(name) = super::syntax::selector_reference(reference) else {
            return Ok(());
        };
        match super::resolve_slot(scopes, name, true) {
            Some(Target::Parameter(decl, index)) => {
                charge(budget, 1)?;
                out.push((decl, index));
            }
            Some(Target::Value(slot)) => {
                if let Some(args) = self.filter_slots.get(&(slot as *const Expr)) {
                    charge(budget, args.len())?;
                    out.extend_from_slice(args);
                }
            }
            None => {}
        }
        Ok(())
    }

    pub(in crate::expression) fn remember_filter_slots(
        &mut self,
        scopes: &[Scope<'a>],
        slots: Vec<Slot<'a>>,
    ) {
        if let Some(owner) = Self::filter_owner(scopes) {
            self.filter_slots.insert(owner, slots);
        }
    }

    pub(in crate::expression) fn conditional_metric(
        &mut self,
        scopes: &[Scope<'a>],
        name: &'a str,
        filters: Vec<Slot<'a>>,
        budget: &mut Budget,
    ) -> Result<()> {
        let metric = resolve_slot(scopes, name, true).ok_or("unbound conditional metric")?;
        self.defer_metric(
            scopes,
            Condition {
                metric,
                filters,
                bare: false,
            },
            budget,
        )
    }

    fn defer_metric(
        &mut self,
        scopes: &[Scope<'a>],
        pending: Condition<'a>,
        budget: &mut Budget,
    ) -> Result<()> {
        if pending.filters.is_empty() {
            return self.require_target(
                scopes,
                Some(pending.metric),
                Requirements {
                    metric: true,
                    bare: pending.bare,
                    single: true,
                    ..Requirements::default()
                },
            );
        }
        if let Target::Value(target) = pending.metric {
            if self.dynamic_names.contains(&(target as *const Expr)) {
                return self
                    .patterns
                    .require_single(scopes, target, pending.filters, pending.bare);
            }
        }
        charge(budget, pending.filters.len() + 1)?;
        for scope in scopes.iter().rev() {
            if let Scope::Parameters(_, decl) = scope {
                if pending
                    .filters
                    .iter()
                    .any(|(owner, _)| std::ptr::eq(*owner, *decl))
                    || matches!(pending.metric, Target::Parameter(owner, _) if std::ptr::eq(owner, *decl))
                {
                    self.propagation.entry(*decl).or_default().push(pending);
                    return Ok(());
                }
            }
        }
        Err("unbound filter parameter".into())
    }

    // A call is checked before its children render. Inspect direct arguments
    // now, using declaration-time facts for references in the caller.
    fn name_argument(
        &self,
        scopes: &[Scope<'a>],
        mut arg: &'a Expr,
        out: &mut Vec<Slot<'a>>,
        budget: &mut Budget,
    ) -> Result<bool> {
        loop {
            charge(budget, 1)?;
            match &arg.0.kind {
                Kind::Selector(s) => {
                    let mut current = s.matchers.as_deref();
                    while let Some(m) = current {
                        charge(budget, 1)?;
                        if m.label.as_ref() == b"__name__" {
                            return Ok(true);
                        }
                        current = m.previous.as_deref();
                    }
                    return Ok(false);
                }
                Kind::Extra(Extra::Matcher(source, label, ..)) => {
                    if label == "__name__" {
                        return Ok(true);
                    }
                    arg = source;
                }
                Kind::Extra(Extra::FilterRef(source, reference, _)) => {
                    if self.filter_has_name(scopes, reference) {
                        return Ok(true);
                    }
                    self.filter_parameters(scopes, reference, out, budget)?;
                    arg = source;
                }
                _ => {
                    self.filter_parameters(scopes, arg, out, budget)?;
                    return Ok(self.filter_has_name(scopes, arg));
                }
            }
        }
    }

    pub(super) fn forward_filters(
        &self,
        scopes: &[Scope<'a>],
        decl: &Expr,
        args: &'a [Expr],
        slots: &[Slot<'a>],
        budget: &mut Budget,
    ) -> Result<Option<Vec<Slot<'a>>>> {
        charge(budget, slots.len() + 1)?;
        let mut filters = Vec::new();
        for &(owner, index) in slots {
            if !std::ptr::eq(owner, decl) {
                filters.push((owner, index));
            } else if self.name_argument(scopes, &args[index], &mut filters, budget)? {
                return Ok(None);
            }
        }
        Ok(Some(filters))
    }

    pub(in crate::expression) fn propagate_arguments(
        &mut self,
        scopes: &[Scope<'a>],
        decl: &Expr,
        args: &'a [Expr],
        budget: &mut Budget,
    ) -> Result<()> {
        let key = decl as *const Expr;
        let Some(conditions) = self.propagation.remove(&key) else {
            return Ok(());
        };
        for condition in &conditions {
            let Some(filters) =
                self.forward_filters(scopes, decl, args, &condition.filters, budget)?
            else {
                continue;
            };
            let mut bare = condition.bare;
            let metric = match condition.metric {
                Target::Parameter(owner, index) if std::ptr::eq(owner, decl) => {
                    // As for ordinary selector arguments, one rollup may be
                    // attached along the entire chain of forwarding calls.
                    let mut source = &args[index];
                    if !bare {
                        source = super::syntax::metric_source(source);
                        bare = !source.shares_node(&args[index]);
                    }
                    binding(scopes, source).ok_or("unbound conditional metric")?
                }
                other => other,
            };
            self.defer_metric(
                scopes,
                Condition {
                    metric,
                    filters,
                    bare,
                },
                budget,
            )?;
        }
        self.propagation.insert(key, conditions);
        Ok(())
    }
}
