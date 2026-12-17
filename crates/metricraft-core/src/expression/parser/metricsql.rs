//! MetricsQL differences around the shared expression grammar.
//!
//! Keep unsupported syntax explicit until it has upstream semantic witnesses;
//! in particular, PromQL duration expressions must not be reused here.
use super::super::{syntax::Interval, Type};
use super::{Expr, ParseError, ParseErrorKind as Error, Parser, Result, Value};

// Keep the whole token. VM evaluates step multiples at query time and
// propagates a minus to subsequent components (1h-5m30s = 54m30s).
pub(in super::super) fn vm_duration_literal(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if super::lexer::vm_duration_end(text.as_bytes(), 0).is_ok_and(|end| end == text.len()) {
        return true;
    }
    // Bare seconds use decimal spelling, even when a scalar would be octal.
    !text.starts_with(['+', '-'])
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || b"._eE+-".contains(&b))
        && super::numbers::number(text).is_ok_and(f64::is_finite)
}

// A trailing m can also be a multiplier (.5m, 1_000m).
pub(super) fn vm_duration_token(text: &str) -> bool {
    text.as_bytes().last().is_some_and(u8::is_ascii_alphabetic)
        && super::lexer::vm_duration_end(text.as_bytes(), 0).is_ok_and(|end| end == text.len())
}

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
            // The numeric scanner accepts size multipliers before an exponent,
            // never a duration unit after an exponent or a separator.
            let magnitude = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let unit = &text.as_bytes()[magnitude.len()..];
            let size = !unit.is_empty()
                && super::lexer::vm_multiplier_len(unit) == unit.len()
                && !magnitude.contains(['e', 'E'])
                && super::numbers::number(magnitude).is_ok();
            if !size && !vm_duration_literal(text) {
                return Err(ParseError::new(
                    start,
                    start + text.len(),
                    "invalid MetricsQL number",
                ));
            }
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
                        "separate a signed step from the colon",
                    ));
                }
                self.expect("]")?;
                let direct = self.in_with && !grouped && super::super::syntax::direct_target(&expr);
                self.charge(2 + window.as_str().len() + step.as_str().len())?;
                let end = self.tokens[self.index - 1].end;
                let value = super::super::syntax::subquery(&expr, window, step, direct, self.mode)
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
                let duration = self.vm_duration()?;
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
        self.vm_duration().map(Interval::Literal)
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
    pub(super) fn vm_duration_scalar(&mut self, start: usize, text: String) -> Result<Expr> {
        let end = self.tokens[self.index - 1].end;
        self.charge(1 + text.len())?;
        let literal = Expr::new(
            super::super::Kind::Extra(super::super::Extra::Duration(text)),
            super::super::Type::Scalar,
            Some(super::Mode::MetricsQl),
        );
        self.checked_expr(start, end, literal)
    }

    fn vm_duration(&mut self) -> Result<String> {
        let Value::Number(text) = &self.current().value else {
            return Err(self.error(
                Error::Unsupported,
                "expected a literal MetricsQL duration; computed windows are not supported",
            ));
        };
        let text = (*text).to_owned();
        // An attached step is lexed as part of the colon identifier before
        // VM reads its value, so 1e1_0 is legal only in this position.
        let attached = self.index > 0
            && self.tokens[self.index - 1].text() == ":"
            && self.tokens[self.index - 1].end == self.current().start;
        if !vm_duration_literal(&text)
            || !attached
                && text
                    .split_once(['e', 'E'])
                    .is_some_and(|(_, exp)| exp.contains('_'))
        {
            return Err(self.error(Error::Syntax, "invalid MetricsQL duration"));
        }
        self.index += 1;
        Ok(text)
    }

    // A direct timestamp can also be an empty call or selector. Nonempty
    // matchers require a series, including after a unary plus.
    pub(super) fn vm_direct_timestamp(&mut self) -> Result<bool> {
        let mut left = self.index.saturating_sub(1);
        let mut right = self.index;
        if self.is("(") || self.is("{") {
            let closer = if self.is("(") { ")" } else { "}" };
            if self.tokens[right + 1].text() != closer {
                return Ok(false);
            }
            right += 2;
        }
        while left > 0 && matches!(self.tokens[left - 1].text(), "(" | "+") {
            self.charge(1)?;
            // Unary plus disappears when rendering. A suffix consumed by
            // that plus makes the reference an inner operand instead.
            if self.tokens[left - 1].text() == "+" {
                let next = self.tokens[right].text();
                if matches!(next, "@" | "[") || next.eq_ignore_ascii_case("offset") {
                    return Ok(false);
                }
                left -= 1;
                continue;
            }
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
        // Keep plain timestamps as metadata, including a single sign. A
        // signed operand with a suffix needs an editable inner expression.
        let signed = self.is("+") || self.is("-");
        let index = self.index + usize::from(signed);
        let token = &self.tokens[index];
        if (matches!(token.value, Value::Number(text) if !vm_duration_token(text))
            || token.text().eq_ignore_ascii_case("inf")
            || token.text().eq_ignore_ascii_case("nan"))
            && (!signed
                || !matches!(self.tokens[index + 1].text(), "@" | "[")
                    && !self.tokens[index + 1].text().eq_ignore_ascii_case("offset"))
        {
            let value = self.signed_number()?;
            return self.apply(start, "at", &value.to_string(), "", &[expr]);
        }
        if depth + 1 >= self.options.max_depth {
            return Err(self.error(Error::Limit, "parse depth limit exceeded"));
        }
        let timestamp = if signed {
            let sign = self.current().start;
            let negative = self.is("-");
            self.index += 1;
            // VM reads a full single expression after a sign, including
            // its own rollup, but even exponentiation stays outside the @.
            let operand = self.expression(i8::MAX, depth + 1)?;
            if negative {
                self.apply(sign, "negate", "", "", &[operand])?
            } else {
                operand
            }
        } else {
            self.atom(depth + 1)?
        };
        self.apply(start, "at_expr", "", "", &[expr, timestamp])
    }
}
