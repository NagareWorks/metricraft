// Adapted from VictoriaMetrics/metricsql, Copyright 2019-2020 VictoriaMetrics, Inc.
// SPDX-License-Identifier: Apache-2.0
//! MetricsQL 0.87.6 parser.go, expandWithExpr and expandWithExprExt.
//! Evaluate arguments in the caller first. At each use, expand that result
//! under the declaration prefix and only the preceding argument slots.
mod labels;
mod selectors;
mod time;
use super::Template;
use crate::expression::parser::regex::Budget;
use crate::expression::{render, BuildOptions, Expr, Extra, Kind, Mode, Node, Result, Validation};
use std::collections::HashMap;
use std::sync::Arc;

type Scope = usize;
type Key = (*const Node, Scope, bool);

struct Slot {
    name: String,
    value: Expr,
    prefix: Scope,
}

enum Step {
    Visit(Expr, Scope, bool),
    Select(Expr),
    Finish(Expr, Scope, usize, bool),
    Store(Key),
    Timestamp(Expr),
}

struct Resolver {
    slots: Vec<Slot>,
    cache: HashMap<Key, Expr>,
    budget: Budget,
    options: BuildOptions,
}

impl Expr {
    /// Expand the supported MetricsQL WITH substitutions. Keep the source
    /// immutable and validate the returned expression with normal build rules.
    pub fn resolve_metricsql(&self, options: BuildOptions, max_work: usize) -> Result<Expr> {
        if max_work == 0 {
            return Err("max_work must be positive".into());
        }
        let mut resolver = Resolver {
            slots: Vec::new(),
            cache: HashMap::new(),
            budget: Budget::new(usize::MAX, max_work),
            options,
        };
        // Both validation walks visit every occurrence, including shared
        // subtrees and declarations which substitution itself might skip.
        resolver.charge(self.complexity_for(Mode::MetricsQl).expanded_nodes)?;
        let mut has_with = false;
        render::emit(
            self,
            Mode::MetricsQl,
            options,
            Validation::Source,
            |e, _| {
                has_with |= matches!(&e.0.kind, Kind::Template(Template::With(..)));
                Ok(())
            },
            &mut resolver.budget,
        )?;
        // A source-only error such as invalid rank arity must fail even
        // when the tree needs no template substitutions.
        let result = if has_with {
            resolver.expand(self)?
        } else {
            self.clone()
        };
        resolver.charge(result.complexity_for(Mode::MetricsQl).expanded_nodes)?;
        render::emit(
            &result,
            Mode::MetricsQl,
            options,
            Validation::Strict,
            |_, _| Ok(()),
            &mut resolver.budget,
        )?;
        Ok(result)
    }
}

impl Resolver {
    fn charge(&mut self, n: usize) -> Result<()> {
        self.budget
            .charge(0, n, "WITH expansion exceeds max_work")
            .map_err(|_| "WITH expansion exceeds max_work".into())
    }

    fn bind(&mut self, prefix: Scope, name: &str, value: Expr) -> Result<Scope> {
        self.charge(name.len() + 1)?;
        self.slots.push(Slot {
            name: name.into(),
            value,
            prefix,
        });
        Ok(self.slots.len())
    }

    fn lookup(&mut self, mut scope: Scope, name: &str) -> Result<Option<(Expr, Scope)>> {
        while scope != 0 {
            self.charge(1 + name.len())?;
            let slot = &self.slots[scope - 1];
            if slot.name == name {
                return Ok(Some((slot.value.clone(), slot.prefix)));
            }
            scope = slot.prefix;
        }
        Ok(None)
    }

    fn invoke(&mut self, target: Expr, mut scope: Scope, args: Vec<Expr>) -> Result<Step> {
        if let Kind::Template(Template::Definition(sig, body)) = &target.0.kind {
            if sig.arity() != args.len() {
                return Err("invalid number of WITH arguments".into());
            }
            for (name, arg) in sig.names.iter().zip(args) {
                scope = self.bind(scope, name, arg)?;
            }
            Ok(Step::Visit(body.clone(), scope, false))
        } else if args.is_empty() {
            Ok(Step::Visit(target, scope, false))
        } else {
            Err("unexpected arguments for a WITH value".into())
        }
    }

