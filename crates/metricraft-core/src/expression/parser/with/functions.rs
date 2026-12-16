//! Retain one typed body per function. A call contributes argument types, never
//! substituted subtrees. Only the parser holds token offsets.
use super::super::super::templates::{ReferenceKind, Signature};
use super::super::super::Type;
use super::{Binding, Error, Expr, Parser, Result, Value};
use std::ops::Range;
use std::sync::Arc;

pub(in super::super) struct Function<'a> {
    params: Vec<&'a str>,
    body: Range<usize>,
    typed: Option<(Arc<Signature>, Expr)>,
}

impl Function<'_> {
    pub(super) fn definition(self, parser: &Parser<'_>) -> Result<Expr> {
        self.typed
            .map(|(signature, body)| signature.define(body))
            .ok_or_else(|| {
                let token = &parser.tokens[self.body.start];
                super::super::ParseError::kind(
                    Error::Unsupported,
                    token.start,
                    token.end,
                    "unused MetricsQL WITH function has no call for type inference",
                )
            })
    }
}

impl<'a> Parser<'a> {
    pub(super) fn vm_function(&mut self) -> Result<Binding<'a>> {
        let mut params = Vec::new();
        while !self.eat(")") {
            let name = self.vm_symbol()?;
            self.charge(params.len().saturating_mul(name.len() + 1))?;
            if params.contains(&name) {
                return Err(self.error(Error::Validation, "duplicate WITH parameter"));
            }
            params.push(name);
            self.index += 1;
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        self.expect("=")?;
        // Find the declaration boundary in the existing token buffer. Strings
        // are single tokens, even when their contents include delimiters.
        let start = self.index;
        let mut closing = Vec::new();
        loop {
            self.charge(1)?;
            let token = self.current();
            match token.text() {
                "," | ")" if closing.is_empty() => break,
                "(" => closing.push(")"),
                "[" => closing.push("]"),
                "{" => closing.push("}"),
                ")" | "]" | "}" => {
                    if closing.pop() != Some(token.text()) {
                        return Err(self.error(Error::Syntax, "mismatched WITH function delimiter"));
                    }
                }
                _ if matches!(token.value, Value::End) => {
                    return Err(self.error(Error::Syntax, "unterminated WITH function"));
                }
                _ => {}
            }
            self.index += 1;
        }
        if self.index == start {
            return Err(self.error(Error::Syntax, "expected a WITH function body"));
        }
        Ok(Binding::Function(Box::new(Function {
            params,
            body: start..self.index,
            typed: None,
        })))
    }

    pub(in super::super) fn vm_template_call(
        &mut self,
        start: usize,
        name: &str,
        depth: usize,
    ) -> Result<Option<Expr>> {
        let Some(slot) = self.vm_binding(name)? else {
            return Ok(None);
        };
        if !matches!(self.bindings[slot].1, Binding::Function(_)) {
            if self.tokens[self.index + 1].text() != ")" {
                return Ok(None);
            }
            self.index += 2;
            let reference = match &self.bindings[slot].1 {
                Binding::Value {
                    reference,
                    function: true,
                    ..
                } => {
                    let kind = reference.0.ty;
                    self.charge(1 + name.len())?;
                    ReferenceKind::InferredCall.reference(name, Vec::new(), kind)
                }
                // Normalize an empty call on a value or parameter to its
                // shared reference. There is no separate function body.
                Binding::Value { reference, .. } | Binding::Parameter(reference) => {
                    reference.clone()
                }
                Binding::Function(_) => unreachable!(),
            };
            return self
                .checked_expr(start, self.tokens[self.index - 1].end, reference)
                .map(Some);
        }
        // Parse arguments in the caller's scope. A nested call can establish
        // the signature before the outer call, as in f(f(up)).
        let args = self.arguments(depth, super::super::expressions::Arguments::Template)?;
        let Binding::Function(function) = &self.bindings[slot].1 else {
            unreachable!()
        };
        if args.len() != function.params.len() {
            return Err(self.error(
                Error::Validation,
                format!("invalid argument count for WITH function {name:?}"),
            ));
        }
        let kind = if let Some((signature, body)) = &function.typed {
            if !signature.accepts(&args) {
                return Err(self.error(
                    Error::Unsupported,
                    "MetricsQL WITH function requires consistent argument types",
                ));
            }
            body.0.ty
        } else {
            self.vm_type_function(slot, &args, depth)?
        };
        self.charge(1 + name.len() + args.len())?;
        let call = ReferenceKind::InferredCall.reference(name, args, kind);
        self.checked_expr(start, self.tokens[self.index - 1].end, call)
            .map(Some)
    }

    fn vm_type_function(&mut self, slot: usize, args: &[Expr], depth: usize) -> Result<Type> {
        // Like VM's expandWithExprExt, only earlier declarations are visible.
        // Move the suffix out temporarily, preserving any earlier signatures
        // learned while parsing this body. A parse error discards the parser.
        let mut caller = self.bindings.split_off(slot);
        let Binding::Function(function) = &mut caller[0].1 else {
            unreachable!()
        };
        let resume = self.index;
        self.index = function.body.start;
        let start = self.current().start;
        self.charge(args.len() + 1)?;
        for (&param, arg) in function.params.iter().zip(args) {
            let reference = self.apply(start, "reference", param, arg.value_type(), &[])?;
            self.bindings.push((param, Binding::Parameter(reference)));
        }
        let body = self.expression(-1, depth + 1)?;
        if self.index != function.body.end {
            return Err(self.error(Error::Syntax, "unexpected token in WITH function body"));
        }
        let kind = body.0.ty;
        function.typed = Some((Arc::new(Signature::inferred(&function.params, args)), body));
        self.bindings.truncate(slot);
        self.bindings.append(&mut caller);
        self.index = resume;
        Ok(kind)
    }
}
