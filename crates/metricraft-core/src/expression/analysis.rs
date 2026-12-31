//! Strict target compatibility followed by read-only checks on AST occurrences.
use super::{
    literals,
    parser::regex::Budget,
    render,
    syntax::Interval,
    templates::{referenced_selector, Scope, Template, TypeChecks},
    BuildOptions, Expr, Extra, Kind, Mode, ParseError, ParseErrorKind, ParseOptions, Validation,
};
use std::{borrow::Cow, fmt::Write, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The query or analysis failed for this dialect, configuration or budget.
    Error,
    /// A potential issue that depends on the data or execution context.
    Warning,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Location {
    /// Half-open UTF-8 byte offsets in the input query, never in rendered text.
    Source(Range<usize>),
    /// Original child indices as accepted by Expr::at_path. Empty means the root.
    Path(Vec<usize>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable machine-readable identifier. The human-readable reason may evolve.
    pub code: &'static str,
    pub severity: Severity,
    pub reason: Cow<'static, str>,
    pub location: Location,
}

fn error(
    code: &'static str,
    reason: impl Into<Cow<'static, str>>,
    location: Location,
) -> Vec<Diagnostic> {
    vec![Diagnostic {
        code,
        severity: Severity::Error,
        reason: reason.into(),
        location,
    }]
}

fn code(kind: ParseErrorKind) -> &'static str {
    match kind {
        ParseErrorKind::Syntax => "query.syntax",
        ParseErrorKind::Validation => "query.validation",
        ParseErrorKind::Dialect => "query.dialect",
        ParseErrorKind::Unsupported => "query.unsupported",
        ParseErrorKind::Limit => "query.limit",
    }
}

/// Diagnose saved text without executing it. A parse failure refers to the
/// original bytes. After parsing, findings refer to child paths in the AST.
pub fn diagnose_query(source: &str, mode: Mode, options: ParseOptions) -> Vec<Diagnostic> {
    match Expr::parse_tree(source, mode, options, Validation::Strict) {
        Ok((expr, budget)) => expr.diagnose_with_budget(mode, options.build, budget),
        Err(e) => vec![e.into()],
    }
}

impl From<ParseError> for Diagnostic {
    fn from(e: ParseError) -> Self {
        Self {
            code: code(e.kind),
            severity: Severity::Error,
            reason: e.message.into(),
            location: Location::Source(e.start..e.end),
        }
    }
}

/// Encode only the findings for ABI and WASM consumers. An empty path is
/// the root. A span always describes the original UTF-8 input.
pub fn diagnostics_json(findings: &[Diagnostic]) -> String {
    let mut out = String::from("[");
    for (i, finding) in findings.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(r#"{"code":"#);
        super::quote(finding.code, &mut out);
        out.push_str(r#","severity":"#);
        super::quote(
            match finding.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            },
            &mut out,
        );
        out.push_str(r#","reason":"#);
        super::quote(&finding.reason, &mut out);
        match &finding.location {
            Location::Source(span) => {
                write!(out, r#","span":[{},{}]"#, span.start, span.end).unwrap()
            }
            Location::Path(path) => {
                out.push_str(r#","path":["#);
                for (j, index) in path.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    write!(out, "{index}").unwrap();
                }
                out.push(']');
            }
        }
        out.push('}');
    }
    out.push(']');
    out
}

impl Expr {
    /// Return the first strict error, or warnings in source-tree order.
    /// A shared node is reported at each occurrence. No AST handles are copied.
    pub fn diagnose(&self, mode: Mode, options: BuildOptions) -> Vec<Diagnostic> {
        let budget = Budget::new(options.limits.max_output_bytes, usize::MAX);
        self.diagnose_with_budget(mode, options, budget)
    }

    fn diagnose_with_budget(
        &self,
        mode: Mode,
        options: BuildOptions,
        mut budget: Budget,
    ) -> Vec<Diagnostic> {
        if let Err(message) = render::checked_complexity(self, mode, options.limits) {
            return error("query.limit", message, Location::Path(vec![]));
        }
        let mut rejected = None;
        let mut has_broad_selector = false;
        let failure = render::emit_checked(
            self,
            mode,
            options,
            TypeChecks::new(Validation::Strict),
            |node, _| {
                has_broad_selector |= broad_selector(node);
                Ok(())
            },
            &mut budget,
            &mut rejected,
        )
        .err();
        match (failure, rejected) {
            (Some(message), Some((code, node))) => {
                self.findings(Some((node, code, message)), false)
            }
            (Some(message), None) => error(code(budget.kind), message, Location::Path(vec![])),
            (None, _) => self.findings(None, has_broad_selector),
        }
    }

    fn findings(
        &self,
        rejection: Option<(&Expr, &'static str, String)>,
        has_broad: bool,
    ) -> Vec<Diagnostic> {
        let mut result = Vec::new();
        let mut path = Vec::new();
        let mut parents = Vec::new();
        let mut scopes = Vec::new();
        let mut pending = vec![(self, 0, 0, false)];
        // A deep shared graph can have far more path elements than nodes.
        let mut remaining = 100_000usize;
        let mut lookups = ParseOptions::default().max_work;
        while let Some((node, depth, slot, fragment)) = pending.pop() {
            if depth > 1024 {
                if rejection.is_some() {
                    break;
                }
                return error(
                    "analysis.limit",
                    "AST path exceeds 1024 steps",
                    Location::Path(vec![]),
                );
            }
            if depth != 0 {
                path.truncate(depth - 1);
                path.push(slot);
            }
            parents.truncate(depth);
            // A WITH selector can be reused as a fragment and independently
            // as a vector. Report at the vector use, preserving its edit path.
            let target = match &node.0.kind {
                Kind::Template(Template::Reference(..)) if has_broad && !fragment => {
                    match selector_at_use(&parents, &path, &mut scopes, node, &mut lookups) {
                        Ok(value) => value.unwrap_or(node),
                        Err(reason) => {
                            return error("analysis.limit", reason, Location::Path(path))
                        }
                    }
                }
                _ => node,
            };
            parents.push(node);
            if let Some((bad, code, reason)) = &rejection {
                if std::ptr::eq(node, *bad) {
                    return error(code, reason.clone(), Location::Path(path));
                }
            } else if let Some((code, reason)) = warning(target, fragment) {
                let Some(left) = remaining.checked_sub(1 + path.len()) else {
                    return error(
                        "analysis.limit",
                        "Diagnostic paths exceed the work limit",
                        Location::Path(vec![]),
                    );
                };
                remaining = left;
                result.push(Diagnostic {
                    code,
                    severity: Severity::Warning,
                    reason: reason.into(),
                    location: Location::Path(path.clone()),
                });
            }
            pending.extend(
                node.child_refs().enumerate().rev().map(|(i, child)| {
                    (child, depth + 1, i, fragment || selector_fragment(node, i))
                }),
            );
        }
        if let Some((_, code, reason)) = rejection {
            return error(code, reason, Location::Path(vec![]));
        }
        result
    }
}

fn selector_at_use<'a>(
    parents: &[&'a Expr],
    path: &[usize],
    scopes: &mut Vec<Scope<'a>>,
    reference: &'a Expr,
    remaining: &mut usize,
) -> super::Result<Option<&'a Expr>> {
    let mut charge = |n: usize| {
        *remaining = remaining
            .checked_sub(n)
            .ok_or("WITH diagnostics exceed the work limit")?;
        Ok(())
    };
    charge(path.len())?;
    scopes.clear();
    for (&parent, &slot) in parents.iter().zip(path) {
        match &parent.0.kind {
            Kind::Template(Template::With(bindings, _)) => {
                scopes.push(Scope::Bindings(&bindings[..slot], None));
            }
            Kind::Template(Template::Definition(signature, _)) => {
                scopes.push(Scope::Parameters(signature, parent));
            }
            _ => {}
        }
    }
    referenced_selector(scopes, reference, broad_selector, selector_fragment, charge)
}

// Some operands describe filters on another vector. A bare selector in a
// WITH binding can also be just a matcher set until the binding is expanded.
fn selector_fragment(parent: &Expr, slot: usize) -> bool {
    match &parent.0.kind {
        Kind::Call(name, _) => name.eq_ignore_ascii_case("info") && slot == 1,
        Kind::Extra(Extra::Matcher(..) | Extra::FilterRef(..)) => true,
        // A bare x{} or an empty alternative still selects all of x.
        Kind::Extra(Extra::BoundSelector(_, filters)) => {
            slot != 0
                || !super::syntax::selector_counts(filters).is_some_and(|(_, empty)| empty > 0)
        }
        Kind::Template(Template::Reference(..)) => true,
        Kind::Template(Template::With(bindings, _)) => slot < bindings.len(),
        _ => false,
    }
}

fn broad_selector(node: &Expr) -> bool {
    let Kind::Selector(selector) = &node.0.kind else {
        return false;
    };
    selector.name.is_empty()
        && selector.matchers.as_ref().is_some_and(|matcher| {
            matcher.previous.is_none()
                && matcher.op == "=~"
                && matches!(matcher.value.as_ref(), b".+" | b".*")
        })
}

fn warning(node: &Expr, fragment: bool) -> Option<(&'static str, &'static str)> {
    match &node.0.kind {
        Kind::Call(name, args)
            if ["rate", "irate", "increase"]
                .iter()
                .any(|s| name.eq_ignore_ascii_case(s))
                && args.first().is_some_and(aggregated) =>
        {
            Some((
                "counter.aggregate_before_rate",
                "Aggregating counters first can hide resets. Apply the counter function before aggregation.",
            ))
        }
        Kind::Selector(_) if !fragment && broad_selector(node) => {
            Some((
                "cost.broad_selector",
                "A lone broad regex without a metric name may select many series. Check the series count.",
            ))
        }
        Kind::Subquery {
            window: Interval::Literal(window),
            step: Interval::Literal(step),
            ..
        } => {
            // Relative intervals depend on the evaluation step at execution time.
            let fixed = |value: &str| {
                let (seconds, steps) = literals::duration(value, false).ok()?;
                (steps == 0.0).then_some(seconds)
            };
            dense_subquery(fixed(window)?, fixed(step)?)
        }
        Kind::Extra(Extra::Subquery(_, window, Some(step), _)) => {
            dense_subquery(fixed_millis(window)?, fixed_millis(step)?)
        }
        _ => None,
    }
}

fn dense_subquery(window: f64, step: f64) -> Option<(&'static str, &'static str)> {
    // Allow a few ULPs for converting compound and millisecond durations.
    (window / step >= 10_000.0 * (1.0 - 4.0 * f64::EPSILON)).then_some((
        "cost.dense_subquery",
        "The explicit window spans at least 10,000 steps. Check the resolution and input series count.",
    ))
}

// PromQL rounds bare literals to nanoseconds in the parser. For arithmetic
// it truncates the final result to milliseconds (promql/durations.go).
// Keep fractional intermediate values and never infer a zero-length step.
fn fixed_millis(expr: &Expr) -> Option<f64> {
    let millis = match expr.0.kind {
        Kind::Number(n) => (n * 1e9).round() / 1e6,
        _ => fold_seconds(expr)? * 1000.0,
    };
    if millis > i64::MAX as f64 / 1e6 {
        return None;
    }
    let millis = millis.trunc();
    (millis > 0.0).then_some(millis)
}

// Strict validation already checked the duration grammar. Fold only these
// scalar operands in postorder, borrowing the AST and reusing builder math.
fn fold_seconds(expr: &Expr) -> Option<f64> {
    let mut pending = vec![(expr, false)];
    let mut values = Vec::new();
    while let Some((node, visited)) = pending.pop() {
        if visited || matches!(node.0.kind, Kind::Number(_)) {
            literals::finish_duration(node, false, &mut values).ok()?;
        } else {
            pending.push((node, true));
            pending.extend(node.child_refs().rev().map(|child| (child, false)));
        }
    }
    values.pop()?
}

// Follow only the transparent wrappers of the counter input. An aggregation deeper
// in another function or a sibling is not enough to infer the evaluation order.
fn aggregated(mut expr: &Expr) -> bool {
    loop {
        expr = match &expr.0.kind {
            Kind::Aggregate(..) => return true,
            Kind::Parenthesized(child)
            | Kind::Range(child, _)
            | Kind::Subquery { child, .. }
            | Kind::At(child, _)
            | Kind::Offset(child, _)
            | Kind::KeepNames(child)
            | Kind::Extra(
                Extra::Subquery(child, ..)
                | Extra::Range(child, ..)
                | Extra::BoundRange(child, _)
                | Extra::Offset(child, ..)
                | Extra::BoundOffset(child, _)
                | Extra::At(child, _)
                | Extra::Limit(child, _),
            ) => child,
            _ => return false,
        }
    }
}
