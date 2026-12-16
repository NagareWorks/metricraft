// Adapted from VictoriaMetrics/metricsql, Copyright 2019-2020 VictoriaMetrics, Inc.
// SPDX-License-Identifier: Apache-2.0
//! MetricsQL bindings. Grammar and visibility follow VictoriaMetrics/metricsql
//! v0.87.6, parser.go (parseWithExpr, parseWithArgExpr, expandWithExprExt).
//! Build the editable graph directly, before expansion or constant folding.
use super::super::templates::Template;
use super::{Expr, ParseErrorKind as Error, Parser, Result, Value};

mod functions;

pub(super) enum Binding<'a> {
    Value {
        reference: Expr,
        value: Expr,
        filter_list: bool,
    },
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
        if self.bindings.is_empty() {
            return Ok(None);
        }
        // Bound both the lookup and the corresponding scope check when rendering.
        self.charge(self.bindings.len().saturating_mul(name.len() + 1))?;
        Ok(self.bindings.iter().rposition(|(key, _)| *key == name))
    }

    // A function requiring arguments does not replace a label in a modifier
    // or the literal metric in an exact __name__ matcher.
    pub(super) fn vm_expands_name(&mut self, name: &str) -> Result<bool> {
        Ok(self.vm_binding(name)?.is_some_and(|index|
            !matches!(&self.bindings[index].1, Binding::Function(f) if !f.params.is_empty())
        ))
    }

    pub(super) fn vm_reference(&mut self, name: &str) -> Result<Option<Expr>> {
        let Some(index) = self.vm_binding(name)? else {
            return Ok(None);
        };
        match &self.bindings[index].1 {
            Binding::Value { reference, .. } | Binding::Parameter(reference) => {
                Ok(Some(reference.clone()))
            }
            // A bare metric may share its name with a function that requires arguments.
            Binding::Function(f) if !f.params.is_empty() => Ok(None),
            Binding::Function(_) => Err(self.error(
                Error::Unsupported,
                "use () to call a zero-argument WITH function",
            )),
        }
    }

    fn vm_symbol(&self) -> Result<&'a str> {
        let Value::Word(name) = self.tokens[self.index].value else {
            return Err(self.error(Error::Syntax, "expected a WITH name"));
        };
        let keyword = name.to_ascii_lowercase();
        if !super::super::templates::symbol(&keyword) || matches!(keyword.as_str(), "inf" | "nan") {
            return Err(self.error(Error::Unsupported, "unsupported MetricsQL WITH name"));
        }
        Ok(name)
    }

    pub(super) fn vm_with(&mut self, start: usize, depth: usize) -> Result<Expr> {
        let groups = self.grouped_strings;
        let matchers = self.matcher_references;
        self.expect("with")?;
        self.expect("(")?;
        if self.is(")") {
            return Err(self.error(Error::Unsupported, "empty MetricsQL WITH list"));
        }
        let outer = self.bindings.len();
        loop {
            let at = self.current().start;
            let name = self.vm_symbol()?;
            // The builder also compares binding names pairwise.
            self.charge((self.bindings.len() - outer).saturating_mul(name.len() + 1))?;
            if self.bindings[outer..].iter().any(|(key, _)| *key == name) {
                return Err(self.error(Error::Validation, "duplicate WITH binding"));
            }
            self.index += 1;
            let binding = if self.eat("(") {
                self.vm_function()?
            } else {
                self.expect("=")?;
                // VM expands filter lists before unwrapping parentheses.
                let bare = self.is("{");
                let value = self.expression(-1, depth + 1)?;
                let filter_list = bare && super::super::syntax::is_filter_list(&value);
                let reference = self.apply(at, "reference", name, value.value_type(), &[])?;
                Binding::Value {
                    reference,
                    value,
                    filter_list,
                }
            };
            self.bindings.push((name, binding));
            if !self.eat(",") || self.is(")") {
                break;
            }
        }
        self.expect(")")?;
        let body = self.expression(-1, depth + 1)?;
        if self.grouped_strings != groups && self.matcher_references != matchers {
            return Err(self.error(Error::Unsupported, "grouped strings in WITH matchers"));
        }
        let mut definitions = Vec::with_capacity(self.bindings.len() - outer);
        for (name, binding) in self.bindings.split_off(outer) {
            let value = match binding {
                Binding::Value { value, .. } => value,
                Binding::Function(f) => f.definition(self)?,
                Binding::Parameter(_) => unreachable!("parameters belong to a function scope"),
            };
            self.charge(name.len() + 3)?;
            definitions.push((name.to_owned(), value));
        }
        self.charge(2)?;
        let expr = Template::bind(definitions, body);
        self.checked_expr(start, self.tokens[self.index - 1].end, expr)
    }
}
