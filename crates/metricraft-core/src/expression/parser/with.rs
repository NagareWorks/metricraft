// Adapted from VictoriaMetrics/metricsql, Copyright 2019-2020 VictoriaMetrics, Inc.
// SPDX-License-Identifier: Apache-2.0
//! MetricsQL bindings. Grammar and visibility follow VictoriaMetrics/metricsql
//! v0.87.6, parser.go (parseWithExpr, parseWithArgExpr, expandWithExprExt).
//! Build the editable graph directly, before expansion or constant folding.
use super::super::{syntax, templates::Template, Type};
use super::{Expr, ParseErrorKind as Error, Parser, Result, Value};

mod functions;

pub(super) enum Binding<'a> {
    Value {
        reference: Expr,
        value: Expr,
        filter_list: bool,
        direct_selector: bool,
        function: bool,
    },
    // Created only while typing an uncalled declaration.
    UnresolvedParameter(usize),
    Parameter(Expr),
    Function(Box<functions::Function<'a>>),
}

impl<'a> Parser<'a> {
    // VM resolves calls against case-sensitive bindings before it recognizes
    // built-ins. Check both spellings before the shared AST normalizes a call.
    pub(super) fn vm_check_call(&mut self, name: &str, normalized: &str) -> Result<()> {
        if self.vm_binding(name)?.is_some()
            || name != normalized && self.vm_binding(normalized)?.is_some()
        {
            return Err(self.error(Error::Unsupported, "WITH binding conflicts with a call"));
        }
        Ok(())
    }

    pub(super) fn vm_binding(&mut self, name: &str) -> Result<Option<usize>> {
        self.vm_binding_as(name, Type::Instant)
    }

    // Resolve the slot before choosing a default. Shadowed parameters and
    // calls with known argument types must keep their own signatures.
    pub(super) fn vm_binding_as(&mut self, name: &str, hint: Type) -> Result<Option<usize>> {
        if self.bindings.is_empty() {
            return Ok(None);
        }
        // Bound both the lookup and the corresponding scope check when rendering.
        self.charge(self.bindings.len().saturating_mul(name.len() + 1))?;
        let slot = self.bindings.iter().rposition(|(key, _)| *key == name);
        if let Some(i) = slot {
            if let Binding::UnresolvedParameter(first) = self.bindings[i].1 {
                let hint = if hint == Type::Instant && self.vm_direct_timestamp()? {
                    Type::Scalar
                } else {
                    hint
                };
                let anchor = &self.tokens[first];
                let span = anchor.start..anchor.end;
                let value = self.vm_value(span, name, hint)?;
                self.bindings[i].1 = Binding::Parameter(value);
            }
        }
        Ok(slot)
    }

    // A function requiring arguments does not replace a label in a modifier
    // or the literal metric in an exact __name__ matcher.
    pub(super) fn vm_value_slot(&mut self, name: &str) -> Result<Option<usize>> {
        self.vm_value_slot_as(name, Type::Instant)
    }

    pub(super) fn vm_value_slot_as(&mut self, name: &str, hint: Type) -> Result<Option<usize>> {
        Ok(self
            .vm_binding_as(name, hint)?
            .filter(|&i| !matches!(self.bindings[i].1, Binding::Function(_))))
    }

    pub(super) fn vm_reference(&mut self, start: usize, name: &str) -> Result<Option<Expr>> {
        let Some(slot) = self.vm_value_slot(name)? else {
            return Ok(None);
        };
        if self.is("{") {
            return self.selector_for(start, name, Some(slot)).map(Some);
        }
        self.vm_selection(start, slot, None).map(Some)
    }

    pub(super) fn vm_selection(
        &mut self,
        start: usize,
        slot: usize,
        filters: Option<Expr>,
    ) -> Result<Expr> {
        let (name, binding) = &self.bindings[slot];
        let reference = match binding {
            Binding::Value { reference, .. } | Binding::Parameter(reference) => reference.clone(),
            Binding::UnresolvedParameter(_) | Binding::Function(_) => {
                unreachable!("only value slots can select a metric")
            }
        };
        let Some(filters) = filters else {
            return Ok(reference);
        };
        // Keep the existing editable filters child of m{} on selectors.
        // A scalar or computed binding has no additional filters to edit.
        let selectable = match binding {
            Binding::Value {
                direct_selector, ..
            } => *direct_selector,
            Binding::Parameter(_) => matches!(
                reference.0.ty,
                super::super::Type::Instant | super::super::Type::Range
            ),
            Binding::UnresolvedParameter(_) | Binding::Function(_) => false,
        };
        if !selectable {
            if syntax::selector_counts(&filters).is_some_and(|(count, empty)| count == empty) {
                return Ok(reference);
            }
            return Err(self.error(
                Error::Unsupported,
                "WITH matchers require a direct nonempty selector binding",
            ));
        }
        self.charge(name.len() + 1)?;
        let expr = syntax::bound_selector(&reference, &filters)
            .map_err(|message| self.error(Error::Validation, message))?;
        self.checked_expr(start, self.tokens[self.index - 1].end, expr)
    }

