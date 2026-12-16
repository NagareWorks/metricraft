//! Revalidate parsed matcher values on edits, including moves between scopes.
use super::{Expr, Kind, ReferenceKind, Result, Scope, Template, TypeChecks};
use crate::expression::parser::regex;

impl<'a> TypeChecks<'a> {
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

fn literal<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Result<&'a str> {
    let mut binding = value;
    if let Kind::Template(Template::Reference(name, ..)) = &value.0.kind {
        for scope in scopes.iter().rev() {
            match scope {
                Scope::Parameters(params) if params.names.contains(name) => break,
                Scope::Bindings(values) => {
                    if let Some((_, expr)) = values.iter().rev().find(|(key, _)| key == name) {
                        binding = expr;
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    let Kind::String(pattern) = &binding.0.kind else {
        return Err("regex matcher requires a literal WITH binding".into());
    };
    Ok(pattern)
}

fn validate(pattern: &str) -> Result<()> {
    regex::validate(pattern).map_err(|(_, message)| message.to_owned())
}
