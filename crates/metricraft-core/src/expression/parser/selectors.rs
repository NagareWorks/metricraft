//! Selector values remain decoded data; no query fragments cross into the AST.
use super::{Expr, Mode, ParseErrorKind as Error, Parser, Result, Value};
use std::borrow::Cow;

struct SelectorGroup<'a> {
    expr: Expr,
    exact_name: Cow<'a, str>,
    has_name_filter: bool,
}

impl Parser<'_> {
    fn label(&mut self, grouping: bool) -> Result<String> {
        let extended = self.mode == Mode::PromQl
            && self.options.build.syntax_features & super::names::FEATURE != 0;
        let value = match &self.current().value {
            Value::Word(value) if super::names::valid(value, grouping && !extended, extended) => {
                (*value).to_owned()
            }
            Value::String(value) => {
                if self.mode == Mode::MetricsQl {
                    let raw = &self.source[self.current().start + 1..self.current().end - 1];
                    if raw.contains('\\') || !super::names::valid(raw, true, false) {
                        return Err(self.error(
                            Error::Unsupported,
                            "MetricsQL extended/escaped quoted identifiers are not implemented yet",
                        ));
                    }
                }
                value.clone()
            }
            _ => return Err(self.error(Error::Syntax, "expected a label name")),
        };
        self.index += 1;
        Ok(value)
    }

    pub(super) fn labels(&mut self) -> Result<Vec<Expr>> {
        self.expect("(")?;
        let mut result = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while !self.eat(")") {
            let start = self.current().start;
            if self.mode == Mode::PromQl && (self.is("inf") || self.is("nan") || self.is("without"))
            {
                return Err(self.error(
                    Error::Syntax,
                    "reserved token cannot be an unquoted grouping label",
                ));
            }
            let name = self.label(true)?;
            if self.vm_expands_name(&name)? {
                return Err(self.error(Error::Unsupported, "WITH expansion in modifier lists"));
            }
            if !seen.insert(name.clone()) {
                return Err(self.error(
                    Error::Unsupported,
                    "duplicate grouping labels are not supported by the AST",
                ));
            }
            result.push(self.apply(start, "string", &name, "", &[])?);
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(result)
    }

    pub(super) fn selector(&mut self, start: usize, metric: &str) -> Result<Expr> {
        let base = self.apply(
            start,
            if metric.is_empty() {
                "selector"
            } else {
                "metric"
            },
            metric,
            "",
            &[],
        )?;
        if !self.eat("{") || self.eat("}") {
            return Ok(base);
        }
        let mut group = self.selector_group(start, metric, base.clone())?;
        let mut groups = Vec::new();
        while self.mode == Mode::MetricsQl && self.eat("or") {
            // Each branch shares the name in memory but emits its own copy.
            self.charge(metric.len())?;
            groups.push(group);
            group = self.selector_group(self.current().start, metric, base.clone())?;
        }
        self.expect("}")?;
        if groups.is_empty() {
            return Ok(group.expr);
        }
        groups.push(group);
        self.selector_alternatives(start, &groups)
    }

    // VM propagates a single common exact name to branches without any name
    // filter. Resolve it now so extracting or replacing a sibling cannot retarget them.
    fn selector_alternatives(
        &mut self,
        start: usize,
        groups: &[SelectorGroup<'_>],
    ) -> Result<Expr> {
        let mut names = groups
            .iter()
            .map(|g| g.exact_name.as_ref())
            .filter(|name| !name.is_empty());
        let common = names
            .next()
            .filter(|first| names.all(|name| name == *first));
        let mut alternatives = Vec::with_capacity(groups.len());
        for group in groups {
            alternatives.push(match common {
                Some(name) if !group.has_name_filter => self.apply(
                    start,
                    "=",
                    "__name__",
                    name,
                    std::slice::from_ref(&group.expr),
                )?,
                _ => group.expr.clone(),
            });
        }
        self.apply(start, "selector_or", "", "", &alternatives)
    }

    fn selector_group<'a>(
        &mut self,
        start: usize,
        metric: &'a str,
        mut selector: Expr,
    ) -> Result<SelectorGroup<'a>> {
        let mut exact_name = Cow::Borrowed(metric);
        let mut has_name_filter = !metric.is_empty();
        loop {
            let quoted = matches!(self.current().value, Value::String(_));
            let label = self.label(false)?;
            if quoted
                && (self.is(",") || self.is("}") || (self.mode == Mode::MetricsQl && self.is("or")))
            {
                if self.mode == Mode::PromQl && !metric.is_empty() {
                    return Err(self.error(Error::Syntax, "duplicate metric name"));
                }
                // VM resolves quoted shorthand through its default WITH bindings first.
                if self.mode == Mode::MetricsQl
                    && matches!(label.as_str(), "ru" | "ttf" | "range_median" | "alias")
                {
                    return Err(
                        self.error(Error::Validation, "built-in template requires arguments")
                    );
                }
                // Unlike __name__="...", quoted shorthand invokes the binding.
                if self.vm_binding(&label)?.is_some() {
                    return Err(
                        self.error(Error::Unsupported, "WITH expansion in quoted selectors")
                    );
                }
                self.check_metric_name(&mut exact_name, &label)?;
                has_name_filter = true;
                selector = self.apply(start, "=", "__name__", &label, &[selector])?;
            } else {
                if self.mode == Mode::PromQl && label == "__name__" && !metric.is_empty() {
                    return Err(self.error(Error::Validation, "metric name must not be set twice"));
                }
                let op = self.current().text().to_owned();
                if !matches!(op.as_str(), "=" | "!=" | "=~" | "!~") {
                    if self.vm_binding(&label)?.is_some() {
                        return Err(self.error(Error::Unsupported, "WITH expansion in selectors"));
                    }
                    return Err(self.error(Error::Syntax, "expected a label matcher"));
                }
                self.index += 1;
                let Value::String(value) = &self.current().value else {
                    if let Value::Word(name) = self.tokens[self.index].value {
                        if self.vm_binding(name)?.is_some() {
                            return Err(
                                self.error(Error::Unsupported, "WITH expansion in matcher values")
                            );
                        }
                    }
                    return Err(self.error(Error::Syntax, "expected a quoted matcher value"));
                };
                let value = value.clone();
                if label == "__name__" {
                    has_name_filter = true;
                    if op == "=" {
                        if self.vm_expands_name(&value)? {
                            return Err(
                                self.error(Error::Unsupported, "WITH expansion in metric names")
                            );
                        }
                        self.check_metric_name(&mut exact_name, &value)?;
                    }
                }
                if matches!(op.as_str(), "=~" | "!~") {
                    self.charge(value.len().saturating_mul(32))?;
                    super::regex::validate(&value)
                        .map_err(|(kind, message)| self.error(kind, message))?;
                }
                self.index += 1;
                selector = self.apply(start, &op, &label, &value, &[selector])?;
            }
            if self.mode == Mode::MetricsQl && self.is("+") {
                return Err(self.error(
                    Error::Unsupported,
                    "MetricsQL computed strings are not implemented yet",
                ));
            }
            if !self.eat(",") || self.is("}") {
                break;
            }
        }
        Ok(SelectorGroup {
            expr: selector,
            exact_name,
            has_name_filter,
        })
    }

    fn check_metric_name(&self, previous: &mut Cow<'_, str>, value: &str) -> Result<()> {
        if self.mode == Mode::MetricsQl {
            // Upstream treats an empty earlier name as unset, but rejects a
            // different name (including empty) after a nonempty exact name.
            if !previous.is_empty() && previous.as_ref() != value {
                return Err(self.error(Error::Validation, "conflicting exact metric names"));
            }
            if previous.is_empty() {
                *previous = Cow::Owned(value.to_owned());
            }
        }
        Ok(())
    }
}