    pub(super) fn vm_value(
        &mut self,
        span: std::ops::Range<usize>,
        name: &str,
        ty: super::super::Type,
    ) -> Result<Expr> {
        self.charge(name.len() + 1)?;
        let reference =
            super::super::templates::ReferenceKind::ParsedValue.reference(name, Vec::new(), ty);
        self.checked_expr(span.start, span.end, reference)
    }

    fn vm_symbol(&self, parameter: bool) -> Result<&'a str> {
        let name = match &self.tokens[self.index].value {
            Value::Word(name) => *name,
            Value::Escaped(name) => name.as_str(),
            Value::String(name) if parameter => {
                let token = &self.tokens[self.index];
                let raw = &self.source[token.start + 1..token.end - 1];
                if raw != name
                    || !name
                        .chars()
                        .next()
                        .is_some_and(|c| c == ':' || super::names::start(c, true))
                {
                    return Err(self.error(Error::Unsupported, "unsupported quoted WITH parameter"));
                }
                name.as_str()
            }
            _ => return Err(self.error(Error::Syntax, "expected a WITH name")),
        };
        if !super::super::templates::parsed_symbol(name) {
            return Err(self.error(Error::Unsupported, "unsupported MetricsQL WITH name"));
        }
        Ok(name)
    }

    fn vm_selector_flags(&mut self, value: &Expr, bare: bool) -> Result<(bool, bool)> {
        if let super::super::Kind::Template(Template::Reference(alias, args, _)) = &value.0.kind {
            if args.is_empty() {
                let target = self.vm_value_slot(alias)?.map(|i| &self.bindings[i].1);
                match target {
                    Some(Binding::Value {
                        filter_list,
                        direct_selector,
                        ..
                    }) => return Ok((*filter_list, *direct_selector)),
                    Some(Binding::Parameter(reference)) => {
                        // Record the use now. Validate the actual selector at each call.
                        return Ok((
                            reference.0.ty == Type::Instant,
                            matches!(reference.0.ty, Type::Instant | Type::Range),
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok((
            bare && syntax::is_filter_list(value),
            matches!(
                syntax::selector_counts(syntax::metric_source(value)),
                Some((_, 0))
            ),
        ))
    }

    pub(super) fn vm_with(&mut self, start: usize, depth: usize) -> Result<Expr> {
        let groups = self.grouped_strings;
        let matchers = self.matcher_references;
        self.expect("with")?;
        self.expect("(")?;
        let outer = self.bindings.len();
        let enclosing = std::mem::replace(&mut self.in_declaration, true);
        while !self.is(")") {
            let at = self.current().start;
            let name = self.vm_symbol(false)?;
            // The builder also compares binding names pairwise.
            self.charge((self.bindings.len() - outer).saturating_mul(name.len() + 1))?;
            if self.bindings[outer..].iter().any(|(key, _)| *key == name) {
                return Err(self.error(Error::Validation, "duplicate WITH binding"));
            }
            self.index += 1;
            // A zero-argument body can be typed immediately. VM also lets
            // callers use it as a metric, filter list or string fragment.
            let function = self.eat("(");
            let binding = if function && !self.eat(")") {
                self.vm_function()?
            } else {
                self.expect("=")?;
                // VM expands filter lists before unwrapping parentheses.
                let bare = self.is("{");
                let direct =
                    bare || matches!(self.current().value, Value::Word(_) | Value::Escaped(_));
                let first = self.index;
                let mut value = self.template_argument(depth + 1)?;
                // Grouping survives VM substitution through a forwarded argument.
                if self.grouped_template_value(first, &value) {
                    value = self.apply(at, "parenthesize", "", "", &[value])?;
                }
                let (filter_list, direct_selector) = if direct {
                    self.vm_selector_flags(&value, bare)?
                } else {
                    (false, false)
                };
                let reference =
                    self.vm_value(at..self.tokens[self.index - 1].end, name, value.0.ty)?;
                Binding::Value {
                    reference,
                    value,
                    filter_list,
                    direct_selector,
                    function,
                }
            };
            self.bindings.push((name, binding));
            if !self.eat(",") || self.is(")") {
                break;
            }
        }
        self.expect(")")?;
        self.in_declaration = enclosing;
        let body = self.expression(-1, depth + 1)?;
        self.vm_check_unused(outer, depth)?;
        if self.grouped_strings != groups && self.matcher_references != matchers {
            return Err(self.error(Error::Unsupported, "grouped strings in WITH matchers"));
        }
        let mut definitions = Vec::with_capacity(self.bindings.len() - outer);
        for (name, binding) in self.bindings.split_off(outer) {
            let value = match binding {
                Binding::Value {
                    value,
                    function: true,
                    ..
                } => std::sync::Arc::new(super::super::templates::Signature::inferred(
                    &[],
                    Vec::new(),
                ))
                .define(value),
                Binding::Value { value, .. } => value,
                Binding::Function(f) => f.definition(),
                Binding::UnresolvedParameter(_) | Binding::Parameter(_) => {
                    unreachable!("parameters belong to a function scope")
                }
            };
            self.charge(name.len() + 3)?;
            definitions.push((name.to_owned(), value));
        }
        self.charge(2)?;
        let expr = Template::bind(definitions, body);
        self.checked_expr(start, self.tokens[self.index - 1].end, expr)
    }
}
