// Adapted from VictoriaMetrics/metricsql, Copyright 2019-2020 VictoriaMetrics, Inc.
// SPDX-License-Identifier: Apache-2.0
//! MetricsQL value bindings. Grammar and visibility follow VictoriaMetrics/metricsql
//! v0.87.6, parser.go (parseWithExpr, parseWithArgExpr, expandWithExprExt).
//! Build the editable graph directly, before expansion or constant folding.
use super::{Expr, ParseErrorKind as Error, Parser, Result, Value};

impl Parser<'_> {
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

    pub(super) fn vm_binding(&mut self, name: &str) -> Result<Option<Expr>> {
        if self.bindings.is_empty() {
            return Ok(None);
        }
        // Bound both the lookup and the corresponding scope check when rendering.
        self.charge(self.bindings.len().saturating_mul(name.len() + 1))?;
        Ok(self
            .bindings
            .iter()
            .rev()
            .find(|(key, _)| *key == name)
            .map(|(_, reference)| reference.clone()))
    }

    pub(super) fn vm_with(&mut self, start: usize, depth: usize) -> Result<Expr> {
        self.expect("with")?;
        self.expect("(")?;
        if self.is(")") {
            return Err(self.error(Error::Unsupported, "empty MetricsQL WITH list"));
        }
        let outer = self.bindings.len();
        let mut args = Vec::new();
        loop {
            let at = self.current().start;
            let Value::Word(name) = self.tokens[self.index].value else {
                return Err(self.error(Error::Syntax, "expected a WITH binding name"));
            };
            let keyword = name.to_ascii_lowercase();
            if !super::super::templates::symbol(&keyword)
                || matches!(keyword.as_str(), "inf" | "nan")
            {
                return Err(self.error(Error::Unsupported, "unsupported MetricsQL WITH name"));
            }
            // The builder also compares binding names pairwise.
            self.charge((self.bindings.len() - outer).saturating_mul(name.len() + 1))?;
            if self.bindings[outer..].iter().any(|(key, _)| *key == name) {
                return Err(self.error(Error::Validation, "duplicate WITH binding"));
            }
            self.index += 1;
            if self.is("(") {
                return Err(self.error(
                    Error::Unsupported,
                    "MetricsQL WITH functions are unsupported",
                ));
            }
            self.expect("=")?;
            let key = self.apply(at, "string", name, "", &[])?;
            let value = self.expression(-1, depth + 1)?;
            // Only earlier bindings (including the outer name when shadowing)
            // are visible inside a definition. Later names are ordinary metrics.
            let reference = self.apply(at, "reference", name, value.value_type(), &[])?;
            self.bindings.push((name, reference));
            args.extend([key, value]);
            if !self.eat(",") || self.is(")") {
                break;
            }
        }
        self.expect(")")?;
        let body = self.expression(-1, depth + 1)?;
        self.bindings.truncate(outer);
        args.insert(0, body);
        self.apply(start, "with", "", "", &args)
    }
}
