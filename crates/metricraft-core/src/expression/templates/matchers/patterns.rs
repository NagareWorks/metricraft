//! Keep regex requirements as borrowed fragments until a call provides all
//! parameters. This scratch state belongs to one checked rendering.
use super::{binding_body, locate_slot, regex, Expr, Kind, Result, Scope, Target, Template};
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(super) enum Piece<'a> {
    Text(&'a [u8]),
    Parameter(&'a Expr, usize),
}

// Expand only string fragments requested by the validator. Borrow the
// leaves and charge before following both edges, even for empty strings.
pub(super) fn collect<'a>(
    scopes: &[Scope<'a>],
    value: &'a Expr,
    out: &mut Vec<Piece<'a>>,
    budget: &mut regex::Budget,
) -> Result<bool> {
    let mut pending = vec![(value, (scopes.len(), usize::MAX), 0)];
    let mut nested = Vec::new();
    let mut computed = false;
    'next: while let Some((mut term, mut before, depth)) = pending.pop() {
        // A sibling may need a local scope that the previous fragment
        // skipped while following an alias. Restore its stack depth first.
        nested.truncate(depth);
        while let Kind::Template(Template::Reference(name, args, kind)) = &term.0.kind {
            if *kind == super::super::ReferenceKind::DeferredCall {
                return Err("expected a string fragment".into());
            }
            let caller = before;
            match locate_slot(
                scopes,
                &nested,
                name,
                args.is_empty(),
                &mut before,
                |units| {
                    budget.charge(
                        units,
                        units,
                        "computed string lookup exceeds max_output_bytes",
                    )
                },
            )? {
                Some(Target::Value(expr)) if !args.is_empty() => {
                    let Kind::Template(Template::Definition(signature, body)) = &expr.0.kind else {
                        return Err("expected a string function".into());
                    };
                    if signature.names.len() != args.len() {
                        return Err("invalid string function argument count".into());
                    }
                    budget.charge(1, 1, "string function expansion exceeds max_output_bytes")?;
                    computed = true;
                    nested.push(super::Nested::Call {
                        names: &signature.names,
                        args,
                        outer: before,
                        caller,
                    });
                    pending.push((
                        body,
                        (scopes.len() + nested.len(), usize::MAX),
                        nested.len(),
                    ));
                    continue 'next;
                }
                Some(Target::Value(expr)) => term = binding_body(expr),
                Some(Target::Parameter(decl, index)) => {
                    out.push(Piece::Parameter(decl, index));
                    continue 'next;
                }
                None => return Err("unbound string reference".into()),
            }
        }
        match &term.0.kind {
            Kind::String(text) => out.push(Piece::Text(text.as_bytes())),
            Kind::ByteString(bytes) => out.push(Piece::Text(bytes)),
            Kind::Parenthesized(_) => {
                return Err("grouped strings cannot be substituted in string fragments".into())
            }
            Kind::Binary(binary) if term.0.ty == super::super::Type::String => {
                if binary.strings.grouped(&binary.rhs) {
                    return Err("grouped strings cannot be substituted in string fragments".into());
                }
                budget.charge(2, 2, "computed string fragments exceed max_output_bytes")?;
                computed = true;
                pending.extend([(&binary.rhs, before, depth), (&binary.lhs, before, depth)]);
            }
            Kind::Template(Template::With(bindings, body)) => {
                budget.charge(1, 1, "nested string scopes exceed max_output_bytes")?;
                computed = true;
                nested.push(super::Nested::Bindings {
                    bindings,
                    outer: before,
                });
                pending.push((
                    body,
                    (scopes.len() + nested.len(), usize::MAX),
                    nested.len(),
                ));
            }
            _ => return Err("expected a string literal or parameter".into()),
        }
    }
    Ok(computed)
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
        let mut pattern = Vec::new();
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
            pattern.extend_from_slice(text);
        }
        budget.validate(regex::pattern_text(&pattern).map_err(|(_, message)| message)?)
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
                        budget.charge(1, 1, "regex argument exceeds max_output_bytes")?;
                        collect(scopes, &args[index], &mut next, budget)?;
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
