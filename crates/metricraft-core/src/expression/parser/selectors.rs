//! Selector values remain decoded data; no query fragments cross into the AST.
use super::super::{syntax, Kind, Type};
use super::with::Binding;
use super::{Expr, Mode, ParseError, ParseErrorKind as Error, Parser, Result, Value};
use std::borrow::Cow;

struct SelectorGroup<'a> {
    expr: Expr,
    exact_name: Cow<'a, [u8]>,
    has_name_filter: bool,
    shared: bool,
    computed_name: bool,
    symbol: Option<usize>,
}

impl Parser<'_> {
    fn label(&mut self, grouping: bool) -> Result<String> {
        let extended = self.mode == Mode::PromQl
            && self.options.build.syntax_features & super::names::FEATURE != 0;
        let value = match &self.current().value {
            Value::Escaped(value) if !grouping && value.contains(char::REPLACEMENT_CHARACTER) => {
                return Err(self.error(Error::Unsupported, "U+FFFD in a MetricsQL selector label"));
            }
            Value::Escaped(value) => value.clone(),
            Value::Word(value) if self.mode == Mode::MetricsQl => (*value).to_owned(),
            Value::Word(value) if super::names::valid(value, grouping && !extended, extended) => {
                (*value).to_owned()
            }
            Value::String(_) | Value::Bytes(_) | Value::QuotedIdent(_)
                if self.mode == Mode::MetricsQl =>
            {
                // A quoted label uses unescapeIdent even for backticks.
                let token = self.current();
                let at = token.start + 1;
                let end = token.end - 1;
                let raw = &self.source[at..end];
                if grouping {
                    super::names::vm_quoted_modifier(raw).ok_or_else(|| {
                        self.error(Error::Syntax, "invalid quoted MetricsQL modifier label")
                    })?
                } else {
                    if raw.contains(char::REPLACEMENT_CHARACTER) {
                        return Err(
                            self.error(Error::Unsupported, "U+FFFD in a MetricsQL identifier")
                        );
                    }
                    if raw.is_empty() {
                        return Err(self.error(Error::Syntax, "invalid quoted MetricsQL label"));
                    }
                    let (_, decoded) = super::names::vm_word(&self.source[..end], at, true, true)?;
                    decoded.unwrap_or_else(|| raw.to_owned())
                }
            }
            Value::String(value) => value.clone(),
            _ => return Err(self.error(Error::Syntax, "expected a label name")),
        };
        self.index += 1;
        Ok(value)
    }

    // Preserve the spelling as structured metadata. VM skips label
    // substitution for a shadowed aggregate, even for a parameter name.
    pub(super) fn vm_shadowed_grouping(&mut self) -> Result<Option<(bool, Vec<String>)>> {
        let without = self.eat("without");
        if !without && !self.eat("by") {
            return Ok(None);
        }
        self.expect("(")?;
        let mut labels = Vec::new();
        while !self.eat(")") {
            labels.push(self.label(true)?);
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(Some((without, labels)))
    }

    pub(super) fn labels(&mut self) -> Result<Vec<Expr>> {
        self.expect("(")?;
        let mut result = Vec::new();
        while !self.eat(")") {
            if self.mode == Mode::PromQl && (self.is("inf") || self.is("nan") || self.is("without"))
            {
                return Err(self.error(
                    Error::Syntax,
                    "reserved token cannot be an unquoted grouping label",
                ));
            }
            let name = self.label(true)?;
            let parameter = match self.vm_value_slot(&name)? {
                Some(slot) => match &self.bindings[slot].1 {
                    Binding::Parameter(reference) => Some(reference.clone()),
                    Binding::Value {
                        reference, value, ..
                    } if matches!(&value.0.kind,Kind::Tuple(items) if items.is_empty()) => {
                        Some(reference.clone())
                    }
                    _ => {
                        return Err(self.error(
                            Error::Unsupported,
                            "only WITH parameters can supply modifier labels",
                        ))
                    }
                },
                None => None,
            };
            result.push(match parameter {
                Some(reference) => reference,
                None => {
                    // Only the completed modifier emits this label. Its encoded
                    // size can be smaller than a standalone string expression.
                    self.charge(name.len() + 1)?;
                    Expr::new(Kind::String(name), Type::String, None)
                }
            });
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(result)
    }

    pub(super) fn selector(&mut self, start: usize, metric: &str) -> Result<Expr> {
        self.selector_for(start, metric, None)
    }

    pub(super) fn selector_for(
        &mut self,
        start: usize,
        metric: &str,
        binding: Option<usize>,
    ) -> Result<Expr> {
        let literal = if binding.is_some() { "" } else { metric };
        let base = self.apply(
            start,
            if literal.is_empty() {
                "selector"
            } else {
                "metric"
            },
            literal,
            "",
            &[],
        )?;
        if !self.eat("{") || self.eat("}") {
            return match binding {
                Some(slot) => self.vm_selection(start, slot, Some(base)),
                None => Ok(base),
            };
        }
        if self.mode == Mode::PromQl {
            return self.prom_matchers(start, base);
        }
        let mut group = self.selector_group(start, metric, base.clone())?;
        let mut groups = Vec::new();
        while self.eat("or") {
            // Each branch shares the name in memory but emits its own copy.
            self.charge(metric.len())?;
            groups.push(group);
            group = self.selector_group(self.current().start, metric, base.clone())?;
        }
        self.expect("}")?;
        if groups.is_empty() {
            return match binding.or(group.symbol) {
                Some(slot) => {
                    let empty = syntax::selector_counts(&group.expr) == Some((1, 1));
                    self.vm_selection(start, slot, (!empty).then_some(group.expr))
                }
                None => Ok(group.expr),
            };
        }
        groups.push(group);
        // VM substitutes a common metric once, after propagating its
        // name to alternatives that do not constrain __name__.
        if let Some(slot) = binding.or_else(|| groups.iter().find_map(|g| g.symbol)) {
            if binding.is_none()
                && groups
                    .iter()
                    .any(|g| (g.has_name_filter || g.shared) && g.symbol != Some(slot))
            {
                return self.selector_alternatives(start, &groups);
            }
            let alternatives: Vec<_> = groups.into_iter().map(|g| g.expr).collect();
            let filters = self.apply(start, "selector_or", "", "", &alternatives)?;
            return self.vm_selection(start, slot, Some(filters));
        }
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
            .filter(|first| names.all(|name| name == *first))
            // VM knows the common name only after substituting strings.
            .filter(|_| !groups.iter().any(|g| g.computed_name));
        let mut alternatives = Vec::with_capacity(groups.len());
        let symbolic = groups.iter().any(|g| g.symbol.is_some());
        let conditional = common.is_some()
            && groups
                .iter()
                .all(|g| !g.has_name_filter || g.symbol.is_some())
            && groups.iter().any(|g| g.shared && !g.has_name_filter);
        for group in groups {
            // No common binding exists. Restore exact name matchers that
            // were tentatively consumed as references while reading a branch.
            let literal = if group.symbol.is_some() {
                Some(group.exact_name.as_ref())
            } else {
                common.filter(|_| symbolic && !group.has_name_filter && !group.shared)
            };
            if let Some(name) = literal {
                alternatives.push(self.vm_alternative_name(
                    start,
                    group.expr.clone(),
                    name,
                    conditional,
                )?);
                continue;
            }
            alternatives.push(match common {
                Some(name) if !group.has_name_filter && !group.shared => {
                    self.literal_matcher(start, group.expr.clone(), "__name__", "=", name)?
                }
                _ => group.expr.clone(),
            });
        }
        self.apply(start, "selector_or", "", "", &alternatives)
    }

    fn vm_alternative_name(
        &mut self,
        start: usize,
        selector: Expr,
        name: &[u8],
        conditional: bool,
    ) -> Result<Expr> {
        // Only a decoded WITH identifier can become a symbolic alternative.
        let name = std::str::from_utf8(name)
            .map_err(|_| self.error(Error::Validation, "invalid symbolic metric name"))?;
        let value = self.apply(start, "string", name, "", &[])?;
        self.charge("__name__".len() + 4)?;
        let branch = syntax::alternative_name(&[selector, value], conditional)
            .map_err(|message| self.error(Error::Validation, message))?;
        self.checked_expr(start, self.tokens[self.index - 1].end, branch)
    }

    // PromQL quoted matcher names and values are Go strings. Neither
    // passes through the UTF-8 identifier rules for modifier labels.
    fn prom_matchers(&mut self, start: usize, mut selector: Expr) -> Result<Expr> {
        let tokens = self.tokens;
        loop {
            let Kind::Selector(base) = &selector.0.kind else {
                unreachable!()
            };
            let extended = self.options.build.syntax_features & super::names::FEATURE != 0;
            let (name, quoted): (&[u8], _) = match &tokens[self.index].value {
                Value::Word(s) if super::names::valid(s, false, extended) => (s.as_bytes(), false),
                Value::String(s) => (s.as_bytes(), true),
                Value::Bytes(s) => (s, true),
                _ => return Err(self.error(Error::Syntax, "expected a label name")),
            };
            self.index += 1;
            let (label, op, value): (&[u8], _, &[u8]) = if quoted && (self.is(",") || self.is("}"))
            {
                if !base.name.is_empty() {
                    return Err(self.error(Error::Syntax, "duplicate metric name"));
                }
                (b"__name__", "=", name)
            } else {
                if name == b"__name__" && !base.name.is_empty() {
                    return Err(self.error(Error::Validation, "metric name must not be set twice"));
                }
                let op = tokens[self.index].text();
                if !matches!(op, "=" | "!=" | "=~" | "!~") {
                    return Err(self.error(Error::Syntax, "expected a label matcher"));
                }
                self.index += 1;
                let value: &[u8] = match &tokens[self.index].value {
                    Value::String(s) => {
                        if matches!(op, "=~" | "!~") {
                            self.charge(s.len().saturating_mul(32))?;
                            super::regex::validate(s)
                                .map_err(|(kind, message)| self.error(kind, message))?;
                        }
                        s.as_bytes()
                    }
                    Value::Bytes(s) => s,
                    _ => return Err(self.error(Error::Syntax, "expected a quoted matcher value")),
                };
                self.index += 1;
                (name, op, value)
            };
            self.charge(label.len() + value.len() + 2)?;
            let token = &tokens[self.index - 1];
            let next = base.with_fields(label, op, value).map_err(|message| {
                ParseError::kind(Error::Validation, token.start, token.end, message)
            })?;
            selector = self.checked_expr(
                start,
                token.end,
                Expr::new(Kind::Selector(next), Type::Instant, None),
            )?;
            if !self.eat(",") || self.is("}") {
                self.expect("}")?;
                return Ok(selector);
            }
        }
    }

    fn selector_group<'a>(
        &mut self,
        start: usize,
        metric: &'a str,
        mut selector: Expr,
    ) -> Result<SelectorGroup<'a>> {
        let mut exact_name = Cow::Borrowed(metric.as_bytes());
        let mut has_name_filter = !metric.is_empty();
        let mut computed_name = false;
        let mut shared = false;
        let mut symbol = None;
        loop {
            let at = self.current().start;
            let quoted = matches!(
                self.current().value,
                Value::String(_) | Value::Bytes(_) | Value::QuotedIdent(_)
            );
            let label = self.label(false)?;
            let standalone = self.is(",") || self.is("}") || self.is("or");
            let binding = if standalone {
                self.vm_binding(&label)?
            } else {
                None
            };
            if let Some(slot) = binding {
                // Both {filters} and {"filters"} resolve the local name before
                // considering the quoted metric shorthand.
                let (Binding::Value {
                    reference,
                    filter_list: true,
                    ..
                }
                | Binding::Parameter(reference)) = &self.bindings[slot].1
                else {
                    return Err(ParseError::kind(
                        Error::Unsupported,
                        at,
                        self.tokens[self.index - 1].end,
                        "WITH filter requires a direct unnamed selector without alternatives or exact __name__",
                    ));
                };
                // VM expands a shared list before propagating a common name.
                // The list may gain a name matcher at a later call or edit.
                shared = true;
                let expr = syntax::filter_ref(&selector, reference)
                    .map_err(|message| self.error(Error::Validation, message))?;
                self.charge(label.len() + 1)?;
                selector = self.checked_expr(start, self.tokens[self.index - 1].end, expr)?;
            } else if quoted && standalone {
                // VM resolves quoted shorthand through its default WITH bindings first.
                if super::super::templates::default_template(&label) {
                    return Err(
                        self.error(Error::Validation, "built-in template requires arguments")
                    );
                }
                self.check_metric_name(&mut exact_name, label.as_bytes())?;
                has_name_filter = true;
                selector =
                    self.literal_matcher(start, selector, "__name__", "=", label.as_bytes())?;
            } else {
                let op = self.current().text().to_owned();
                if !matches!(op.as_str(), "=" | "!=" | "=~" | "!~") {
                    return Err(self.error(Error::Syntax, "expected a label matcher"));
                }
                self.index += 1;
                let concatenated =
                    matches!(self.current().value, Value::String(_) | Value::Bytes(_))
                        && self.tokens[self.index + 1].text() == "+";
                if concatenated || matches!(self.current().value, Value::Word(_)) {
                    has_name_filter |= label == "__name__";
                    if label == "__name__" && op == "=" {
                        // An empty exact name is valid before a nonempty one,
                        // but not after it. Keep a pending symbol ahead of
                        // any computed name whose value is not known yet.
                        if metric.is_empty() && symbol.take().is_some() {
                            selector =
                                self.vm_alternative_name(start, selector, &exact_name, false)?;
                        }
                        computed_name = true;
                    }
                    selector = self.matcher_expression(start, selector, &label, &op)?;
                } else if let Value::Bytes(value) = &self.current().value {
                    if label == "__name__" && op == "=" {
                        self.check_metric_name(&mut exact_name, value)?;
                    }
                    has_name_filter |= label == "__name__";
                    let value = value.clone();
                    self.index += 1;
                    selector = self.literal_matcher(start, selector, &label, &op, &value)?;
                } else if let Value::String(value) = &self.current().value {
                    let value = value.clone();
                    let mut symbolic = false;
                    if label == "__name__" {
                        has_name_filter = true;
                        if op == "=" {
                            self.check_metric_name(&mut exact_name, value.as_bytes())?;
                            if let Some(slot) = self.vm_value_slot(&value)? {
                                if metric.is_empty() && computed_name {
                                    selector = self.vm_alternative_name(
                                        start,
                                        selector,
                                        value.as_bytes(),
                                        false,
                                    )?;
                                } else {
                                    symbol = Some(slot);
                                }
                                symbolic = true;
                            }
                        }
                    }
                    if matches!(op.as_str(), "=~" | "!~") {
                        self.charge(value.len().saturating_mul(32))?;
                        super::regex::validate(&value)
                            .map_err(|(kind, message)| self.error(kind, message))?;
                    }
                    self.index += 1;
                    if !symbolic {
                        selector =
                            self.literal_matcher(start, selector, &label, &op, value.as_bytes())?;
                    }
                } else {
                    if let Value::QuotedIdent(error) = &self.current().value {
                        return Err(*error.clone());
                    }
                    return Err(self.error(Error::Syntax, "expected a quoted matcher value"));
                }
            }
            if !self.eat(",") || self.is("}") {
                break;
            }
        }
        Ok(SelectorGroup {
            expr: selector,
            exact_name,
            has_name_filter,
            computed_name,
            shared,
            symbol,
        })
    }

    // After a reference, literals are editable children too. Keep shorthand
    // and names inherited across alternatives under the same edit checks.
    fn literal_matcher(
        &mut self,
        start: usize,
        selector: Expr,
        label: &str,
        op: &str,
        value: &[u8],
    ) -> Result<Expr> {
        if let Kind::Selector(base) = &selector.0.kind {
            self.charge(label.len() + value.len() + 2)?;
            let end = self.tokens[self.index - 1].end;
            let next = base
                .with_value(label, op, value)
                .map_err(|message| ParseError::kind(Error::Validation, start, end, message))?;
            return self.checked_expr(
                start,
                end,
                Expr::new(Kind::Selector(next), Type::Instant, None),
            );
        }
        let literal = match std::str::from_utf8(value) {
            Ok(text) => self.apply(start, "string", text, "", &[])?,
            Err(_) => {
                self.charge(value.len() + 1)?;
                self.checked_expr(
                    start,
                    self.tokens[self.index - 1].end,
                    Expr::new(Kind::ByteString(value.into()), Type::String, None),
                )?
            }
        };
        self.checked_matcher(start, label, op, selector, literal)
    }

    // MetricsQL parseStringExpr accepts a flat sequence of literals and
    // identifiers. Keep the '+' nodes editable and the references shared.
    fn matcher_expression(
        &mut self,
        start: usize,
        selector: Expr,
        label: &str,
        op: &str,
    ) -> Result<Expr> {
        let regex = matches!(op, "=~" | "!~");
        if self.tokens[self.index + 1].text() != "+" {
            let value = self.matcher_reference(regex, None)?;
            return self.checked_matcher(start, label, op, selector, value);
        }
        let value = self.vm_string_expression(regex)?;
        self.checked_matcher(start, label, op, selector, value)
    }

    pub(super) fn vm_string_expression(&mut self, regex: bool) -> Result<Expr> {
        let at = self.current().start;
        let mut pattern = regex.then(Vec::new);
        let mut value = self.matcher_term(&mut pattern)?;
        while self.is("+") {
            // VM's parseStringExpr leaves unary + for the RHS if the next
            // token starts a call, selector or non-string operand.
            match self.tokens[self.index + 1].value {
                Value::String(_) | Value::Bytes(_) => {}
                Value::Word(_) | Value::Escaped(_)
                    if !matches!(self.tokens[self.index + 2].text(), "(" | "{") => {}
                _ => break,
            }
            self.index += 1;
            let rhs = self.matcher_term(&mut pattern)?;
            value = self.apply(at, "+", "", "", &[value, rhs])?;
        }
        if let Some(pattern) = pattern {
            // Fragments such as "[" and "ab]" are valid only together.
            super::regex::pattern_text(&pattern)
                .and_then(super::regex::validate)
                .map_err(|(kind, message)| {
                    ParseError::kind(kind, at, self.tokens[self.index - 1].end, message)
                })?;
        }
        Ok(value)
    }

    fn matcher_term(&mut self, pattern: &mut Option<Vec<u8>>) -> Result<Expr> {
        if let Value::Bytes(bytes) = &self.tokens[self.index].value {
            if let Some(pattern) = pattern {
                self.charge(bytes.len().saturating_mul(32))?;
                super::regex::append(pattern, bytes, &mut self.pattern_bytes)
                    .map_err(|(kind, message)| self.error(kind, message))?;
            }
            return self.byte_string(bytes.clone());
        }
        if let Value::String(value) = &self.current().value {
            let start = self.current().start;
            let value = value.clone();
            if let Some(pattern) = pattern {
                self.charge(value.len().saturating_mul(32))?;
                super::regex::append(pattern, value.as_bytes(), &mut self.pattern_bytes)
                    .map_err(|(kind, message)| self.error(kind, message))?;
            }
            self.index += 1;
            return self.apply(start, "string", &value, "", &[]);
        }
        self.matcher_reference(pattern.is_some(), Some(pattern))
    }

    // A literal can be forwarded through earlier declarations. Walk each
    // lexical prefix once so shadowing at the use site cannot retarget it.
    fn vm_pattern_source(&mut self, mut slot: usize) -> Result<usize> {
        use super::super::templates::{ReferenceKind, Template};
        while let Binding::Value { value, .. } = &self.bindings[slot].1 {
            let Kind::Template(Template::Reference(name, args, kind)) = &value.0.kind else {
                break;
            };
            if !args.is_empty() || *kind == ReferenceKind::DeferredCall {
                break;
            }
            let Some(earlier) = self.bindings[..slot]
                .iter()
                .rposition(|(key, _)| *key == name)
            else {
                break;
            };
            self.charge((slot - earlier).saturating_mul(name.len() + 1))?;
            slot = earlier;
        }
        Ok(slot)
    }

    fn matcher_reference(
        &mut self,
        regex: bool,
        pattern: Option<&mut Option<Vec<u8>>>,
    ) -> Result<Expr> {
        let Value::Word(name) = self.tokens[self.index].value else {
            return Err(self.error(Error::Syntax, "expected a quoted string or WITH name"));
        };
        let Some(slot) = self.vm_binding_as(name, Type::String)? else {
            return Err(self.error(Error::Validation, "unbound WITH string reference"));
        };
        let reference = match &self.bindings[slot].1 {
            Binding::Value { reference, .. } | Binding::Parameter(reference) => reference.clone(),
            Binding::UnresolvedParameter(_) | Binding::Function(_) => {
                return Err(self.error(Error::Unsupported, "function in a string expression"))
            }
        };
        if reference.0.ty != Type::String {
            return Err(self.error(
                Error::Validation,
                "expected a string binding in matcher value or join prefix",
            ));
        }
        if regex {
            let target = self.vm_pattern_source(slot)?;
            if matches!(self.bindings[target].1, Binding::Parameter(_))
                || matches!(&self.bindings[target].1, Binding::Value { value, .. }
                    if matches!(value.0.kind, Kind::Binary(_) | Kind::Template(super::super::templates::Template::With(..))))
            {
                // The final validation pass resolves calculated fragments and
                // arguments together, before checking the complete pattern.
                if let Some(pattern) = pattern {
                    *pattern = None;
                }
                self.matcher_references += 1;
                self.index += 1;
                return Ok(reference);
            }
            let binding = match &self.bindings[target].1 {
                Binding::Value { value, .. } => Some(value.clone()),
                _ => None,
            };
            let piece: &[u8] = match binding.as_ref().map(|expr| &expr.0.kind) {
                Some(Kind::String(s)) => s.as_bytes(),
                Some(Kind::ByteString(s)) => s,
                _ => {
                    return Err(self.error(
                        Error::Unsupported,
                        "regex matcher requires a literal WITH binding",
                    ))
                }
            };
            self.charge(piece.len().saturating_mul(32))?;
            match pattern.and_then(Option::as_mut) {
                Some(buffer) => super::regex::append(buffer, piece, &mut self.pattern_bytes),
                None => super::regex::pattern_text(piece).and_then(super::regex::validate),
            }
            .map_err(|(kind, message)| self.error(kind, message))?;
        }
        self.matcher_references += 1;
        self.index += 1;
        Ok(reference)
    }

    fn checked_matcher(
        &mut self,
        start: usize,
        label: &str,
        op: &str,
        selector: Expr,
        reference: Expr,
    ) -> Result<Expr> {
        self.charge(label.len() + op.len() + 3)?;
        let result = syntax::bound_matcher(label, op, &[selector, reference])
            .map_err(|message| self.error(Error::Validation, message))?;
        self.checked_expr(start, self.tokens[self.index - 1].end, result)
    }

    fn check_metric_name(&self, previous: &mut Cow<'_, [u8]>, value: &[u8]) -> Result<()> {
        super::super::selector::check_exact_name(previous, value)
            .map_err(|message| self.error(Error::Validation, message))?;
        if previous.is_empty() {
            *previous = Cow::Owned(value.to_owned());
        }
        Ok(())
    }
}
