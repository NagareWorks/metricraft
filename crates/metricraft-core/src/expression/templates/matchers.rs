//! Revalidate parsed matcher values on edits, including moves between scopes.
use super::{Expr, Kind, Result, Scope, Template, TypeChecks};
use crate::expression::{parser::regex, syntax};
use std::collections::{BTreeMap, BTreeSet};
pub(super) mod names;
pub(super) mod patterns;
pub(super) mod propagation;

// The same parameter may be used as both a metric and a filter set.
// Forward these constraints to the caller without expanding any body.
#[derive(Default, Clone, Copy)]
pub(super) struct Requirements {
    metric: bool,
    labels: bool,
    duration: bool,
    single: bool,
    bare: bool,
    filters: bool,
    string: bool,
}

impl<'a> TypeChecks<'a> {
    pub(in crate::expression) fn bound_selector(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
        filters: &'a Expr,
    ) -> Result<()> {
        let (count, empty) = syntax::selector_counts(filters).unwrap();
        if !syntax::valid_filters(filters, true) {
            return Err(
                "WITH metric requires unnamed additional filters without exact __name__".into(),
            );
        }
        let required = Requirements {
            metric: true,
            single: count > 1 && empty < count,
            ..Requirements::default()
        };
        // Empty braces keep an editable child but add no metric constraint.
        if count != empty {
            self.require_argument(scopes, reference, required)?;
        }
        self.filtered_metric = true;
        self.validate()
    }

    // Keep the declaration slot as the key, including under one VM rollup.
    // A computed name in a timestamp is not the owner of its target series.
    pub(in crate::expression) fn metric_owner(
        scopes: &[Scope<'a>],
        expr: &Expr,
    ) -> Option<&'a Expr> {
        let owner = scopes.last()?.declaration()?;
        syntax::metric_source(binding_body(owner))
            .shares_node(expr)
            .then_some(owner)
    }

    pub(in crate::expression) fn computed_selector(
        &mut self,
        owner: Option<&'a Expr>,
        value: &'a Expr,
        single: bool,
    ) -> Result<()> {
        let metric = syntax::metric_source(binding_body(value));
        if !single
            && self.validation == crate::expression::Validation::Source
            && syntax::selector_counts(metric) == Some((1, 1))
        {
            return Ok(());
        }
        check_metric(metric, single)?;
        let inherited = self
            .inherited_alternatives
            .contains(&(value as *const Expr));
        if inherited && single {
            return Err("WITH metric and additional filters cannot both contain or".into());
        }
        if inherited || syntax::selector_counts(metric).is_some_and(|(n, _)| n > 1) {
            if let Some(owner) = owner {
                self.inherited_alternatives.insert(owner as *const Expr);
            }
        }
        Ok(())
    }

