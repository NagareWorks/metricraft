//! Strict target compatibility followed by read-only checks on AST occurrences.
use super::{
    literals,
    parser::regex::Budget,
    render,
    syntax::Interval,
    templates::{visit_reference, Scope, Template, TypeChecks},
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
        let mut candidates = Candidates::default();
        let mut has_aggregate = false;
        let failure = render::emit_checked(
            self,
            mode,
            options,
            TypeChecks::new(Validation::Strict),
            |node, _| {
                if mode == Mode::MetricsQl {
                    candidates.selector |= broad_selector(node);
                    candidates.counter |= counter_call(node);
                    has_aggregate |= matches!(node.0.kind, Kind::Aggregate(..));
                }
                Ok(())
            },
            &mut budget,
            &mut rejected,
        )
        .err();
        candidates.counter &= has_aggregate;
        match (failure, rejected) {
            (Some(message), Some((code, node))) => {
                self.findings(Some((node, code, message)), Candidates::default())
            }
            (Some(message), None) => error(code(budget.kind), message, Location::Path(vec![])),
            (None, _) => self.findings(None, candidates),
        }
    }

    fn findings(
        &self,
        rejection: Option<(&Expr, &'static str, String)>,
        candidates: Candidates,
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
            let warnings = if let Some((bad, code, reason)) = &rejection {
                if std::ptr::eq(node, *bad) {
                    return error(code, reason.clone(), Location::Path(path));
                }
                [None, None]
            } else if !fragment
                && (candidates.selector || candidates.counter)
                && matches!(node.0.kind, Kind::Template(Template::Reference(..)))
            {
                // A binding may be unused or appear in several different contexts.
                // Only the reference in the original tree has the caller's edit path.
                match warnings_at_use(&parents, &path, &mut scopes, node, candidates, &mut lookups)
                {
                    Ok(found) => found,
                    Err(reason) => return error("analysis.limit", reason, Location::Path(path)),
                }
            } else {
                [warning(node, fragment), None]
            };
            parents.push(node);
            for (code, reason) in warnings.into_iter().flatten() {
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

#[derive(Clone, Copy, Default)]
struct Candidates {
    selector: bool,
    counter: bool,
}

fn warnings_at_use<'a>(
    parents: &[&'a Expr],
    path: &[usize],
    scopes: &mut Vec<Scope<'a>>,
    reference: &'a Expr,
    candidates: Candidates,
    remaining: &mut usize,
) -> super::Result<[Option<Warning>; 2]> {
    let mut charge = |n: usize| {
        *remaining = remaining
            .checked_sub(n)
            .ok_or("WITH diagnostics exceed the work limit")?;
        Ok(())
    };
    charge(path.len())?;
    scopes.clear();
    let mut input = false;
    for (&parent, &slot) in parents.iter().zip(path) {
        input = counter_input(parent, slot, input);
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
    let mut found = [None, None];
    visit_reference(
        scopes,
        reference,
        input,
        |node, input| {
            if input && matches!(node.0.kind, Kind::Aggregate(..)) {
                found[0] = Some(COUNTER);
            }
            if candidates.selector && broad_selector(node) {
                found[1] = Some(BROAD);
            }
            (!candidates.counter || found[0].is_some())
                && (!candidates.selector || found[1].is_some())
        },
        |node, slot, input| {
            (!selector_fragment(node, slot)).then(|| counter_input(node, slot, input))
        },
        charge,
    )?;
    Ok(found)
}

// Some operands describe filters on another vector. A bare selector in a
// WITH binding can also be just a matcher set until the binding is expanded.
fn selector_fragment(parent: &Expr, slot: usize) -> bool {
    match &parent.0.kind {
        Kind::Call(name, _) => name.eq_ignore_ascii_case("info") && slot == 1,
        Kind::Extra(Extra::Matcher(..) | Extra::FilterRef(..)) => true,
        Kind::Extra(Extra::BoundSelector(_, filters)) => slot != 0 || !unfiltered(filters),
        Kind::Template(Template::Reference(..)) => true,
        Kind::Template(Template::With(bindings, _)) => slot < bindings.len(),
        _ => false,
    }
}

// A bare x{} or an empty alternative still selects all of x.
fn unfiltered(filters: &Expr) -> bool {
    super::syntax::selector_counts(filters).is_some_and(|(_, empty)| empty > 0)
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

type Warning = (&'static str, &'static str);
const COUNTER: Warning = (
    "counter.aggregate_before_rate",
    "Aggregating counters first can hide resets. Apply the counter function before aggregation.",
);
const BROAD: Warning = (
    "cost.broad_selector",
    "A lone broad regex without a metric name may select many series. Check the series count.",
);

fn counter_call(node: &Expr) -> bool {
    matches!(&node.0.kind, Kind::Call(name, _) if ["rate", "irate", "increase"]
        .iter().any(|s| name.eq_ignore_ascii_case(s)))
}

fn counter_input(node: &Expr, slot: usize, inherited: bool) -> bool {
    if let Kind::Template(Template::With(bindings, _)) = &node.0.kind {
        return inherited && slot == bindings.len();
    }
    slot == 0 && (counter_call(node) || inherited && transparent_input(node).is_some())
}

fn warning(node: &Expr, fragment: bool) -> Option<Warning> {
    match &node.0.kind {
        Kind::Call(_, args)
            if !fragment && counter_call(node) && args.first().is_some_and(aggregated) =>
        {
            Some(COUNTER)
        }
        Kind::Selector(_) if !fragment && broad_selector(node) => Some(BROAD),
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
            // Allow a few ULPs for converting compound and millisecond durations.
            let steps = fixed(window)? / fixed(step)?;
            (steps >= 10_000.0 * (1.0 - 4.0 * f64::EPSILON)).then_some((
                "cost.dense_subquery",
                "The explicit window spans at least 10,000 steps. Check the resolution and input series count.",
            ))
        }
        _ => None,
    }
}

// Follow only the transparent wrappers of the counter input. An aggregation deeper
// in another function or a sibling is not enough to infer the evaluation order.
fn aggregated(mut expr: &Expr) -> bool {
    while let Some(child) = transparent_input(expr) {
        expr = child;
    }
    matches!(expr.0.kind, Kind::Aggregate(..))
}

fn transparent_input(expr: &Expr) -> Option<&Expr> {
    match &expr.0.kind {
        Kind::Extra(Extra::BoundSelector(child, filters)) if unfiltered(filters) => Some(child),
        Kind::Template(Template::With(_, child))
        | Kind::Parenthesized(child)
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
        ) => Some(child),
        _ => None,
    }
}