    fn visit(
        &mut self,
        expr: Expr,
        mut scope: Scope,
        fragment: bool,
        steps: &mut Vec<Step>,
        values: &mut Vec<Expr>,
    ) -> Result<()> {
        // Every input node stays alive through the root or a slot
        // holding an expanded argument. No address outlives this walk.
        let key = (Arc::as_ptr(&expr.0), scope, fragment);
        if let Some(prior) = self.cache.get(&key) {
            values.push(prior.clone());
            return Ok(());
        }
        steps.push(Step::Store(key));
        if let Kind::Template(Template::With(decls, body)) = &expr.0.kind {
            for (name, value) in decls {
                scope = self.bind(scope, name, value.clone())?;
            }
            steps.push(Step::Visit(body.clone(), scope, false));
            return Ok(());
        }
        // Charge variable-width argument lists before allocating handles.
        let width = match &expr.0.kind {
            Kind::Template(Template::Reference(_, c, _))
            | Kind::Call(_, c)
            | Kind::Aggregate(_, c, ..)
            | Kind::Tuple(c)
            | Kind::Extra(Extra::Selectors(c, ..)) => c.len(),
            _ => 1,
        };
        self.charge(width)?;
        if matches!(
            expr.0.kind,
            Kind::Number(_)
                | Kind::String(_)
                | Kind::ByteString(_)
                | Kind::Selector(_)
                | Kind::Extra(Extra::Duration(_) | Extra::TemplateNumber(..))
        ) {
            if !fragment && matches!(expr.0.kind, Kind::Selector(_)) {
                values.push(self.unique(&expr)?);
            } else {
                values.push(expr);
            }
            return Ok(());
        }
        let children = expr.children();
        let branches = matches!(expr.0.kind, Kind::Extra(Extra::Selectors(..)));
        let matcher = matches!(
            expr.0.kind,
            Kind::Extra(Extra::Matcher(..) | Extra::FilterRef(..))
        );
        steps.push(Step::Finish(expr, scope, children.len(), fragment));
        steps.extend(
            children
                .into_iter()
                .enumerate()
                .rev()
                .map(|(i, child)| Step::Visit(child, scope, branches || matcher && i == 0)),
        );
        Ok(())
    }

