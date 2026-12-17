//! Precedence, function calls, aggregations and vector matching.
use super::super::{
    aggregation, render::exposed_addition, syntax, templates::Template, Kind, Type,
};
use super::{Expr, Mode, ParseErrorKind as Error, Parser, Result, Value};

// VM binds a grouped suffix before stripping parentheses. The finished
// node alone cannot distinguish (-x) from ((-x)).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TopLevel {
    Primary,
    Negation,
    Binary,
}

pub(super) enum Arguments {
    Ordinary,
    Info,
    Template,
}

// VM substitutes a parameter before removing parentheses. Grouping can
// prevent its use as a duration or as the target of additional selectors.
fn substitution_group(value: &Expr) -> bool {
    use syntax::Extra;
    syntax::direct_target(value)
        || matches!(value.0.kind, Kind::Template(_)) && value.0.ty != Type::String
        || matches!(
            value.0.kind,
            Kind::Number(_)
                | Kind::At(..)
                | Kind::Offset(..)
                | Kind::Range(..)
                | Kind::Subquery { .. }
                | Kind::Extra(
                    Extra::Duration(_)
                        | Extra::TemplateNumber(..)
                        | Extra::BoundRange(..)
                        | Extra::At(..)
                        | Extra::BoundOffset(..)
                )
        )
}

