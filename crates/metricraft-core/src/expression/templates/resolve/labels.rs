use super::{Resolver, Scope};
use crate::expression::{Expr, Kind, ModifierLabel, Result};
use std::collections::HashSet;
use std::sync::Arc;

impl Resolver {
    // expandModifierArgs consumes bare names (or one flat list of them).
    // Call arguments have already been expanded in their caller.
    fn labels(
        &mut self,
        labels: &[ModifierLabel],
        scope: Scope,
    ) -> Result<Option<Vec<ModifierLabel>>> {
        let mut next = Vec::new();
        let mut seen = HashSet::new();
        let mut changed = false;
        for label in labels {
            let name = label.as_str();
            let mut push = |this: &mut Self, text: &str| -> Result<()> {
                this.charge(text.len() + 1)?;
                if seen.insert(text.to_string()) {
                    next.push(ModifierLabel::Literal(text.to_string()));
                }
                Ok(())
            };
            if let Some((target, _)) = self.lookup(scope, name)? {
                let target = match &target.0.kind {
                    Kind::Template(super::Template::Definition(sig, _)) if sig.arity() != 0 => {
                        push(self, name)?;
                        continue;
                    }
                    Kind::Template(super::Template::Definition(_, body)) => body,
                    _ => &target,
                };
                let values = match &target.0.kind {
                    Kind::Tuple(items) => items.as_slice(),
                    Kind::Parenthesized(inner) => std::slice::from_ref(inner),
                    _ => std::slice::from_ref(target),
                };
                for value in values {
                    self.charge(
                        value
                            .complexity_for(crate::expression::Mode::MetricsQl)
                            .output_bytes,
                    )?;
                    let raw = super::super::matchers::modifier_name(value)
                        .ok_or("WITH modifier requires a plain name")?;
                    let name =
                        std::str::from_utf8(raw).map_err(|_| "invalid UTF-8 in modifier name")?;
                    push(self, name)?;
                }
                changed = true;
            } else {
                push(self, name)?;
            }
        }
        Ok(changed.then_some(next))
    }

    pub(super) fn modifiers(&mut self, expr: &Expr, scope: Scope) -> Result<Option<Expr>> {
        match &expr.0.kind {
            Kind::Aggregate(name, args, Some(labels), without) => {
                if let Some(group) = self.labels(labels, scope)? {
                    return Ok(Some(Expr::new(
                        Kind::Aggregate(name.clone(), args.clone(), Some(group), *without),
                        expr.0.ty,
                        expr.0.required_mode,
                    )));
                }
            }
            Kind::Binary(b) => {
                let mut updated = None;
                for (grouping, modifier) in [(false, &b.matching), (true, &b.grouping)] {
                    if let Some((op, items)) = modifier.as_deref() {
                        if let Some(group) = self.labels(items, scope)? {
                            let binary = updated.get_or_insert_with(|| b.clone());
                            let target = if grouping {
                                &mut binary.grouping
                            } else {
                                &mut binary.matching
                            };
                            *target = Some(Arc::new((op.clone(), group)));
                        }
                    }
                }
                if let Some(binary) = updated {
                    return Ok(Some(Expr::new(
                        Kind::Binary(binary),
                        expr.0.ty,
                        expr.0.required_mode,
                    )));
                }
            }
            _ => {}
        }
        Ok(None)
    }
}
