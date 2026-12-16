//! Revalidate parsed matcher values on edits, including moves between scopes.
use super::{Expr, Kind, Result, Scope, Template, TypeChecks};
use crate::expression::{parser::regex, syntax};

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

    pub(super) fn check_arguments(
        &mut self,
        scopes: &[Scope<'a>],
        decl: &Expr,
        args: &'a [Expr],
    ) -> Result<()> {
        for (index, arg) in args.iter().enumerate() {
            // Literals, selectors and direct parameter forwarding cannot
            // introduce a function body. Keep aliases conservative.
            if !matches!(
                arg.0.kind,
                Kind::Number(_)
                    | Kind::String(_)
                    | Kind::Selector(_)
                    | Kind::Extra(syntax::Extra::Duration(_) | syntax::Extra::TemplateNumber(..))
            ) && !matches!(
                lookup_binding(scopes, arg, false),
                Some(Target::Parameter(..))
            ) {
                self.reexpanded = true;
                self.validate()?;
            }
            if let Some(mut required) = self
                .argument_requirements
                .get(&(decl as *const Expr, index))
                .copied()
            {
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
            Some(Target::Value(expr)) if matches!(&expr.0.kind, Kind::Tuple(items) if items.is_empty()) => {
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
        let target = match binding(scopes, value) {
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
        if required.duration
            && !matches!(
                target.0.kind,
                Kind::Extra(syntax::Extra::Duration(_) | syntax::Extra::TemplateNumber(..))
            )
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
            check_metric(metric, required.single)?;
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
                "WITH filter requires an unnamed selector without alternatives or __name__".into(),
            );
        }
        Ok(())
    }

    pub(in crate::expression) fn matcher_value(
        &mut self,
        scopes: &[Scope<'a>],
        value: &'a Expr,
        is_regex: bool,
        remaining: &mut usize,
    ) -> Result<()> {
        // Resolve only regex fragments. Equality needs no expanded string.
        let concatenated = matches!(value.0.kind, Kind::Binary(_));
        let mut pattern = String::new();
        let mut pending = Vec::new();
        let mut term = value;
        loop {
            match &term.0.kind {
                Kind::Binary(binary) => {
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
                    self.matcher_reference = true;
                    self.validate()?;
                }
                Kind::String(_) => {}
                _ => return Err("matcher value requires string literals or WITH references".into()),
            }
            if is_regex {
                let piece = literal(scopes, term)?;
                if !concatenated {
                    if self.checked_patterns.insert(piece) {
                        validate(piece)?;
                    }
                    return Ok(());
                }
                regex::append(&mut pattern, piece, remaining)
                    .map_err(|(_, message)| message.to_owned())?;
            }
            let Some(next) = pending.pop() else { break };
            term = next;
        }
        if is_regex {
            validate(&pattern)?;
        }
        Ok(())
    }
}

// VM expands an argument to one plain metric name or a flat list of
// names, preserving order. Duplicates are removed by the backend.
fn modifier_names(expr: &Expr) -> bool {
    fn name(value: &Expr) -> bool {
        let Kind::Selector(s) = &value.0.kind else {
            return false;
        };
        let mut name = s.name.as_ref();
        let mut current = s.matchers.as_deref();
        while let Some(m) = current {
            if m.label.as_ref() != "__name__"
                || m.op != "="
                || m.value.is_empty()
                || !name.is_empty() && m.value.as_ref() != name
            {
                return false;
            }
            name = &m.value;
            current = m.previous.as_deref();
        }
        !name.is_empty()
    }
    match &expr.0.kind {
        Kind::Tuple(args) => args.iter().all(name),
        Kind::Parenthesized(value) => name(value),
        _ => name(expr),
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
    let mut name = first;
    // Each alias sees only the prefix before its own declaration.
    // Continue backwards without restarting at the caller or cloning an AST.
    for scope in scopes.iter().rev() {
        match scope {
            Scope::Parameters(params, decl) => {
                if let Some(i) = params.names.iter().position(|p| p == name) {
                    return Some(Target::Parameter(decl, i));
                }
            }
            Scope::Bindings(values, _) => {
                for (key, expr) in values.iter().rev() {
                    if key != name {
                        continue;
                    }
                    let target = match &expr.0.kind {
                        Kind::Template(Template::Definition(params, body))
                            if params.types.is_some() && params.names.is_empty() =>
                        {
                            body
                        }
                        _ => expr,
                    };
                    match &target.0.kind {
                        Kind::Template(Template::Reference(alias, args, kind))
                            if follow_aliases
                                && args.is_empty()
                                && *kind != super::ReferenceKind::DeferredCall =>
                        {
                            name = alias
                        }
                        _ => return Some(Target::Value(target)),
                    }
                }
            }
        }
    }
    None
}

fn literal<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Result<&'a str> {
    if let Some(Target::Value(expr)) = lookup_binding(scopes, value, false) {
        if let Kind::String(pattern) = &expr.0.kind {
            return Ok(pattern);
        }
    }
    Err("regex matcher requires a literal WITH binding".into())
}

fn validate(pattern: &str) -> Result<()> {
    regex::validate(pattern).map_err(|(_, message)| message.to_owned())
}
