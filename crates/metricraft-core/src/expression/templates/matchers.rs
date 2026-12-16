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
        let target = binding(scopes, reference).ok_or("unbound WITH metric reference")?;
        let (source_count, source_empty) = syntax::selector_counts(target)
            .ok_or("WITH metric requires a direct selector binding")?;
        let (count, empty) = syntax::selector_counts(filters).unwrap();
        if source_count > 1 && count > 1 {
            return Err("WITH metric and additional filters cannot both contain or".into());
        }
        // VM expands m={} to zero groups, silently dropping m{job="api"}.
        if source_empty > 0 || (count > 1 && empty > 0) {
            return Err(
                "WITH metric requires a nonempty selector binding and nonempty alternatives".into(),
            );
        }
        if !syntax::valid_filters(filters, true) {
            return Err(
                "WITH metric requires unnamed additional filters without exact __name__".into(),
            );
        }
        self.filtered_metric = true;
        self.validate()
    }

    pub(in crate::expression) fn filter_reference(
        &mut self,
        scopes: &[Scope<'a>],
        reference: &'a Expr,
    ) -> Result<()> {
        let target = binding(scopes, reference).ok_or("unbound WITH filter reference")?;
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

fn binding<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Option<&'a Expr> {
    let Kind::Template(Template::Reference(name, ..)) = &value.0.kind else {
        return Some(value);
    };
    for scope in scopes.iter().rev() {
        match scope {
            Scope::Parameters(params) if params.names.contains(name) => return None,
            Scope::Bindings(values) => {
                if let Some((_, expr)) = values.iter().rev().find(|(key, _)| key == name) {
                    return Some(expr);
                }
            }
            _ => {}
        }
    }
    None
}

fn literal<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Result<&'a str> {
    let Some(Kind::String(pattern)) = binding(scopes, value).map(|expr| &expr.0.kind) else {
        return Err("regex matcher requires a literal WITH binding".into());
    };
    Ok(pattern)
}

fn validate(pattern: &str) -> Result<()> {
    regex::validate(pattern).map_err(|(_, message)| message.to_owned())
}