    fn finish(
        &mut self,
        expr: Expr,
        scope: Scope,
        count: usize,
        fragment: bool,
        steps: &mut Vec<Step>,
        values: &mut Vec<Expr>,
    ) -> Result<()> {
        let mut args = values.split_off(values.len() - count);
        let name = match &expr.0.kind {
            Kind::Template(Template::Reference(name, ..))
            | Kind::Call(name, _)
            | Kind::Aggregate(name, ..) => Some(name),
            _ => None,
        };
        if let Some(name) = name {
            if let Some((target, prefix)) = self.lookup(scope, name)? {
                steps.push(self.invoke(target, prefix, args)?);
                return Ok(());
            }
            if matches!(expr.0.kind, Kind::Template(_)) {
                return Err(format!("unresolved WITH reference {name:?}"));
            }
        }
        time::preserve_rollup(&expr, &mut args)?;
        if let Kind::At(_, clock) = &expr.0.kind {
            if let Some(name) = clock.strip_suffix("()") {
                if let Some((target, prefix)) = self.lookup(scope, name)? {
                    steps.push(Step::Timestamp(args.remove(0)));
                    steps.push(self.invoke(target, prefix, Vec::new())?);
                    return Ok(());
                }
            }
        }
        if matches!(expr.0.kind, Kind::KeepNames(ref inner) if inner.template_suffix_target()) {
            values.push(args.remove(0));
            return Ok(());
        }
        // A template shadows the entire aggregate, including grouping and
        // limit. Keep any limit belonging to the substituted body itself.
        if let Kind::Extra(Extra::Limit(aggregate, _)) = &expr.0.kind {
            if let Kind::Aggregate(name, ..) = &aggregate.0.kind {
                if self.lookup(scope, name)?.is_some() {
                    values.push(args.remove(0));
                    return Ok(());
                }
            }
        }
        if let Some(time) = time::substitute(self, &expr, &args)? {
            values.push(time);
            return Ok(());
        }
        match &expr.0.kind {
            Kind::Extra(Extra::BoundSelector(..)) => {
                values.push(self.selection(&args[0], &args[1])?);
                return Ok(());
            }
            Kind::Extra(Extra::Matcher(..) | Extra::FilterRef(..) | Extra::Selectors(..)) => {
                // A materialized metric in a caller is already resolved.
                let resolved = matches!(&expr.0.kind, Kind::Extra(Extra::Selectors(items,..))
                                if items.iter().all(|i| matches!(i.0.kind, Kind::Selector(_))));
                let mut filters = if resolved {
                    expr
                } else {
                    self.materialize(&expr, &args)?
                };
                if !fragment {
                    filters = self.normalize(&filters)?;
                }
                if !fragment && !resolved {
                    if let Some((step, rest)) = self.substitute(&filters, scope)? {
                        steps.push(Step::Select(rest));
                        steps.push(step);
                        return Ok(());
                    }
                }
                values.push(filters);
                return Ok(());
            }
            Kind::KeepNames(_) if literal(&args[0]).is_some() => {
                values.push(args.remove(0));
                return Ok(());
            }
            Kind::Binary(b) if b.op == "+" => {
                if let (Some(left), Some(right)) = (literal(&args[0]), literal(&args[1])) {
                    self.charge(left.len() + right.len())?;
                    let data = [left, right].concat();
                    let kind = match String::from_utf8(data) {
                        Ok(text) => Kind::String(text),
                        Err(e) => Kind::ByteString(e.into_bytes().into()),
                    };
                    values.push(Expr::new(
                        kind,
                        crate::expression::Type::String,
                        Some(Mode::MetricsQl),
                    ));
                    return Ok(());
                }
            }
            _ => {}
        }
        let changed = expr
            .children()
            .iter()
            .zip(&args)
            .any(|(a, b)| !a.shares_node(b));
        let expr = self.modifiers(&expr, scope)?.unwrap_or(expr);
        if changed {
            values.push(expr.rebuild_children(args, Validation::Strict, Mode::MetricsQl)?);
        } else {
            values.push(expr);
        }
        Ok(())
    }

    fn expand(&mut self, root: &Expr) -> Result<Expr> {
        let mut steps = vec![Step::Visit(root.clone(), 0, false)];
        let mut values = Vec::<Expr>::new();
        while let Some(step) = steps.pop() {
            self.charge(1)?;
            match step {
                Step::Visit(expr, scope, fragment) => {
                    self.visit(expr, scope, fragment, &mut steps, &mut values)?;
                }
                Step::Store(key) => {
                    let value = values.last().expect("expanded expression");
                    render::checked_complexity(value, Mode::MetricsQl, self.options.limits)?;
                    self.cache.insert(key, value.clone());
                }
                Step::Timestamp(input) => {
                    let at = values.pop().expect("clock value");
                    values.push(Expr::apply_with_mode(
                        "at_expr",
                        "",
                        "",
                        &[input, at],
                        Some(Mode::MetricsQl),
                    )?);
                }
                Step::Select(filters) => {
                    let base = values.pop().expect("metric binding");
                    values.push(self.selection(&base, &filters)?);
                }
                Step::Finish(expr, scope, count, fragment) => {
                    self.finish(expr, scope, count, fragment, &mut steps, &mut values)?;
                }
            }
        }
        Ok(values.pop().expect("expanded root"))
    }
}

fn literal(expr: &Expr) -> Option<&[u8]> {
    match &expr.ungrouped().0.kind {
        Kind::String(text) => Some(text.as_bytes()),
        Kind::ByteString(bytes) => Some(bytes),
        _ => None,
    }
}
