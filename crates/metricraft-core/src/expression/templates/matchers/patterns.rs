//! Keep regex requirements as borrowed fragments until a call provides all
//! parameters. This scratch state belongs to one checked rendering.
use super::{binding, regex, Expr, Kind, Result, Scope, Target};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(super) enum Piece<'a> {
    Text(&'a str),
    Parameter(&'a Expr, usize),
}

pub(super) fn piece<'a>(scopes: &[Scope<'a>], value: &'a Expr) -> Result<Piece<'a>> {
    match binding(scopes, value) {
        Some(Target::Value(expr)) => {
            if let Kind::String(text) = &expr.0.kind {
                return Ok(Piece::Text(text));
            }
        }
        Some(Target::Parameter(decl, index)) => return Ok(Piece::Parameter(decl, index)),
        None => return Err("unbound regex reference".into()),
    }
    Err("regex matcher requires a string literal or parameter".into())
}

#[derive(Default)]
pub(in crate::expression) struct Patterns<'a> {
    pending: HashMap<*const Expr, Vec<Vec<Piece<'a>>>>,
}

impl<'a> Patterns<'a> {
    pub(super) fn check(
        &mut self,
        scopes: &[Scope<'a>],
        pieces: Vec<Piece<'a>>,
        budget: &mut regex::Budget,
        deferred: bool,
    ) -> Result<()> {
        if pieces.iter().any(|p| matches!(p, Piece::Parameter(..))) {
            // Charge before retaining any forwarded fragments. Repeated calls
            // cannot grow the pending list without consuming the build budget.
            budget.charge(
                pieces.len(),
                pieces.len(),
                "forwarded regex exceeds max_output_bytes",
            )?;
            for scope in scopes.iter().rev() {
                if let Scope::Parameters(_, decl) = scope {
                    if pieces.iter().any(
                        |p| matches!(p, Piece::Parameter(owner, _) if std::ptr::eq(*owner, *decl)),
                    ) {
                        self.pending.entry(*decl).or_default().push(pieces);
                        return Ok(());
                    }
                }
            }
            return Err("unbound regex parameter".into());
        }
        let mut pattern = String::new();
        for p in pieces {
            let Piece::Text(text) = p else { unreachable!() };
            // Literal-only expressions were already charged by the parser.
            let work = if deferred {
                text.len().saturating_mul(32)
            } else {
                0
            };
            budget.charge(
                text.len(),
                work,
                "concatenated regex values exceed max_output_bytes",
            )?;
            pattern.push_str(text);
        }
        budget.validate(&pattern)
    }

    fn argument(
        out: &mut Vec<Piece<'a>>,
        scopes: &[Scope<'a>],
        arg: &'a Expr,
        budget: &mut regex::Budget,
    ) -> Result<()> {
        let mut pending = vec![arg];
        while let Some(value) = pending.pop() {
            budget.charge(1, 1, "regex argument exceeds max_output_bytes")?;
            if let Kind::Binary(binary) = &value.0.kind {
                pending.extend([&binary.rhs, &binary.lhs]);
            } else {
                out.push(piece(scopes, value)?);
            }
        }
        Ok(())
    }

    pub(in crate::expression) fn call(
        &mut self,
        scopes: &[Scope<'a>],
        decl: &Expr,
        args: &'a [Expr],
        budget: &mut regex::Budget,
    ) -> Result<()> {
        let key = decl as *const Expr;
        let Some(patterns) = self.pending.remove(&key) else {
            return Ok(());
        };
        for parts in &patterns {
            budget.charge(
                parts.len(),
                parts.len(),
                "regex call exceeds max_output_bytes",
            )?;
            let mut next = Vec::with_capacity(parts.len());
            for &p in parts {
                match p {
                    Piece::Parameter(owner, index) if std::ptr::eq(owner, decl) => {
                        Self::argument(&mut next, scopes, &args[index], budget)?
                    }
                    other => next.push(other),
                }
            }
            self.check(scopes, next, budget, true)?;
        }
        self.pending.insert(key, patterns);
        Ok(())
    }

    pub(in crate::expression) fn reset(&mut self, decl: &Expr) {
        self.pending.remove(&(decl as *const Expr));
    }
}
