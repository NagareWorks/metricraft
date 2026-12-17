//! Retain one typed body per function. A call contributes argument types, never
//! substituted subtrees. Only the parser holds token offsets.
use super::super::super::templates::{ReferenceKind, Signature};
use super::super::super::Type;
use super::{Binding, Error, Expr, Parser, Result, Value};
use std::ops::Range;
use std::sync::Arc;

pub(in super::super) struct Function {
    params: Vec<String>,
    body: Range<usize>,
    typed: Option<(Signature, Expr)>,
}

impl Function {
    pub(super) fn definition(self) -> Expr {
        let (signature, body) = self.typed.expect("all WITH bodies have been parsed");
        Arc::new(signature).define(body)
    }
}

impl<'a> Parser<'a> {
    pub(super) fn vm_function(&mut self) -> Result<Binding> {
        let mut params = Vec::new();
        while !self.eat(")") {
            let name = self.vm_symbol(true)?;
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
        let Some(mut call) = self.vm_template_at(slot, start, name, depth)? else {
            return Err(self.error(Error::Validation, "invalid argument count for WITH value"));
        };
        if self.eat("keep_metric_names") {
            // A bare value cannot own the suffix. Preserve the original
            // parentheses while resolving the same lexical value as before.
            if !call.template_suffix_target() {
                self.charge(1 + name.len())?;
                call = ReferenceKind::ValueCall.reference(name, Vec::new(), call.0.ty);
            }
            call = self.apply(start, "keep_metric_names", "", "", &[call])?;
        }
        Ok(Some(call))
    }

    pub(in super::super) fn vm_template_at(
        &mut self,
        slot: usize,
        start: usize,
        name: &str,
        depth: usize,
    ) -> Result<Option<Expr>> {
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
                Binding::UnresolvedParameter(_) | Binding::Function(_) => unreachable!(),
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
        let arity = function
            .typed
            .as_ref()
            .map_or(function.params.len(), |(sig, _)| sig.arity());
        if args.len() != arity {
            return Err(self.error(
                Error::Validation,
                format!("invalid argument count for WITH function {name:?}"),
            ));
        }
        let kind = if let Some((signature, body)) = &function.typed {
            if signature.primary(&args) {
                body.0.ty
            } else if let Some(kind) = signature.variant_result(&args) {
                kind
            } else {
                self.charge(signature.timestamp_work())?;
                let Binding::Function(function) = &mut self.bindings[slot].1 else {
                    unreachable!()
                };
                let (signature, body) = function.typed.as_mut().unwrap();
                let result = signature.specialize(body, &args);
                if result.is_none() && signature.invalid_timestamp(&args) {
                    return Err(self.error(Error::Validation, "WITH timestamp must be numeric"));
                }
                let prefer_string = result == Some(Type::String)
                    && body.0.ty != Type::String
                    && signature.string_addition();
                if prefer_string || result.is_none() && signature.forward_calls(body) {
                    // Replay a string-producing addition to preserve grouping,
                    // or a new forwarded signature to check its nested calls.
                    // Repeated calls reuse the already verified result.
                    self.vm_type_function(
                        slot,
                        Some(args.iter().map(|arg| arg.0.ty).collect()),
                        depth,
                    )?
                } else {
                    result.ok_or_else(|| {
                        self.error(
                            Error::Unsupported,
                            "MetricsQL WITH function requires compatible argument types",
                        )
                    })?
                }
            }
        } else {
            self.vm_type_function(slot, Some(args.iter().map(|arg| arg.0.ty).collect()), depth)?
        };
        self.charge(1 + name.len() + args.len())?;
        let call = ReferenceKind::InferredCall.reference(name, args, kind);
        self.checked_expr(start, self.tokens[self.index - 1].end, call)
            .map(Some)
    }

    // Give real calls priority. Later declarations can call earlier ones,
    // so only default the remaining parameters in reverse declaration order.
    // Even an unused function must have an editable, fully parsed body.
    pub(super) fn vm_check_unused(&mut self, outer: usize, depth: usize) -> Result<()> {
        for slot in (outer..self.bindings.len()).rev() {
            if let Binding::Function(f) = &self.bindings[slot].1 {
                if f.typed.is_none() {
                    self.vm_type_function(slot, None, depth)?;
                }
            }
        }
        Ok(())
    }

    fn vm_type_function(
        &mut self,
        slot: usize,
        types: Option<Vec<Type>>,
        depth: usize,
    ) -> Result<Type> {
        self.charge(self.bindings.len() - slot)?;
        // Like VM's expandWithExprExt, only earlier declarations are visible.
        // Move the suffix out temporarily, preserving any earlier signatures
        // learned while parsing this body. A parse error discards the parser.
        let mut caller = self.bindings.split_off(slot);
        let Binding::Function(function) = &mut caller[0].1 else {
            unreachable!()
        };
        let previous = function.typed.take().map(|(mut signature, body)| {
            function.params = signature.take_names();
            (signature, body)
        });
        let resume = self.index;
        self.index = function.body.start;
        if previous.is_some() {
            // Literal decoding and numeric normalization read the source,
            // even if the resulting value renders as just one character.
            let bytes = self.tokens[function.body.end - 1].end - self.current().start;
            self.charge(bytes)?;
        }
        // Anchor parameter errors at the first body token.
        let span = self.current().start..self.current().end;
        self.charge(function.params.len() + 1)?;
        for (i, param) in function.params.drain(..).enumerate() {
            let binding = match &types {
                Some(types) => Binding::Parameter(self.vm_value(span.clone(), &param, types[i])?),
                None => Binding::UnresolvedParameter(function.body.start),
            };
            self.bindings.push((param, binding));
        }
        let enclosing = std::mem::replace(&mut self.in_declaration, true);
        let mut body = self.expression(-1, depth + 1)?;
        self.in_declaration = enclosing;
        if self.index != function.body.end {
            return Err(self.error(Error::Syntax, "unexpected token in WITH function body"));
        }
        let kind = body.0.ty;
        let types = types.unwrap_or_else(|| {
            self.bindings[slot..]
                .iter()
                .map(|(_, binding)| match binding {
                    Binding::Parameter(reference) => reference.0.ty,
                    Binding::UnresolvedParameter(_) => Type::Instant,
                    _ => unreachable!("only parameters remain after parsing a function body"),
                })
                .collect()
        });
        // Move the decoded names into the shared signature. No parameter
        // copy or separate symbol table survives the first call.
        let names = self.bindings.drain(slot..).map(|(name, _)| name).collect();
        let mut signature = Signature::inferred(names, types);
        if let Some((prior, original)) = previous {
            if prior.forwarded() {
                signature.record_forwarded(prior, &mut body, original)
            } else {
                signature.select_string_body(prior, &body)
            }
            .ok_or_else(|| {
                self.error(
                    Error::Validation,
                    "incompatible signatures in WITH function",
                )
            })?;
        }
        function.typed = Some((signature, body));
        self.bindings.append(&mut caller);
        self.index = resume;
        Ok(kind)
    }
}
