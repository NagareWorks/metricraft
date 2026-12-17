//! Retain call signatures, never a second copy of the declaration. A
//! forwarded call in the representative body only exposes one of them.
use super::super::Scope;
use super::{
    Calls, Expr, HashMap, HashSet, Kind, Output, ReferenceKind, Signature, Template, Type,
};
use crate::expression::{parser::regex::Budget, Result};
use std::sync::Arc;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Dependencies(HashMap<String, HashMap<Vec<Type>, Type>>);

impl Dependencies {
    fn record(&mut self, body: &Expr) -> Option<()> {
        let mut pending = vec![body.clone()];
        let mut seen = HashSet::new();
        while let Some(expr) = pending.pop() {
            if !seen.insert(Arc::as_ptr(&expr.0)) {
                continue;
            }
            match &expr.0.kind {
                // Local declarations would require a separate lexical table.
                Kind::Template(Template::With(..)) => return None,
                Kind::Template(Template::Reference(
                    name,
                    args,
                    ReferenceKind::InferredCall | ReferenceKind::Aggregate(_),
                )) if !args.is_empty() => {
                    let types = args.iter().map(|arg| arg.0.ty).collect();
                    let entries = self.0.entry(name.clone()).or_default();
                    if entries
                        .insert(types, expr.0.ty)
                        .is_some_and(|t| t != expr.0.ty)
                    {
                        return None;
                    }
                }
                _ => {}
            }
            pending.extend(expr.children());
        }
        (!self.0.is_empty()).then_some(())
    }
}

impl Signature {
    pub(in crate::expression) fn forward_calls(&mut self, body: &Expr) -> bool {
        if self.variants.is_some() {
            return self.forwarded();
        }
        let mut calls = Dependencies::default();
        if calls.record(body).is_none() {
            return false;
        }
        self.variants = Some(Box::new(Calls {
            output: Output::Forwarded(calls),
            observed: Arc::default(),
        }));
        true
    }

    pub(in crate::expression) fn forwarded(&self) -> bool {
        self.variants
            .as_ref()
            .is_some_and(|calls| matches!(calls.output, Output::Forwarded(_)))
    }

    // Prefer a string result so rendering cannot introduce a grouping
    // barrier when a later matcher substitutes the result.
    pub(in crate::expression) fn record_forwarded(
        &mut self,
        mut previous: Self,
        body: &mut Expr,
        mut original: Expr,
    ) -> Option<()> {
        let mut calls = previous.variants.take()?;
        let Output::Forwarded(deps) = &mut calls.output else {
            return None;
        };
        deps.record(body)?;
        if body.0.ty != Type::String || original.0.ty == Type::String {
            std::mem::swap(&mut self.types, &mut previous.types);
            std::mem::swap(body, &mut original);
        }
        Arc::make_mut(&mut calls.observed).insert(previous.types?, original.0.ty);
        self.variants = Some(calls);
        Some(())
    }

    pub(in crate::expression) fn check_forwarded(
        &self,
        scopes: &[Scope<'_>],
        budget: &mut Budget,
    ) -> Result<()> {
        let Some(Output::Forwarded(deps)) = self.variants.as_ref().map(|c| &c.output) else {
            return Ok(());
        };
        for (name, calls) in &deps.0 {
            let mut target = None;
            'lookup: for scope in scopes.iter().rev() {
                if let Scope::Bindings(entries, _) = scope {
                    for (key, value) in entries.iter().rev() {
                        // Equal lengths can require comparing every byte,
                        // even when the names differ at the last character.
                        let cost = if key.len() == name.len() {
                            name.len() + 1
                        } else {
                            1
                        };
                        budget.charge(
                            cost,
                            cost,
                            "forwarded binding lookup exceeds max_output_bytes",
                        )?;
                        if key == name {
                            target = Some(value);
                            break 'lookup;
                        }
                    }
                }
            }
            let Some(Kind::Template(Template::Definition(callee, body))) =
                target.map(|e| &e.0.kind)
            else {
                return Err("missing forwarded WITH definition".into());
            };
            for (types, expected) in calls {
                let cost = types.len() + 1;
                budget.charge(cost, cost, "forwarded signatures exceed max_output_bytes")?;
                let actual = if callee.types.as_ref() == Some(types) {
                    Some(body.0.ty)
                } else {
                    callee
                        .variants
                        .as_ref()
                        .and_then(|c| c.observed.get(types))
                        .copied()
                };
                if actual != Some(*expected) {
                    return Err("forwarded WITH signature mismatch".into());
                }
            }
        }
        Ok(())
    }
}
