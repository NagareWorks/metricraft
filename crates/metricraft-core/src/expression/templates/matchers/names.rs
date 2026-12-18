//! Exact metric names may depend on multiple nested string arguments.
//! Keep byte fragments in reverse matcher order, just like check_bound_names.
use super::patterns::{collect, Piece};
use super::{check_metric, regex::Budget, syntax, Expr, Result, Scope, TypeChecks};
use crate::expression::{selector::check_exact_name, templates::metric_binding};
use std::rc::Rc;

#[derive(Default)]
pub(in crate::expression) struct Names<'a> {
    pieces: Vec<Piece<'a>>,
    pending: bool,
}

const LIMIT: &str = "computed metric name exceeds max_output_bytes";

impl<'a> Names<'a> {
    pub(in crate::expression) fn literal(&mut self, name: &'a [u8]) {
        self.pieces.extend([Piece::Text(name), Piece::EndName]);
    }

    pub(in crate::expression) fn computed(
        &mut self,
        scopes: &[Scope<'a>],
        value: &'a Expr,
        budget: &mut Budget,
    ) -> Result<Option<Vec<u8>>> {
        // Even a statically spelled name here can designate a sibling
        // binding that depends on the current arguments.
        self.pending |= scopes.iter().any(Scope::parameterized);
        let start = self.pieces.len();
        collect(scopes, value, &mut self.pieces, budget)?;
        let fragments = &self.pieces[start..];
        let name = if fragments.iter().any(|p| matches!(p, Piece::Parameter(..))) {
            self.pending = true;
            None
        } else {
            let mut name = Vec::new();
            for fragment in fragments {
                let Piece::Text(text) = fragment else {
                    unreachable!()
                };
                budget.charge(text.len(), text.len(), LIMIT)?;
                name.extend_from_slice(text);
            }
            Some(name)
        };
        self.pieces.push(Piece::EndName);
        Ok(name)
    }

    pub(in crate::expression) fn end_branch(&mut self, name_filter: bool) {
        self.pieces.push(Piece::EndBranch(name_filter));
    }

    pub(in crate::expression) fn defer(
        &mut self,
        owner: Option<&'a Expr>,
        scopes: &[Scope<'a>],
        checks: &mut TypeChecks<'a>,
        budget: &mut Budget,
        multiple: bool,
        filtered: bool,
        shared: bool,
    ) -> Result<bool> {
        if !self.pending {
            return Ok(false);
        }
        // Retain only borrowed declaration prefixes. Forwarding a call
        // shares this snapshot rather than copying any AST nodes.
        budget.charge(scopes.len(), scopes.len(), LIMIT)?;
        if let Some(value) = owner {
            checks.dynamic_names.insert(value);
        }
        let context = Context {
            owner,
            scopes: scopes.into(),
            single: multiple && filtered,
            filtered,
            shared,
        };
        checks.check_fragments(
            scopes,
            std::mem::take(&mut self.pieces),
            budget,
            true,
            Some(context),
        )?;
        Ok(true)
    }
}

#[derive(Clone)]
pub(super) struct Context<'a> {
    owner: Option<&'a Expr>,
    scopes: Rc<[Scope<'a>]>,
    single: bool,
    filtered: bool,
    shared: bool,
}

impl<'a> Context<'a> {
    pub(super) fn validate(
        &self,
        pieces: Vec<Piece<'_>>,
        budget: &mut Budget,
        checks: &TypeChecks<'a>,
        inherited: &mut std::collections::HashSet<*const Expr>,
    ) -> Result<()> {
        let mut current = Vec::new();
        let mut later = None::<Vec<u8>>;
        let mut common = None::<Vec<u8>>;
        let mut mixed = false;
        let mut empty = false;
        let mut branches = 0;
        let mut filtered = false;
        for piece in pieces {
            match piece {
                Piece::Text(text) => {
                    budget.charge(text.len(), text.len(), LIMIT)?;
                    current.extend_from_slice(text);
                }
                Piece::EndName => {
                    // The last name propagates to other branches. An empty
                    // matcher still constrains all names that precede it.
                    let is_empty = current.is_empty();
                    if let Some(next) = &later {
                        check_exact_name(&current, if empty { &[] } else { next })?;
                        current.clear();
                    } else {
                        later = Some(std::mem::take(&mut current));
                    }
                    empty = is_empty;
                    filtered |= empty;
                }
                Piece::EndBranch(name_filter) => {
                    branches += 1;
                    empty = false;
                    // VM propagates a common name to alternatives with no
                    // name matcher at all. A regex or empty name prevents it.
                    if let Some(name) = later.take().filter(|n| !n.is_empty()) {
                        match &common {
                            None => common = Some(name),
                            Some(first) => mixed |= *first != name,
                        }
                    } else {
                        mixed |= name_filter;
                    }
                }
                Piece::Parameter(..) => return Err("unbound metric name parameter".into()),
            }
        }
        // One forwarding call can contain several invocations of the
        // same definition. Each one starts its own declaration slots.
        let owner = self.owner.map(|value| value as *const Expr);
        if let Some(slot) = owner {
            inherited.remove(&slot);
        }
        if let Some(target) = common
            .as_deref()
            .filter(|_| !mixed)
            .and_then(|name| std::str::from_utf8(name).ok())
            .and_then(|name| metric_binding(&self.scopes, name))
        {
            if self.shared {
                return Err("WITH binding would capture the filtered metric name".into());
            }
            let single = self.single || branches > 1 && filtered;
            let metric = syntax::metric_source(super::binding_body(target));
            // A computed name can select a parameter, including a scalar.
            // Keep the source expression until the call is resolved.
            if !self.filtered
                && !filtered
                && !self.single
                && branches == 1
                && checks.validation == crate::expression::Validation::Source
                && syntax::selector_counts(metric).is_none()
            {
                return Ok(());
            }
            if !single
                && checks.validation == crate::expression::Validation::Source
                && syntax::selector_counts(metric) == Some((1, 1))
            {
                return Ok(());
            }
            check_metric(metric, single)
                .map_err(|e| format!("computed metric name would capture a binding: {e}"))?;
            let slot = target as *const Expr;
            let multiple = inherited.contains(&slot)
                || checks.inherited_alternatives.contains(&slot)
                || syntax::selector_counts(metric).is_some_and(|(n, _)| n > 1);
            if multiple && single {
                return Err("WITH metric and additional filters cannot both contain or".into());
            }
            if multiple {
                inherited.extend(owner);
            }
        }
        Ok(())
    }
}