impl Parser<'_> {
    fn vm_shadowed_aggregate(
        &mut self,
        slot: usize,
        start: usize,
        keyword: &str,
        depth: usize,
    ) -> Result<Expr> {
        // VM parses grouping and limits, then substitutes a
        // same-named template before applying either modifier.
        let prefix = self.vm_shadowed_grouping()?;
        if !self.is("(") {
            return Err(self.error(Error::Syntax, "expected an aggregate argument list"));
        }
        let Some(expr) = self.vm_template_at(slot, start, keyword, depth)? else {
            return Err(self.error(
                Error::Validation,
                "invalid argument count for WITH aggregate",
            ));
        };
        let grouping = if prefix.is_none() {
            self.vm_shadowed_grouping()?
        } else {
            prefix
        };
        let limit = self.vm_limit()?.map(|(_, n)| n);
        if grouping.is_none() && limit.is_none() {
            return Ok(expr);
        }
        use super::super::templates::{AggregateModifiers, ReferenceKind};
        let Kind::Template(Template::Reference(name, args, kind)) = &expr.0.kind else {
            unreachable!()
        };
        let metadata = AggregateModifiers {
            grouping,
            limit,
            called: kind.is_call(),
        };
        let modified = ReferenceKind::Aggregate(std::sync::Arc::new(metadata)).reference(
            name,
            args.clone(),
            expr.0.ty,
        );
        self.checked_expr(start, self.tokens[self.index - 1].end, modified)
    }

    pub(super) fn expression(&mut self, minimum: i8, depth: usize) -> Result<Expr> {
        self.expression_tail(minimum, depth, None)
            .map(|(expr, _)| expr)
    }

    fn expression_tail(
        &mut self,
        minimum: i8,
        depth: usize,
        mut parent_keep: Option<&mut bool>,
    ) -> Result<(Expr, TopLevel)> {
        if depth >= self.options.max_depth {
            return Err(self.error(Error::Limit, "parse depth limit exceeded"));
        }
        let start = self.current().start;
        let mut top = TopLevel::Primary;
        let mut left = if self.is("with") && self.tokens[self.index + 1].text() == "(" {
            if self.mode != Mode::MetricsQl {
                return Err(self.error(Error::Dialect, "WITH requires MetricsQL"));
            }
            // The body consumes a full expression, including its own rollup tail.
            let outer = std::mem::replace(&mut self.in_with, true);
            let result = self.vm_with(start, depth);
            self.in_with = outer;
            result?
        } else {
            // Unary plus disappears in VM, but a second rollup after the
            // operand still starts its own layer, as with explicit grouping.
            let grouped = self.is("(") || self.mode == Mode::MetricsQl && self.is("+");
            let atom = if self.is("-") || self.is("+") {
                let (signed, form) =
                    self.signed_operand(minimum, depth, parent_keep.as_deref_mut())?;
                top = form;
                signed
            } else {
                self.atom(depth)?
            };
            self.postfix(start, atom, grouped, depth)?
        };
        // VM reads the modifier immediately after the right operand, before
        // precedence balancing. In a + b keep_metric_names * c it belongs
        // to the addition, even though the right subtree grows to b * c.
        if let Some(keep) = parent_keep {
            if !*keep && self.mode == Mode::MetricsQl {
                *keep = self.eat("keep_metric_names");
                if *keep && self.vm_rollup_start() {
                    return Err(
                        self.error(Error::Syntax, "group the binary operation before a rollup")
                    );
                }
            }
        }
        loop {
            let op = self.current().text().to_ascii_lowercase();
            let power = match op.as_str() {
                "default" if self.mode == Mode::MetricsQl => -1,
                "if" | "ifnot" if self.mode == Mode::MetricsQl => 0,
                "or" => 1,
                "and" | "unless" => 2,
                "==" | "!=" | ">" | "<" | ">=" | "<=" => 3,
                "</" | ">/" => 3,
                "+" | "-" => 4,
                "*" | "/" | "%" | "atan2" => 5,
                "^" => 6,
                _ => break,
            };
            if power < minimum {
                break;
            }
            top = TopLevel::Binary;
            self.index += 1;
            let modifiers = self.modifiers(&op)?;
            let mut keep_names = false;
            let (right, _) = self.expression_tail(
                if op == "^" { power } else { power + 1 },
                depth + 1,
                Some(&mut keep_names),
            )?;
            // Prometheus discards empty vector matching (including its grouping)
            // when either operand is scalar. Fill modifiers still require vectors.
            let ignore_matching = self.mode == Mode::PromQl
                && (left.0.ty == Type::Scalar || right.0.ty == Type::Scalar)
                && modifiers.iter().any(|(name, args)| {
                    matches!(name.as_str(), "on" | "ignoring") && args.is_empty()
                });
            left = self.apply(start, &op, "", "", &[left, right])?;
            for (name, mut args) in modifiers {
                if ignore_matching
                    && matches!(
                        name.as_str(),
                        "on" | "ignoring" | "group_left" | "group_right"
                    )
                {
                    continue;
                }
                args.insert(0, left);
                left = self.apply(start, &name, "", "", &args)?;
            }
            if keep_names {
                left = self.keep_operation(start, left, false)?;
            }
        }
        Ok((left, top))
    }

    fn keep_operation(&mut self, start: usize, mut value: Expr, grouped: bool) -> Result<Expr> {
        if value.0.ty == Type::String {
            // Outside WITH, ordinary string groups have already been elided.
            // Keep the + visible as an operator rather than one raw literal.
            if !self.in_with {
                if let Kind::Binary(binary) = &value.0.kind {
                    if !binary.modified() && !matches!(binary.rhs.0.kind, Kind::Parenthesized(_)) {
                        let rhs = self.apply(
                            start,
                            "parenthesize",
                            "",
                            "",
                            std::slice::from_ref(&binary.rhs),
                        )?;
                        value = self.apply(start, "+", "", "", &[binary.lhs.clone(), rhs])?;
                    }
                }
            }
            if grouped {
                value = self.apply(start, "parenthesize", "", "", &[value])?;
            }
        }
        self.apply(start, "keep_metric_names", "", "", &[value])
    }

    fn signed_operand(
        &mut self,
        minimum: i8,
        depth: usize,
        parent_keep: Option<&mut bool>,
    ) -> Result<(Expr, TopLevel)> {
        let start = self.current().start;
        let negative = self.is("-");
        self.index += 1;
        // MetricsQL lowers unary minus to zero subtraction before balancing
        // operators. Respect the enclosing RHS precedence as well.
        let power = if self.mode == Mode::MetricsQl {
            minimum.max(5)
        } else {
            6
        };
        let (value, top) = self.expression_tail(power, depth + 1, parent_keep)?;
        if self.mode == Mode::MetricsQl
            && top == TopLevel::Binary
            && (self.vm_rollup_start() || self.is("keep_metric_names"))
        {
            // Balancing a unary minus may consume following arithmetic,
            // but a leftover postfix belongs to its original RHS. It must
            // not attach to the entire newly negated product.
            return Err(self.error(Error::Syntax, "unexpected suffix after a binary operand"));
        }
        if !negative && self.mode == Mode::MetricsQl {
            // Upstream removes unary plus before balancing binary nodes.
            return Ok((value, top));
        }
        let signed = self.apply(
            start,
            if negative { "negate" } else { "positive" },
            "",
            "",
            &[value],
        )?;
        Ok((signed, TopLevel::Negation))
    }

    pub(super) fn byte_string(&mut self, bytes: std::sync::Arc<[u8]>) -> Result<Expr> {
        let token = &self.tokens[self.index];
        self.charge(bytes.len().saturating_add(1))?;
        self.index += 1;
        self.checked_expr(
            token.start,
            token.end,
            Expr::new(Kind::ByteString(bytes), Type::String, None),
        )
    }

    pub(super) fn atom(&mut self, depth: usize) -> Result<Expr> {
        let start = self.current().start;
        if self.is("{") {
            return self.selector(start, "");
        }
        if self.is("(") {
            let template_group = self.template_group == Some(self.index);
            let value = if self.mode == Mode::MetricsQl {
                let context = if template_group {
                    Arguments::Template
                } else {
                    Arguments::Ordinary
                };
                let (mut items, top) = self.argument_list(depth, context)?;
                if items.len() != 1 {
                    let op = if !items.is_empty() && items.iter().all(|v| v.0.ty == Type::String) {
                        "tuple"
                    } else {
                        "series_tuple"
                    };
                    return self.apply(start, op, "", "", &items);
                }
                let item = items.pop().unwrap();
                // VM lowers unary minus to 0 - operand at this level. Extra
                // parentheses can redirect the suffix to an outer operator.
                let operation = top == TopLevel::Binary
                    || top == TopLevel::Negation && matches!(item.0.kind, Kind::Unary(..));
                if operation
                    && self.eat("keep_metric_names")
                    && !matches!(item.0.kind, Kind::KeepNames(_))
                {
                    return self.keep_operation(start, item, true);
                }
                item
            } else {
                self.index += 1;
                let inner = self.expression(-1, depth + 1)?;
                self.expect(")")?;
                inner
            };
            // VM permits a single parenthesized name in a modifier but
            // rejects nested groups and grouped items within a name list.
            if template_group
                && (self.is(")") || self.is(",") || self.is("["))
                && (substitution_group(&value)
                    || matches!(value.0.kind, Kind::Tuple(_) | Kind::Parenthesized(_)))
            {
                return self.apply(start, "parenthesize", "", "", &[value]);
            }
            // VM substitutes strings before stripping parentheses. Preserve
            // groups inside WITH until the actual use site is known.
            // Keep an inner operation grouped when the next group can
            // take a suffix. A second group then protects that suffix
            // from binding to the inner operation instead of the outer one.
            let closing = self.is(")") || self.is(",") && self.tokens[self.index + 1].text() == ")";
            let shield = self.is("keep_metric_names")
                && (matches!(value.0.kind, Kind::Template(Template::With(..)))
                    || exposed_addition(&value)
                    || matches!(&value.0.kind, Kind::Parenthesized(child) if exposed_addition(child)));
            if value.0.ty == Type::String
                && (self.in_with || closing && exposed_addition(&value) || shield)
            {
                return self.apply(start, "parenthesize", "", "", &[value]);
            }
            return Ok(value);
        }
        match &self.current().value {
            Value::QuotedIdent(error) => Err(*error.clone()),
            Value::String(_) | Value::Bytes(_) if self.mode == Mode::MetricsQl => {
                self.vm_string_expression(false)
            }
            Value::Bytes(bytes) => self.byte_string(bytes.clone()),
            Value::String(value) => {
                let value = value.clone();
                self.index += 1;
                self.apply(start, "string", &value, "", &[])
            }
            Value::VmInterval(_) => {
                self.index += 1;
                self.vm_duration_scalar(start, "1i".into())
            }
            Value::Number(value)
                if self.mode == Mode::MetricsQl && super::metricsql::vm_duration_token(value) =>
            {
                let text = super::metricsql::vm_duration_text(value);
                self.index += 1;
                self.vm_duration_scalar(start, text)
            }
            Value::Number(value) => {
                let value = (*value).to_owned();
                self.index += 1;
                self.number(start, &value)
            }
            token @ (Value::Word(_) | Value::Escaped(_)) => {
                let (name, escaped) = match token {
                    Value::Word(word) => ((*word).to_owned(), false),
                    Value::Escaped(name) => (name.clone(), true),
                    _ => unreachable!(),
                };
                self.index += 1;
                if escaped && !self.is("(") {
                    if let Some(reference) = self.vm_reference(start, &name)? {
                        return Ok(reference);
                    }
                    return self.selector(start, &name);
                }
                let keyword = name.to_ascii_lowercase();
                if !escaped && matches!(keyword.as_str(), "inf" | "nan") {
                    return self.apply(start, "number", &keyword, "", &[]);
                }
                if self.mode == Mode::PromQl
                    && matches!(
                        keyword.as_str(),
                        "bool" | "on" | "ignoring" | "group_left" | "group_right" | "atan2"
                    )
                {
                    return Err(super::ParseError::kind(
                        Error::Syntax,
                        start,
                        start + name.len(),
                        "keyword cannot be an unquoted metric name",
                    ));
                }
                // In VM, limit_ratio is an ordinary case-sensitive template name.
                let aggregate = !escaped
                    && aggregation::is_name(&keyword)
                    && (self.mode == Mode::PromQl || keyword != "limit_ratio");
                let call = self.is("(") || aggregate && (self.is("by") || self.is("without"));
                if call && !self.bindings.is_empty() {
                    // VM normalizes unescaped aggregate names before lookup.
                    // A matching template takes precedence over a builtin.
                    if aggregate {
                        if let Some(slot) = self.vm_binding(&keyword)? {
                            return self.vm_shadowed_aggregate(slot, start, &keyword, depth);
                        }
                    } else if let Some(expr) = self.vm_template_call(start, &name, depth)? {
                        return Ok(expr);
                    }
                }
                if aggregate && call {
                    let grouping = self.grouping()?;
                    let args = self.arguments(depth, Arguments::Ordinary)?;
                    let expr = if self.mode == Mode::MetricsQl && args.is_empty() {
                        // VM accepts empty aggregates at parse time. Execution
                        // can still reject them. Keep the builder's own arity checks.
                        self.charge(1 + keyword.len())?;
                        let empty = Expr::new(
                            Kind::Aggregate(keyword, Vec::new(), None, false),
                            Type::Instant,
                            Some(Mode::MetricsQl),
                        );
                        self.checked_expr(start, self.tokens[self.index - 1].end, empty)?
                    } else {
                        self.apply(start, &keyword, "", "", &args)?
                    };
                    let after = self.grouping()?;
                    if grouping.is_some() && after.is_some() {
                        return Err(self.error(Error::Syntax, "duplicate aggregation grouping"));
                    }
                    let expr = if let Some((op, mut args)) = grouping.or(after) {
                        args.insert(0, expr);
                        self.apply(start, &op, "", "", &args)?
                    } else {
                        expr
                    };
                    let Some((end, limit)) = self.vm_limit()? else {
                        return Ok(expr);
                    };
                    let limited = syntax::aggregate_limit(&expr, limit)
                        .map_err(|message| self.error(Error::Validation, message))?;
                    return self.checked_expr(start, end, limited);
                }
                if self.mode == Mode::MetricsQl
                    && aggregate
                    && matches!(self.current().value, Value::Word(_))
                    && !self.is("offset")
                {
                    // VM reads an aggregate name followed by an identifier as
                    // an aggregation, even when that identifier is `or`/`and`.
                    return Err(self.error(Error::Syntax, "expected an aggregation modifier"));
                }
                if self.is("(") {
                    let mut args = self.arguments(
                        depth,
                        if self.mode == Mode::PromQl && name == "info" {
                            Arguments::Info
                        } else {
                            Arguments::Ordinary
                        },
                    )?;
                    if self.mode == Mode::PromQl && name == "histogram_quantiles" && args.len() >= 2
                    {
                        let vector = args.remove(0);
                        args.push(vector);
                        return self.apply(start, "histogram_quantiles_auto", "", "", &args);
                    }
                    // VM looks up default WITH templates by exact name.
                    // Normalizing ALIAS to alias would turn an unknown call
                    // into a successful substitution and discard its suffix.
                    let vm = self.mode == Mode::MetricsQl;
                    let wrong_case = vm
                        && name != keyword
                        && super::super::templates::default_template(&keyword);
                    let call = if self.in_declaration
                        && (wrong_case || !super::super::functions::known(&keyword))
                    {
                        // VM checks unknown functions after substitution. Keep a
                        // structured call, and require its declaration to be unused.
                        self.charge(1 + name.len() + args.len())?;
                        let deferred = super::super::templates::ReferenceKind::DeferredCall
                            .reference(&name, args, Type::Instant);
                        self.checked_expr(start, self.tokens[self.index - 1].end, deferred)?
                    } else {
                        if wrong_case {
                            return Err(super::ParseError::kind(
                                Error::Validation,
                                start,
                                self.tokens[self.index - 1].end,
                                "unknown MetricsQL template",
                            ));
                        }
                        // VM resolves ordinary calls by exact name, including
                        // calls expanded again under a later WITH binding.
                        let function = if vm && !self.in_with && !super::super::clock_name(&name) {
                            &keyword
                        } else {
                            &name
                        };
                        self.apply(start, "call", function, "", &args)?
                    };
                    if vm && self.eat("keep_metric_names") {
                        return self.apply(start, "keep_metric_names", "", "", &[call]);
                    }
                    return Ok(call);
                }
                if let Some(reference) = self.vm_reference(start, &name)? {
                    return Ok(reference);
                }
                if !super::names::valid(
                    &name,
                    true,
                    self.mode == Mode::MetricsQl
                        || self.options.build.syntax_features & super::names::FEATURE != 0,
                ) {
                    return Err(super::ParseError::kind(
                        Error::Syntax,
                        start,
                        start + name.len(),
                        "invalid unquoted metric name",
                    ));
                }
                self.selector(start, &name)
            }
            _ => Err(self.error(Error::Syntax, "expected an expression")),
        }
    }

    pub(super) fn number(&mut self, start: usize, text: &str) -> Result<Expr> {
        if self.mode == Mode::MetricsQl {
            let value = self.vm_number(start, text)?;
            let normalized = value.to_string();
            // A whole WITH argument may become a duration after forwarding.
            // VM uses the original token for seconds: 010 is 8 as a scalar
            // but 10 seconds as a window. Keep only noncanonical spellings.
            if self.template_group == Some(self.index - 1)
                && (self.is(")") || self.is(","))
                && normalized != text
                && value.is_finite()
            {
                self.charge(1 + text.len())?;
                let literal = Expr::new(
                    Kind::Extra(syntax::Extra::TemplateNumber(text.to_owned(), value)),
                    Type::Scalar,
                    Some(Mode::MetricsQl),
                );
                return self.checked_expr(start, start + text.len(), literal);
            }
            return self.apply(start, "number", &normalized, "", &[]);
        }
        let value = super::numbers::number(text)
            .map_err(|message| super::ParseError::new(start, start + text.len(), message))?;
        self.apply(start, "number", &value.to_string(), "", &[])
    }

    // VM substitutes values before stripping parentheses, including
    // when a leading unary plus precedes a grouped selector.
    pub(super) fn grouped_template_value(&self, first: usize, value: &Expr) -> bool {
        substitution_group(value)
            && self.tokens[first..self.index]
                .iter()
                .find(|t| t.text() != "+")
                .is_some_and(|t| t.text() == "(")
    }

    // Preserve a group only when it occupies a complete argument, binding
    // or list item, or directly precedes its range. A grouped range source
    // cannot serve as the base of a filtered metric in VM.
    pub(super) fn template_argument(&mut self, depth: usize) -> Result<Expr> {
        self.template_argument_tail(depth).map(|(value, _)| value)
    }

    fn template_argument_tail(&mut self, depth: usize) -> Result<(Expr, TopLevel)> {
        let mut first = self.index;
        while self.tokens[first].text() == "+" {
            first += 1;
        }
        let outer = self.template_group.replace(first);
        let value = self.expression_tail(-1, depth, None)?;
        self.template_group = outer;
        Ok(value)
    }

    pub(super) fn arguments(&mut self, depth: usize, context: Arguments) -> Result<Vec<Expr>> {
        self.argument_list(depth, context).map(|(args, _)| args)
    }

    fn argument_list(&mut self, depth: usize, context: Arguments) -> Result<(Vec<Expr>, TopLevel)> {
        self.expect("(")?;
        let mut args = Vec::new();
        let mut top;
        if self.eat(")") {
            return Ok((args, TopLevel::Primary));
        }
        loop {
            let start = self.current().start;
            let first = self.index;
            let value;
            (value, top) = if matches!(context, Arguments::Template) {
                self.template_argument_tail(depth + 1)?
            } else {
                self.expression_tail(-1, depth + 1, None)?
            };
            let preserve_group = matches!(context, Arguments::Info)
                && args.len() == 1
                && self.tokens[first].text() == "(";
            args.push(if preserve_group {
                self.apply(start, "parenthesize", "", "", &[value])?
            } else {
                value
            });
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
            if self.is(")") {
                if self.mode == Mode::MetricsQl {
                    self.index += 1;
                    break;
                }
                return Err(self.error(Error::Syntax, "trailing comma in function arguments"));
            }
        }
        Ok((args, top))
    }

    // VM uses strconv.Atoi on a decimal token, including leading zeroes.
    fn vm_limit(&mut self) -> Result<Option<(usize, i64)>> {
        if self.mode != Mode::MetricsQl || !self.eat("limit") {
            return Ok(None);
        }
        let token = self.current();
        let limit = token
            .text()
            .parse::<i64>()
            .map_err(|_| self.error(Error::Syntax, "expected a decimal integer after limit"))?;
        let end = token.end;
        self.charge(token.text().len() + 1)?;
        self.index += 1;
        Ok(Some((end, limit)))
    }

    fn grouping(&mut self) -> Result<Option<(String, Vec<Expr>)>> {
        if self.is("by") || self.is("without") {
            let op = self.current().text().to_ascii_lowercase();
            self.index += 1;
            Ok(Some((op, self.labels()?)))
        } else {
            Ok(None)
        }
    }

    fn modifiers(&mut self, operator: &str) -> Result<Vec<(String, Vec<Expr>)>> {
        let mut result = Vec::new();
        if self.eat("bool") {
            result.push(("bool".into(), vec![]));
        }
        if self.is("on") || self.is("ignoring") {
            let op = self.current().text().to_ascii_lowercase();
            self.index += 1;
            result.push((op, self.labels()?));
            if self.is("group_left") || self.is("group_right") {
                let mut op = self.current().text().to_ascii_lowercase();
                self.index += 1;
                let args = if self.mode == Mode::MetricsQl
                    && self.is("(")
                    && self.tokens[self.index + 1].text() == "*"
                {
                    self.index += 2;
                    self.expect(")")?;
                    op.push_str("_all");
                    vec![]
                } else if self.is("(") {
                    self.labels()?
                } else {
                    vec![]
                };
                result.push((op, args));
                if self.mode == Mode::MetricsQl && self.eat("prefix") {
                    let value = self.vm_string_expression(false)?;
                    result.push(("join_prefix".into(), vec![value]));
                }
            }
        }
        if self.mode == Mode::MetricsQl
            && matches!(
                operator,
                "and" | "or" | "unless" | "default" | "if" | "ifnot"
            )
            && (self.is("fill") || self.is("fill_left") || self.is("fill_right"))
        {
            // VM reserves these after set operators even without `(`. A
            // parenthesized metric operand remains unambiguous and legal.
            return Err(self.error(Error::Syntax, "fill modifiers cannot follow set operators"));
        }
        // Resolve VM overrides before touching the binary node. Rebuilding
        // it per token would rescan all matching labels for each fill.
        let (mut left, mut right) = (None, None);
        while (self.is("fill") || self.is("fill_left") || self.is("fill_right"))
            && self
                .tokens
                .get(self.index + 1)
                .is_some_and(|t| t.text() == "(")
        {
            let op = self.current().text().to_ascii_lowercase();
            self.index += 1;
            self.expect("(")?;
            let start = self.current().start;
            if self.mode == Mode::MetricsQl && self.is("+") {
                return Err(self.error(Error::Syntax, "unexpected plus in MetricsQL fill value"));
            }
            let value = self.signed_number()?;
            self.expect(")")?;
            let number = self.apply(start, "number", &value.to_string(), "", &[])?;
            if self.mode == Mode::PromQl {
                // The PromQL constructor rejects duplicate sides.
                result.push((op, vec![number]));
            } else {
                match op.as_str() {
                    "fill_left" => left = Some(number),
                    "fill_right" => right = Some(number),
                    _ => (left, right) = (Some(number.clone()), Some(number)),
                }
            }
        }
        match (left, right) {
            (Some(l), Some(r)) if l.shares_node(&r) => result.push(("fill".into(), vec![l])),
            (left, right) => {
                for (op, value) in [("fill_left", left), ("fill_right", right)] {
                    if let Some(value) = value {
                        result.push((op.into(), vec![value]));
                    }
                }
            }
        }
        Ok(result)
    }
}
