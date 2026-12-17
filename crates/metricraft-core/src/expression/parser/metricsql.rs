//! MetricsQL differences around the shared expression grammar.
//!
//! Keep unsupported syntax explicit until it has upstream semantic witnesses;
//! in particular, PromQL duration expressions must not be reused here.
use super::super::{syntax::Interval, Type};
use super::{Expr, ParseError, ParseErrorKind as Error, Parser, Result, Value};

impl Parser<'_> {
    pub(super) fn vm_rollup_start(&self) -> bool {
        self.is("[") || self.is("offset") || self.is("@")
    }

    pub(super) fn vm_number(&self, start: usize, text: &str) -> Result<f64> {
        // Decimal/octal numbers share the upstream base-0-then-float behavior.
        // Scalar durations have their own parser. Size multipliers are separate.
        if text
            .bytes()
            .any(|c| c.is_ascii_alphabetic() && c != b'e' && c != b'E')
            && !text.eq_ignore_ascii_case("inf")
            && !text.eq_ignore_ascii_case("nan")
        {
            return Err(ParseError::kind(
                Error::Unsupported,
                start,
                start + text.len(),
                "unsupported MetricsQL numeric suffix",
            ));
        }
        if text
            .split_once(['e', 'E'])
            .is_some_and(|(_, exponent)| exponent.contains('_'))
        {
            return Err(ParseError::new(
                start,
                start + text.len(),
                "numeric separators are not allowed in MetricsQL exponents",
            ));
        }
        let value = super::numbers::number(text)
            .map_err(|message| ParseError::new(start, start + text.len(), message))?;
        // Upstream selects base-0 only when the *original* second byte is a
        // digit. 0_10 is decimal ten; 010 and 01_0 are octal eight.
        if text.starts_with("0_") {
            return text.replace('_', "").parse::<f64>().map_err(|_| {
                ParseError::new(start, start + text.len(), "invalid decimal literal")
            });
        }
        Ok(value)
    }

    pub(super) fn vm_postfix(
        &mut self,
        start: usize,
        mut expr: Expr,
        grouped: bool,
        depth: usize,
    ) -> Result<Expr> {
        if self.eat("[") {
            let window = self.vm_interval(":")?;
            if self.eat(":") {
                let adjacent = self.tokens[self.index - 1].end == self.current().start;
                let step = self.vm_interval("]")?;
                if adjacent && step.needs_vm_separator() {
                    let token = &self.tokens[self.index - 1];
                    return Err(ParseError::new(
                        token.start,
                        token.end,
                        "separate a signed exponent step from the colon",
                    ));
                }
                self.expect("]")?;
                let direct = self.in_with && !grouped && super::super::syntax::direct_target(&expr);
                self.charge(2 + window.as_str().len() + step.as_str().len())?;
                let end = self.tokens[self.index - 1].end;
                let value = super::super::syntax::subquery(&expr, window, step, direct)
                    .map_err(|message| ParseError::kind(Error::Validation, start, end, message))?;
                expr = self.checked_expr(start, end, value)?;
            } else {
                self.expect("]")?;
                expr = match window {
                    Interval::Literal(s) => self.apply(start, "range", &s, "", &[expr])?,
                    Interval::Binding(reference) => {
                        self.vm_bound_time(start, &expr, &reference, false)?
                    }
                };
            }
        }
        // One rollup tail: [window:step], optional @, offset, optional @.
        // Repetition or reordered brackets remain trailing syntax errors.
        if self.eat("@") {
            expr = self.vm_at(start, expr, depth)?;
        }
        if self.eat("offset") {
            if matches!(self.current().value, Value::Word(_)) {
                let reference = self.vm_duration_name()?;
                expr = self.vm_bound_time(start, &expr, &reference, true)?;
            } else {
                let negative = self.eat("-");
                let duration = self.vm_duration(true)?;
                let duration = if negative {
                    format!("-{duration}")
                } else {
                    duration
                };
                expr = self.apply(start, "offset", &duration, "", &[expr])?;
            }
        }
        if self.eat("@") {
            expr = self.vm_at(start, expr, depth)?;
        }
        Ok(expr)
    }

    fn vm_interval(&mut self, end: &str) -> Result<Interval> {
        if self.is(end) {
            return Ok(Interval::Literal(String::new()));
        }
        if matches!(self.current().value, Value::Word(_)) {
            return self.vm_duration_name().map(Interval::Binding);
        }
        self.vm_duration(false).map(Interval::Literal)
    }

    fn vm_duration_name(&mut self) -> Result<Expr> {
        let token = &self.tokens[self.index];
        let Value::Word(name) = token.value else {
            unreachable!()
        };
        let Some(slot) = self.vm_value_slot_as(name, Type::Scalar)? else {
            return Err(self.error(Error::Validation, "unbound WITH duration"));
        };
        self.index += 1;
        self.charge(1 + name.len())?;
        self.vm_selection(token.start, slot, None)
    }

    fn vm_bound_time(
        &mut self,
        start: usize,
        expr: &Expr,
        reference: &Expr,
        offset: bool,
    ) -> Result<Expr> {
        let end = self.tokens[self.index - 1].end;
        let bound = super::super::syntax::bound_time(expr, reference, offset)
            .map_err(|message| ParseError::kind(Error::Validation, start, end, message))?;
        self.checked_expr(start, end, bound)
    }

    // Step multiples depend on the evaluation interval. Never substitute a
    // fixed number of seconds or a PromQL duration expression for them.
    pub(super) fn vm_duration_scalar(&mut self, start: usize) -> Result<Expr> {
        let text = self.vm_duration(true)?;
        let end = self.tokens[self.index - 1].end;
        self.charge(1 + text.len())?;
        let literal = Expr::new(
            super::super::Kind::Extra(super::super::Extra::Duration(text)),
            super::super::Type::Scalar,
            Some(super::Mode::MetricsQl),
        );
        self.checked_expr(start, end, literal)
    }

    fn vm_duration(&mut self, zero: bool) -> Result<String> {
        let Value::Number(text) = &self.current().value else {
            return Err(self.error(
                Error::Unsupported,
                "expected a literal MetricsQL duration; computed windows are not supported",
            ));
        };
        let text = (*text).to_owned();
        // Lowercase fractional/step durations can remain literal metadata. The
        // backend retains responsibility for millisecond truncation and steps.
        // Uppercase M means a numeric multiplier, so never lowercase blindly.
        if text.bytes().any(|c| c.is_ascii_uppercase() && c != b'E') || text.contains('_') {
            return Err(self.error(
                Error::Unsupported,
                "uppercase or separated MetricsQL durations are not implemented yet",
            ));
        }
        // The unitless number `.5` is valid, but each unit-bearing duration
        // component needs an integer part: `.5m` and `1h.5m` are not VM tokens.
        if text.parse::<f64>().is_err()
            && text
                .bytes()
                .enumerate()
                .any(|(i, c)| c == b'.' && (i == 0 || !text.as_bytes()[i - 1].is_ascii_digit()))
        {
            return Err(self.error(
                Error::Syntax,
                "MetricsQL duration components require a digit before the decimal point",
            ));
        }
        super::super::literals::duration(&text, zero)
            .map_err(|message| self.error(Error::Validation, message))?;
        self.index += 1;
        Ok(text)
    }

    // Called after resolving a consumed name. Accept @ t, @ t() and
    // whole groups around either, but never one side of @ (t + 1).
    pub(super) fn vm_direct_timestamp(&mut self) -> Result<bool> {
        let mut left = self.index.saturating_sub(1);
        let mut right = self.index;
        if self.is("(") {
            if self.tokens[right + 1].text() != ")" {
                return Ok(false);
            }
            right += 2;
        }
        while left > 0 && self.tokens[left - 1].text() == "(" {
            self.charge(1)?;
            // A trailing comma still denotes a single-item group.
            if self.tokens[right].text() == "," {
                right += 1;
            }
            if self.tokens[right].text() != ")" {
                return Ok(false);
            }
            left -= 1;
            right += 1;
        }
        Ok(left > 0 && self.tokens[left - 1].text() == "@")
    }

    fn vm_at(&mut self, start: usize, expr: Expr, depth: usize) -> Result<Expr> {
        // VM parses one operand without a rollup suffix. A following offset
        // belongs to the target, and arithmetic needs explicit parentheses.
        if let Value::Word(name) = self.tokens[self.index].value {
            if (self.is("start") || self.is("end"))
                && self.tokens[self.index + 1].text() == "("
                && self.vm_binding_as(name, Type::Scalar)?.is_none()
            {
                self.index += 2;
                self.expect(")")?;
                if self.is("keep_metric_names") {
                    return Err(self.error(Error::Unsupported, "keep_metric_names on a clock call"));
                }
                return self.apply(start, "at", name, "", &[expr]);
            }
        }
        if self.is("(") || matches!(self.current().value, Value::Word(_) | Value::Escaped(_)) {
            if depth + 1 >= self.options.max_depth {
                return Err(self.error(Error::Limit, "parse depth limit exceeded"));
            }
            let timestamp = self.atom(depth + 1)?;
            return self.apply(start, "at_expr", "", "", &[expr, timestamp]);
        }
        let signed = self.is("+") || self.is("-");
        let value = self.signed_number()?;
        if signed && self.vm_rollup_start() {
            // In VM a sign consumes a full single expression, including
            // its rollup tail. That tail belongs inside the @ expression.
            return Err(self.error(
                Error::Unsupported,
                "rollups inside signed MetricsQL @ timestamps are not implemented yet",
            ));
        }
        self.apply(start, "at", &value.to_string(), "", &[expr])
    }
}