    // A literal-led sum, matcher or prefix requires an ungrouped string.
    // Retain just the parameter slots that actually reach such a position.
    pub(in crate::expression) fn string_fragment(
        &mut self,
        scopes: &[Scope<'a>],
        value: &'a Expr,
        budget: &mut regex::Budget,
    ) -> Result<()> {
        if !self.saw_string_group && !self.inferred {
            return Ok(());
        }
        let mut pieces = Vec::new();
        patterns::collect(scopes, value, &mut pieces, budget)?;
        for piece in pieces {
            if let patterns::Piece::Parameter(decl, index) = piece {
                self.argument_requirements
                    .entry((decl, index))
                    .or_default()
                    .string = true;
            }
        }
        Ok(())
    }

    pub(super) fn check_arguments(
        &mut self,
        scopes: &[Scope<'a>],
        decl: &Expr,
        args: &'a [Expr],
        budget: &mut regex::Budget,
    ) -> Result<()> {
        for (index, arg) in args.iter().enumerate() {
            let slot = (decl as *const Expr, index);
            if self
                .string_parameters
                .get(&slot)
                .is_some_and(|&string| string != (arg.0.ty == super::Type::String))
            {
                return Err(format!(
                    "invalid template call: argument type mismatch at position {}",
                    index + 1
                ));
            }
            if let Some(mut required) = self.argument_requirements.get(&slot).copied() {
                if required.string {
                    self.string_fragment(scopes, arg, budget)?;
                    continue;
                }
                // VM can attach filters through one rollup. Once a forwarding
                // call supplies that layer, all outer arguments must be bare.
                let mut target = arg;
                if !required.filters && !required.bare && !required.labels && !required.duration {
                    target = syntax::metric_source(arg);
                    required.bare = !target.shares_node(arg);
                }
                self.require_argument(scopes, target, required)?;
            }
        }
        Ok(())
    }

    pub(in crate::expression) fn duration_reference(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> Result<()> {
        self.require_argument(
            scopes,
            reference,
            Requirements {
                duration: true,
                ..Requirements::default()
            },
        )
    }

    pub(in crate::expression) fn label_parameter(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> Result<()> {
        match lookup_binding(scopes, reference, false) {
            Some(Target::Parameter(..)) => {}
            Some(Target::Value(expr)) if matches!(&binding_body(expr).0.kind, Kind::Tuple(items) if items.is_empty()) => {
                return Ok(())
            }
            _ => return Err("expected a WITH label parameter or an empty list".into()),
        }
        self.require_argument(
            scopes,
            reference,
            Requirements {
                labels: true,
                ..Requirements::default()
            },
        )
    }

    // Record an inherited name constraint once per definition, not on
    // the shared node. Another scope can bind the same list differently.
    fn filter_owner(scopes: &[Scope<'a>]) -> Option<&'a Expr> {
        let owner = scopes.last()?.declaration()?;
        matches!(syntax::selector_counts(binding_body(owner)), Some((1, _))).then_some(owner)
    }

    pub(in crate::expression) fn note_name_filter(&mut self, scopes: &[Scope<'a>]) {
        if let Some(owner) = Self::filter_owner(scopes) {
            self.named_filters.insert(owner);
        }
    }

    pub(in crate::expression) fn filter_has_name(
        &self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> bool {
        let Some(name) = syntax::selector_reference(reference) else {
            return false;
        };
        matches!(resolve_slot(scopes, name, true), Some(Target::Value(slot)) if self.named_filters.contains(&(slot as *const Expr)))
    }

    pub(in crate::expression) fn filter_reference(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> Result<()> {
        let required = Requirements {
            filters: true,
            ..Requirements::default()
        };
        self.require_argument(scopes, reference, required)
    }

    fn require_argument(
        &mut self,
        scopes: &[Scope<'a>],
        value: &'a Expr,
        required: Requirements,
    ) -> Result<()> {
        self.require_target(scopes, binding(scopes, value), required)
    }

    fn require_target(
        &mut self,
        scopes: &[Scope<'a>],
        target: Option<Target<'a>>,
        required: Requirements,
    ) -> Result<()> {
        let target = match target {
            Some(Target::Parameter(decl, index)) => {
                let slot = self.argument_requirements.entry((decl, index)).or_default();
                slot.metric |= required.metric;
                slot.labels |= required.labels;
                slot.duration |= required.duration;
                slot.single |= required.single;
                slot.filters |= required.filters;
                slot.bare |= required.bare;
                return Ok(());
            }
            Some(Target::Value(target)) => target,
            None if required.filters => return Err("unbound WITH filter reference".into()),
            None => return Err("unbound WITH metric reference".into()),
        };
        // Two declarations may share a zero-argument definition after an
        // edit. Track constraints on the slot and inspect only its body.
        let declaration = target;
        let slot = target as *const Expr;
        let target = binding_body(target);
        // VM interprets the original spelling as seconds here. A size or
        // prefixed integer is a valid scalar but cannot become a duration.
        if required.duration
            && !matches!(target.0.kind, Kind::Extra(syntax::Extra::Duration(_)))
            && !matches!(&target.0.kind, Kind::Extra(syntax::Extra::TemplateNumber(text, _))
                if crate::expression::parser::vm_seconds_spelling(text))
            && !matches!(target.0.kind, Kind::Number(n) if n.is_finite() && !n.is_sign_negative())
        {
            return Err("WITH duration requires a nonnegative number or duration literal".into());
        }
        if required.labels
            && self
                .checked_labels
                .insert(std::sync::Arc::as_ptr(&target.0))
            && !modifier_names(target)
        {
            return Err("WITH modifier requires names without filters".into());
        }
        if required.metric {
            // A bare reference may itself resolve to a rolled-up binding.
            let metric = if required.bare {
                target
            } else {
                syntax::metric_source(target)
            };
            if required.single && self.dynamic_names.contains(&slot) {
                self.patterns
                    .require_single(scopes, declaration, Vec::new(), required.bare)?;
            }
            if required.single && self.inherited_alternatives.contains(&slot) {
                return Err("WITH metric and additional filters cannot both contain or".into());
            }
            if required.single
                || self.validation != crate::expression::Validation::Source
                || syntax::selector_counts(metric) != Some((1, 1))
            {
                check_metric(metric, required.single)?;
            }
        }
        if !required.filters {
            return Ok(());
        }
        // Resolve every use in its current scope, but scan each immutable
        // target's matcher chain at most once per outer WITH.
        if self
            .checked_filters
            .insert(std::sync::Arc::as_ptr(&target.0))
            && !syntax::is_filter_list(target)
        {
            return Err(
                "WITH filter requires an unnamed selector without alternatives or a nonempty exact __name__"
                    .into(),
            );
        }
        Ok(())
    }

    pub(in crate::expression) fn matcher_value(
        &mut self,
        scopes: &[Scope<'a>],
        value: &'a Expr,
        // None is a join prefix, not a label matcher.
        op: Option<&str>,
        budget: &mut regex::Budget,
    ) -> Result<()> {
        let is_regex = matches!(op, Some("=~" | "!~"));
        // Resolve only regex fragments. Equality needs no expanded string.
        let concatenated = matches!(value.0.kind, Kind::Binary(_));
        let mut pieces = Vec::new();
        let mut computed = false;
        let mut pending = Vec::new();
        let mut term = value;
        loop {
            match &term.0.kind {
                Kind::Binary(binary) => {
                    if binary.modified() {
                        return Err("a string fragment cannot contain binary modifiers".into());
                    }
                    // The only binary operator producing a string is '+'.
                    pending.push(&binary.rhs);
                    term = &binary.lhs;
                    continue;
                }
                Kind::Template(Template::Reference(name, _, kind)) if !kind.is_call() => {
                    // VM reads string fragments as raw names, without unescaping.
                    if !crate::expression::parser::names::valid(name, true, true) {
                        return Err("expected an unescaped WITH name in string fragment".into());
                    }
                }
                Kind::String(_) | Kind::ByteString(_) => {}
                _ => return Err("matcher value requires string literals or WITH references".into()),
            }
            if is_regex {
                computed |= patterns::collect(scopes, term, &mut pieces, budget)?;
                if !concatenated && !computed {
                    if let [patterns::Piece::Text(piece)] = pieces.as_slice() {
                        let piece = regex::pattern_text(piece).map_err(|(_, msg)| msg)?;
                        if self.checked_patterns.insert(piece) {
                            budget.validate(piece)?;
                        }
                        return Ok(());
                    }
                }
            }
            let Some(next) = pending.pop() else { break };
            term = next;
        }
        if is_regex {
            self.check_fragments(scopes, pieces, budget, computed, None)?;
        }
        Ok(())
    }
}

// MetricsQL getMetricName and isOnlyMetricName require a common
// nonempty exact name with no additional filters in any OR branch.
pub(super) fn modifier_name(expr: &Expr) -> Option<&[u8]> {
    fn name(value: &Expr) -> Option<&[u8]> {
        let Kind::Selector(s) = &value.0.kind else {
            return None;
        };
        let mut name = s.name.as_bytes();
        let mut current = s.matchers.as_deref();
        while let Some(m) = current {
            if m.label.as_ref() != b"__name__"
                || m.op != "="
                || m.value.is_empty()
                || !name.is_empty() && m.value.as_ref() != name
            {
                return None;
            }
            name = &m.value;
            current = m.previous.as_deref();
        }
        (!name.is_empty()).then_some(name)
    }
    if let Kind::Extra(syntax::Extra::Selectors(items, ..)) = &expr.0.kind {
        let (first, rest) = items.split_first()?;
        let common = name(first)?;
        return rest
            .iter()
            .all(|item| name(item) == Some(common))
            .then_some(common);
    }
    name(expr)
}

pub(super) fn modifier_names(expr: &Expr) -> bool {
    match &expr.0.kind {
        Kind::Tuple(args) => args.iter().all(|item| modifier_name(item).is_some()),
        Kind::Parenthesized(value) => modifier_name(value).is_some(),
        _ => modifier_name(expr).is_some(),
    }
}

fn check_metric(target: &Expr, single: bool) -> Result<()> {
    let (count, empty) =
        syntax::selector_counts(target).ok_or("WITH metric requires a direct selector binding")?;
    if single && count > 1 {
        return Err("WITH metric and additional filters cannot both contain or".into());
    }
    // VM expands m={} to zero groups, silently dropping m{job="api"}.
    if empty > 0 {
        return Err("WITH metric requires a nonempty selector binding".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Value(&'a Expr),
    Parameter(&'a Expr, usize),
}

fn binding<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Option<Target<'a>> {
    lookup_binding(scopes, value, true)
}

// Keep edit validation aligned with the syntax allowed at each use site.
fn lookup_binding<'a>(
    scopes: &[Scope<'a>],
    value: &'a Expr,
    follow_aliases: bool,
) -> Option<Target<'a>> {
    let Kind::Template(Template::Reference(first, ..)) = &value.0.kind else {
        return Some(Target::Value(value));
    };
    resolve_slot(scopes, first, follow_aliases)
}

fn binding_body(value: &Expr) -> &Expr {
    match &value.0.kind {
        Kind::Template(Template::Definition(params, body))
            if params.types.is_some() && params.names.is_empty() =>
        {
            body
        }
        _ => value,
    }
}

/// Walk the lexical expansion without materializing it. Each use site reports
/// at most one warning of each kind. For each binding and input state, visit
/// the body once, then replay only the parameter uses for each caller.
pub(in crate::expression) fn visit_reference<'a, S: Copy + Ord>(
    scopes: &[Scope<'a>],
    root: &'a Expr,
    initial: S,
    mut done: impl FnMut(&Expr, S) -> bool,
    descend: fn(&Expr, usize, S) -> Option<S>,
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    enum Task<'a> {
        Visit(&'a Expr),
        Arguments(&'a [Expr], (usize, usize)),
    }
    use Task::{Arguments, Visit};

    let mut pending = vec![(Visit(root), (scopes.len(), usize::MAX), 0, initial)];
    let mut nested: Vec<Nested<S>> = Vec::new();
    // One table per live lexical scope. A sibling WITH reusing the same
    // depth cannot see the previous scope's entries.
    type Uses<S> = BTreeMap<(usize, S), BTreeSet<(usize, S)>>;
    let mut uses: Vec<Uses<S>> = Vec::new();
    let mut arguments = Vec::new();
    while let Some((task, mut before, depth, state)) = pending.pop() {
        nested.truncate(depth);
        uses.resize_with(scopes.len() + depth + 1, BTreeMap::new);
        arguments.resize_with(uses.len(), BTreeSet::new);
        charge(1)?;
        let value = match task {
            Visit(value) => value,
            Arguments(args, (level, binding)) => {
                let params = &uses[level][&(binding, state)];
                charge(params.len())?;
                for &(index, input) in params.iter().rev() {
                    if let Some(arg) = args.get(index) {
                        // Different input contexts can replay the same nested
                        // argument. Its slot is stable within this caller's
                        // lexical prefix; never merge distinct argument slots.
                        let key = (before.1, arg as *const Expr, input);
                        if arguments[before.0].insert(key) {
                            pending.push((Visit(arg), before, depth, input));
                        }
                    }
                }
                continue;
            }
        };
        if done(value, state) {
            return Ok(());
        }
        let (scope, body) = match &value.0.kind {
            Kind::Template(Template::With(bindings, body)) => {
                (Scope::Bindings(bindings, None), body)
            }
            Kind::Template(Template::Reference(name, args, kind))
                if *kind != super::ReferenceKind::DeferredCall =>
            {
                let caller = before;
                let target =
                    match locate_slot(scopes, &nested, name, false, &mut before, &mut charge)? {
                        Some(Target::Value(target)) => target,
                        Some(Target::Parameter(_, index)) => {
                            if before.0 > scopes.len() {
                                let Nested::Analysis {
                                    outer: (level, binding),
                                    input,
                                    ..
                                } = nested[before.0 - scopes.len() - 1]
                                else {
                                    unreachable!()
                                };
                                uses[level]
                                    .entry((binding, input))
                                    .or_default()
                                    .insert((index, state));
                            }
                            continue;
                        }
                        None => continue,
                    };
                // LIFO: finish the declaration before following its arguments
                // in the caller's environment. Unused arguments stay unvisited.
                if !args.is_empty() {
                    pending.push((Arguments(args, before), caller, depth, state));
                }
                let std::collections::btree_map::Entry::Vacant(entry) =
                    uses[before.0].entry((before.1, state))
                else {
                    continue;
                };
                entry.insert(BTreeSet::new());
                if let Kind::Template(Template::Definition(signature, body)) = &target.0.kind {
                    (Scope::Parameters(signature, target), body)
                } else {
                    pending.push((Visit(target), before, depth, state));
                    continue;
                }
            }
            _ => {
                let children = value.child_refs();
                charge(children.len())?;
                pending.extend(children.enumerate().rev().filter_map(|(slot, child)| {
                    descend(value, slot, state).map(|next| (Visit(child), before, depth, next))
                }));
                continue;
            }
        };
        nested.push(Nested::Analysis {
            scope,
            outer: before,
            input: state,
        });
        pending.push((
            Visit(body),
            (scopes.len() + nested.len(), usize::MAX),
            nested.len(),
            state,
        ));
    }
    Ok(())
}

fn resolve_slot<'a>(
    scopes: &[Scope<'a>],
    name: &'a str,
    follow_aliases: bool,
) -> Option<Target<'a>> {
    locate_slot::<()>(
        scopes,
        &[],
        name,
        follow_aliases,
        &mut (scopes.len(), usize::MAX),
        |_| Ok(()),
    )
    .expect("unmetered lookup cannot fail")
}

// A nested string body may point back into an earlier binding. Store just
// the borrowed names and the lexical prefix visible at the declaration.
enum Nested<'a, S = ()> {
    // Diagnostics follow parameter uses. String expansion below substitutes
    // the actual arguments immediately instead.
    Analysis {
        scope: Scope<'a>,
        outer: (usize, usize),
        input: S,
    },
    Bindings {
        bindings: &'a [(String, Expr)],
        outer: (usize, usize),
    },
    // The body sees the lexical prefix at declaration time. Each argument
    // resolves where the call was made, including a shadowing inner WITH.
    Call {
        names: &'a [String],
        args: &'a [Expr],
        outer: (usize, usize),
        caller: (usize, usize),
    },
}

// A concatenated binding introduces several lookups. Each term sees
// precisely the scopes and the binding prefix preceding its declaration.
fn locate_slot<'a, S>(
    scopes: &[Scope<'a>],
    nested: &[Nested<'a, S>],
    mut name: &'a str,
    follow_aliases: bool,
    before: &mut (usize, usize),
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<Option<Target<'a>>> {
    // Each alias sees only the prefix before its own declaration.
    // Continue backwards without restarting at the caller or cloning an AST.
    let mut cursor = *before;
    while cursor.0 != 0 {
        charge(1)?;
        let (level, limit) = cursor;
        let local;
        let scope = if level > scopes.len() {
            match &nested[level - scopes.len() - 1] {
                Nested::Analysis { scope, outer, .. } => {
                    cursor = *outer;
                    scope
                }
                Nested::Bindings { bindings, outer } => {
                    cursor = *outer;
                    local = Scope::Bindings(bindings, None);
                    &local
                }
                Nested::Call {
                    names,
                    args,
                    outer,
                    caller,
                } => {
                    for (param, arg) in names.iter().zip(*args) {
                        charge(param.len().min(name.len()).max(1))?;
                        if param == name {
                            *before = *caller;
                            return Ok(Some(Target::Value(arg)));
                        }
                    }
                    cursor = *outer;
                    continue;
                }
            }
        } else {
            cursor = (level - 1, usize::MAX);
            &scopes[level - 1]
        };
        match scope {
            Scope::Parameters(params, decl) => {
                for (i, param) in params.names.iter().enumerate() {
                    charge(param.len().min(name.len()).max(1))?;
                    if param == name {
                        *before = (level, i);
                        return Ok(Some(Target::Parameter(decl, i)));
                    }
                }
            }
            Scope::Bindings(values, _) => {
                let end = values.len().min(limit);
                for (index, (key, expr)) in values[..end].iter().enumerate().rev() {
                    charge(key.len().min(name.len()).max(1))?;
                    if key != name {
                        continue;
                    }
                    let target = binding_body(expr);
                    match &target.0.kind {
                        Kind::Template(Template::Reference(alias, args, kind))
                            if follow_aliases
                                && args.is_empty()
                                && *kind != super::ReferenceKind::DeferredCall =>
                        {
                            name = alias
                        }
                        _ => {
                            *before = (level, index);
                            return Ok(Some(Target::Value(expr)));
                        }
                    }
                }
            }
        }
    }
    Ok(None)
}
