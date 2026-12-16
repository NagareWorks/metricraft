//! MetricsQL differences around the shared expression grammar.
//!
//! Keep unsupported syntax explicit until it has upstream semantic witnesses;
//! in particular, PromQL duration expressions must not be reused here.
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
    ) -> Result<Expr> {
        if self.eat("[") {
            if matches!(self.current().value, Value::Word(_))
                && self.tokens[self.index + 1].text() == "]"
            {
                expr = self.vm_bound_time(start, &expr, false)?;
                self.expect("]")?;
            } else {
                let window = if self.is(":") {
                    String::new()
                } else {
                    self.vm_duration(false)?
                };
                if self.eat(":") {
                    let step = if self.is("]") {
                        String::new()
                    } else {
                        self.vm_duration(false)?
                    };
                    self.expect("]")?;
                    // Substitution into a filtered WITH metric distinguishes
                    // up[5m:] from (up)[5m:]. Preserve a direct selector target.
                    let op =
                        if self.in_with && !grouped && super::super::syntax::direct_target(&expr) {
                            "selector_subquery"
                        } else {
                            "subquery"
                        };
                    expr = self.apply(start, op, &window, &step, &[expr])?;
                } else {
                    self.expect("]")?;
                    expr = self.apply(start, "range", &window, "", &[expr])?;
                }
            }
        }
        // One rollup tail: [window:step], optional @, offset, optional @.
        // Repetition or reordered brackets remain trailing syntax errors.
        if self.eat("@") {
            expr = self.vm_at(start, expr)?;
        }
        if self.eat("offset") {
            if matches!(self.current().value, Value::Word(_)) {
                expr = self.vm_bound_time(start, &expr, true)?;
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
            expr = self.vm_at(start, expr)?;
        }
        Ok(expr)
    }

    fn vm_bound_time(&mut self, start: usize, expr: &Expr, offset: bool) -> Result<Expr> {
        let token = &self.tokens[self.index];
        let Value::Word(name) = token.value else {
            unreachable!()
        };
        let Some(slot) = self.vm_value_slot(name)? else {
            return Err(self.error(Error::Validation, "unbound WITH duration"));
        };
        self.index += 1;
        self.charge(1 + name.len())?;
        let reference = self.vm_selection(token.start, slot, None)?;
        let bound =
            super::super::syntax::bound_time(expr, &reference, offset).map_err(|message| {
                ParseError::kind(Error::Validation, token.start, token.end, message)
            })?;
        self.checked_expr(start, token.end, bound)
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
        if text.bytes().any(|c| c.is_ascii_uppercase()) || text.contains('_') {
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

    fn vm_at(&mut self, start: usize, expr: Expr) -> Result<Expr> {
        let value = if self.is("start") || self.is("end") {
            let value = self.current().text().to_ascii_lowercase();
            if let Value::Word(name) = self.tokens[self.index].value {
                self.vm_check_call(name, &value)?;
            }
            self.index += 1;
            self.expect("(")?;
            self.expect(")")?;
            value
        } else {
            if self.is("(") || matches!(self.current().value, Value::Word(_)) {
                return Err(self.error(
                    Error::Unsupported,
                    "MetricsQL computed @ timestamps are not implemented yet",
                ));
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
            value.to_string()
        };
        self.apply(start, "at", &value, "", &[expr])
    }
}
