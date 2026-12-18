//! VM expands a supplied argument in its caller, then again at each use
//! under the declaration prefix and the parameters preceding that argument.
use super::{Expr, Kind, Result, Template};
use crate::expression::{diagnostics, parser::regex::Budget, ModifierLabel, Validation};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(in crate::expression) struct Candidates<'a> {
    pub(in crate::expression) root: Option<&'a Template>,
    pub(in crate::expression) label_parameter: bool,
    typed_args: bool,
    bindings: HashSet<&'a str>,
    uses: HashSet<&'a str>,
}

impl<'a> Candidates<'a> {
    pub(super) fn parameters(&mut self, names: &'a [String]) {
        // An inner declaration can see even the last outer parameter.
        self.typed_args |= !names.is_empty();
        self.bindings.extend(names.iter().map(String::as_str));
    }

    pub(super) fn bind(&mut self, name: &'a str) {
        self.bindings.insert(name);
    }

    pub(in crate::expression) fn observe(&mut self, name: &'a str) {
        self.uses.insert(name);
    }

    pub(in crate::expression) fn finish(
        &self,
        budget: &mut Budget,
        validation: Validation,
    ) -> Result<()> {
        if self.typed_args && (self.label_parameter || !self.bindings.is_disjoint(&self.uses)) {
            if let Some(Template::With(bindings, body)) = self.root {
                Walk {
                    frames: Vec::new(),
                    checked_labels: HashSet::new(),
                    validation,
                }
                .check(bindings, body, budget)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Hash)]
struct Scope {
    frame: usize,
    end: usize,
}

enum Slots<'a> {
    Bindings(&'a [(String, Expr)]),
    Arguments(&'a [String], &'a [Expr], Scope),
}

struct Walk<'a> {
    validation: Validation,
    frames: Vec<(Scope, Slots<'a>)>,
    checked_labels: HashSet<(*const crate::expression::Node, (Scope, bool))>,
}

fn charge(budget: &mut Budget) -> Result<()> {
    budget.charge(1, 1, "WITH capture checks exceed max_output_bytes")
}

impl<'a> Walk<'a> {
    fn enter(&mut self, parent: Scope, slots: Slots<'a>) -> Scope {
        let end = match slots {
            Slots::Bindings(values) => values.len(),
            Slots::Arguments(names, ..) => names.len(),
        };
        self.frames.push((parent, slots));
        Scope {
            frame: self.frames.len(),
            end,
        }
    }

    // Return the value, scope before this slot, and caller for arguments.
    fn lookup(
        &self,
        mut scope: Scope,
        name: &str,
        budget: &mut Budget,
    ) -> Result<Option<(&'a Expr, Scope, Option<Scope>)>> {
        while scope.frame != 0 {
            charge(budget)?;
            let (parent, slots) = &self.frames[scope.frame - 1];
            for i in (0..scope.end).rev() {
                charge(budget)?;
                let (key, value, caller) = match slots {
                    Slots::Bindings(values) => (&values[i].0, &values[i].1, None),
                    Slots::Arguments(names, args, caller) => (&names[i], &args[i], Some(*caller)),
                };
                if key == name {
                    let prefix = if i == 0 {
                        *parent
                    } else {
                        Scope { end: i, ..scope }
                    };
                    return Ok(Some((value, prefix, caller)));
                }
            }
            scope = *parent;
        }
        Ok(None)
    }

    // A call must match the new binding's arity. A modifier instead takes
    // names from the expanded argument and skips parameterized functions.
    fn guard(
        &mut self,
        scope: Scope,
        name: &str,
        argc: Option<usize>,
        budget: &mut Budget,
    ) -> Result<()> {
        let Some((value, _, caller)) = self.lookup(scope, name, budget)? else {
            return Ok(());
        };
        let (arity, target) = match &value.0.kind {
            Kind::Template(Template::Definition(sig, body)) => (sig.arity(), body),
            _ => (0, value),
        };
        if argc.is_none() && arity != 0 {
            return Ok(());
        }
        if self.validation == Validation::Source {
            if let Some(count) = argc {
                if count != arity {
                    return Err(format!(
                        "invalid number of arguments for rebound call {name:?}"
                    ));
                }
            } else if let Some(caller) = caller {
                self.modifier(target, caller, budget)?;
            } else if !matches!(&target.0.kind, Kind::Tuple(items) if items.is_empty()) {
                // VM reads modifier arguments directly. Only call arguments
                // have already been expanded to metric names at this stage.
                return Err(format!("unexpanded WITH declaration in modifier {name:?}"));
            }
            return Ok(());
        }
        Err(format!("WITH binding would capture {name:?}"))
    }

    // Arguments are expanded at the call site. Follow the lexical prefix
    // of a declaration and the caller of an argument, including forwarding.
    fn modifier(&mut self, value: &'a Expr, scope: Scope, budget: &mut Budget) -> Result<()> {
        let mut pending = vec![(value, scope, true)];
        while let Some((expr, scope, list)) = pending.pop() {
            charge(budget)?;
            // A plain selector contains no references. Every call of a
            // shared definition can reuse this matcher-chain check.
            let context = if matches!(
                expr.0.kind,
                Kind::Selector(_) | Kind::Extra(crate::expression::Extra::Selectors(..))
            ) {
                (Scope::default(), false)
            } else {
                (scope, list)
            };
            if !self.checked_labels.insert((Arc::as_ptr(&expr.0), context)) {
                continue;
            }
            match &expr.0.kind {
                Kind::Template(Template::With(names, body)) => {
                    let local = self.enter(scope, Slots::Bindings(names));
                    pending.push((body, local, list));
                }
                Kind::Template(Template::Reference(name, args, _)) => {
                    let (decl, prefix, caller) = self
                        .lookup(scope, name, budget)?
                        .ok_or("unbound label argument")?;
                    if let Kind::Template(Template::Definition(sig, body)) = &decl.0.kind {
                        if args.len() != sig.arity() {
                            return Err("invalid WITH argument count".into());
                        }
                        let local = self.enter(prefix, Slots::Arguments(&sig.names, args, scope));
                        pending.push((body, local, list));
                    } else {
                        pending.push((decl, caller.unwrap_or(prefix), list));
                    }
                }
                Kind::Tuple(items) if list => {
                    budget.charge(
                        items.len(),
                        items.len(),
                        "modifier validation limit exceeded",
                    )?;
                    pending.extend(items.iter().map(|item| (item, scope, false)));
                }
                Kind::Extra(crate::expression::Extra::BoundSelector(reference, filters))
                    if crate::expression::syntax::selector_counts(filters)
                        .is_some_and(|(count, empty)| count == empty) =>
                {
                    pending.push((reference, scope, list));
                }
                Kind::Parenthesized(item) if list => pending.push((item, scope, false)),
                _ if super::matchers::modifier_name(expr).is_some() => {}
                _ => return Err("expected a label name for rebound modifier".into()),
            }
        }
        Ok(())
    }

    fn check(
        &mut self,
        bindings: &'a [(String, Expr)],
        body: &'a Expr,
        budget: &mut Budget,
    ) -> Result<()> {
        let root = self.enter(Scope::default(), Slots::Bindings(bindings));
        let mut pending = vec![(body, root, Scope::default(), false)];
        // A call has the same lexical scope whether visited in its caller
        // or through any number of forwarded results. Reuse its frame.
        let mut locals = HashMap::new();
        let mut seen = HashSet::new();
        while let Some((expr, scope, guard, label)) = pending.pop() {
            charge(budget)?;
            let site = (Arc::as_ptr(&expr.0), scope);
            if !seen.insert((site, guard, label)) {
                continue;
            }
            let mut labels = |items: &'a [ModifierLabel]| -> Result<()> {
                if guard.frame != 0 {
                    for item in items {
                        charge(budget)?;
                        match item {
                            ModifierLabel::Literal(name) => {
                                self.guard(guard, name, None, budget)?
                            }
                            ModifierLabel::Parameter(arg) => {
                                pending.push((arg, scope, guard, true))
                            }
                        }
                    }
                }
                Ok(())
            };
            match &expr.0.kind {
                Kind::Template(Template::With(decls, result)) => {
                    pending.push((
                        result,
                        *locals
                            .entry(site)
                            .or_insert_with(|| self.enter(scope, Slots::Bindings(decls))),
                        guard,
                        label,
                    ));
                    continue;
                }
                Kind::Template(Template::Reference(name, args, _)) => {
                    let Some((value, prefix, caller)) = self.lookup(scope, name, budget)? else {
                        continue;
                    };
                    if let Some(caller) = caller {
                        // Each substitution checks one independent prefix. A
                        // capture in any of them fails, so never enumerate
                        // chains of guards. Label arguments supply plain names.
                        if !label && prefix.frame != 0 {
                            pending.push((value, caller, prefix, false));
                        }
                        if guard.frame != 0 {
                            pending.push((value, caller, guard, label));
                        }
                    } else if let Kind::Template(Template::Definition(sig, result)) = &value.0.kind
                    {
                        if args.len() != sig.arity() {
                            return Err("invalid WITH argument count".into());
                        }
                        let local = match locals.entry(site) {
                            std::collections::hash_map::Entry::Occupied(slot) => *slot.get(),
                            std::collections::hash_map::Entry::Vacant(slot) => {
                                // Even ignored arguments must expand in the caller.
                                for arg in args {
                                    charge(budget)?;
                                    pending.push((arg, scope, Scope::default(), false));
                                }
                                *slot.insert(
                                    self.enter(prefix, Slots::Arguments(&sig.names, args, scope)),
                                )
                            }
                        };
                        pending.push((result, local, guard, label));
                    } else {
                        pending.push((value, prefix, guard, label));
                    }
                    continue;
                }
                Kind::Call(name, args) => self.guard(guard, name, Some(args.len()), budget)?,
                Kind::Aggregate(name, args, grouping, _) => {
                    labels(grouping.as_deref().unwrap_or_default())?;
                    self.guard(guard, name, Some(args.len()), budget)?;
                }
                Kind::Binary(binary) => {
                    for modifier in [&binary.matching, &binary.grouping].into_iter().flatten() {
                        labels(&modifier.1)?;
                    }
                }
                Kind::At(_, text) => {
                    if let Some(name) = text.strip_suffix("()") {
                        self.guard(guard, name, Some(0), budget)?;
                    }
                }
                Kind::Selector(s) if label => {
                    // The ordinary argument check has verified a plain metric name.
                    if !s.name.is_empty() {
                        self.guard(guard, &s.name, None, budget)?;
                    } else if let Some(m) = &s.matchers {
                        if let Ok(name) = std::str::from_utf8(&m.value) {
                            self.guard(guard, name, None, budget)?;
                        }
                    }
                }
                _ => {}
            }
            diagnostics::children(expr, |child| {
                charge(budget)?;
                pending.push((child, scope, guard, label));
                Ok(())
            })?;
        }
        Ok(())
    }
}
