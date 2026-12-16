//! Revalidate parsed matcher values on edits, including moves between scopes.
use super::{Expr, Kind, ReferenceKind, Result, Scope, Template, TypeChecks};
use crate::expression::{parser::regex, syntax};

impl<'a> TypeChecks<'a> {
    pub(in crate::expression) fn bound_selector(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
        filters: &'a Expr,
    ) -> Result<()> {
        let (count, empty) = syntax::selector_counts(filters).unwrap();
        if count > 1 && empty > 0 {
            return Err("WITH metric requires nonempty alternatives".into());
        }
        if !syntax::valid_filters(filters, true) {
            return Err(
                "WITH metric requires unnamed additional filters without exact __name__".into(),
            );
        }
        match binding(scopes, reference).ok_or("unbound WITH metric reference")? {
            Target::Value(target) => check_metric(target, count > 1)?,
            Target::Parameter(decl, index) => {
                // The body precedes every call. Merge all uses of this slot;
                // any use with OR requires a single alternative at the call.
                *self.metric_params.entry((decl, index)).or_default() |= count > 1;
            }
        }
        self.filtered_metric = true;
        self.validate()
    }

    pub(super) fn metric_arguments(&self, decl: &Expr, args: &[Expr]) -> Result<()> {
        for (index, arg) in args.iter().enumerate() {
            if let Some(&single) = self.metric_params.get(&(decl as *const Expr, index)) {
                let mut target = arg;
                while let Kind::Offset(base, _) | Kind::At(base, _) = &target.0.kind {
                    target = base;
                }
                check_metric(target, single)?;
            }
        }
        Ok(())
    }

    pub(in crate::expression) fn filter_reference(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> Result<()> {
        let Some(Target::Value(target)) = binding(scopes, reference) else {
            return Err("unbound WITH filter reference".into());
        };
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
                Kind::Template(Template::Reference(_, _, ReferenceKind::Value)) => {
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
    let Kind::Template(Template::Reference(name, ..)) = &value.0.kind else {
        return Some(Target::Value(value));
    };
    for scope in scopes.iter().rev() {
        match scope {
            Scope::Parameters(params, decl) => {
                if let Some(i) = params.names.iter().position(|p| p == name) {
                    return Some(Target::Parameter(decl, i));
                }
            }
            Scope::Bindings(values) => {
                if let Some((_, expr)) = values.iter().rev().find(|(key, _)| key == name) {
                    return Some(Target::Value(expr));
                }
            }
        }
    }
    None
}

fn literal<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Result<&'a str> {
    if let Some(Target::Value(expr)) = binding(scopes, value) {
        if let Kind::String(pattern) = &expr.0.kind {
            return Ok(pattern);
        }
    }
    Err("regex matcher requires a literal WITH binding".into())
}

fn validate(pattern: &str) -> Result<()> {
    regex::validate(pattern).map_err(|(_, message)| message.to_owned())
}
