//! VM expands a supplied argument in its caller, then again at each use
//! under the declaration prefix and the parameters preceding that argument.
use super::{Expr, Kind, Result, Template};
use crate::expression::{diagnostics, parser::regex::Budget, ModifierLabel};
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

    pub(in crate::expression) fn finish(&self, budget: &mut Budget) -> Result<()> {
        if self.typed_args && (self.label_parameter || !self.bindings.is_disjoint(&self.uses)) {
            if let Some(Template::With(bindings, body)) = self.root {
                Walk::default().check(bindings, body, budget)?;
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

#[derive(Default)]
struct Walk<'a> {
    frames: Vec<(Scope, Slots<'a>)>,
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

    fn guard(&self, scope: Scope, name: &str, label: bool, budget: &mut Budget) -> Result<()> {
        if let Some((value, _, _)) = self.lookup(scope, name, budget)? {
            // VM skips functions with parameters in modifier lists.
            if !label
                || !matches!(&value.0.kind, Kind::Template(Template::Definition(sig, _)) if sig.arity() != 0)
            {
                return Err(format!("WITH binding would capture {name:?}"));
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
                                self.guard(guard, name, true, budget)?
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
                Kind::Call(name, _) => self.guard(guard, name, false, budget)?,
                Kind::Aggregate(name, _, grouping, _) => {
                    labels(grouping.as_deref().unwrap_or_default())?;
                    self.guard(guard, name, false, budget)?;
                }
                Kind::Binary(binary) => {
                    for modifier in [&binary.matching, &binary.grouping].into_iter().flatten() {
                        labels(&modifier.1)?;
                    }
                }
                Kind::At(_, text) => {
                    if let Some(name) = text.strip_suffix("()") {
                        self.guard(guard, name, false, budget)?;
                    }
                }
                Kind::Selector(s) if label => {
                    // The ordinary argument check has verified a plain metric name.
                    if !s.name.is_empty() {
                        self.guard(guard, &s.name, true, budget)?;
                    } else if let Some(m) = &s.matchers {
                        if let Ok(name) = std::str::from_utf8(&m.value) {
                            self.guard(guard, name, true, budget)?;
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
