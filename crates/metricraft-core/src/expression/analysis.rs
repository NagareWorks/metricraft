//! Strict target compatibility followed by read-only checks on AST occurrences.
use super::{
    literals,
    parser::regex::Budget,
    render,
    syntax::Interval,
    templates::{visit_reference, Scope, Template, TypeChecks},
    BuildOptions, Expr, Extra, Kind, Mode, ParseError, ParseErrorKind, ParseOptions, Validation,
};
use std::{borrow::Cow, collections::HashMap, fmt::Write, ops::Range, sync::Arc};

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
                    if !candidates.selector {
                        candidates.selector = has_broad_selector(node);
                    }
                    candidates.counter |= counter_call(node);
                    candidates.subquery |= matches!(
                        node.0.kind,
                        Kind::Subquery { .. } | Kind::Extra(Extra::Subquery(..))
                    );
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
        let mut scratch = ReferenceScratch::default();
        let mut pending = vec![(self, 0, 0, Context::default())];
        // A deep shared graph can have far more path elements than nodes.
        let mut remaining = 100_000usize;
        let mut lookups = ParseOptions::default().max_work;
        while let Some((node, depth, slot, context)) = pending.pop() {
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
                [None; 3]
            } else if (candidates.selector || candidates.counter || candidates.subquery)
                && matches!(node.0.kind, Kind::Template(Template::Reference(..)))
            {
                // A binding may be unused or appear in several different contexts.
                // Only the reference in the original tree has the caller's edit path.
                match warnings_at_use(
                    &parents,
                    &path,
                    &mut scratch,
                    node,
                    context,
                    candidates,
                    &mut lookups,
                ) {
                    Ok(found) => found,
                    Err(reason) => return error("analysis.limit", reason, Location::Path(path)),
                }
            } else {
                [warning(node, context), None, None]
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
                node.child_refs()
                    .enumerate()
                    .rev()
                    .filter_map(|(i, child)| {
                        // Validation errors can point inside an unused definition.
                        let next = if rejection.is_some() {
                            context
                        } else {
                            descend(node, i, context)?
                        };
                        Some((child, depth + 1, i, next))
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
    subquery: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Context {
    counter_input: bool,
    filtered: bool,
}

#[derive(Default)]
struct ReferenceScratch<'a> {
    scopes: Vec<Scope<'a>>,
    // Subquery density depends only on the node, including a negative result.
    // The input AST owns every node for this entire diagnostic pass.
    subqueries: HashMap<*const super::Node, Option<Warning>>,
}

fn warnings_at_use<'a>(
    parents: &[&'a Expr],
    path: &[usize],
    scratch: &mut ReferenceScratch<'a>,
    reference: &'a Expr,
    context: Context,
    candidates: Candidates,
    remaining: &mut usize,
) -> super::Result<[Option<Warning>; 3]> {
    let mut charge = |n: usize| {
        *remaining = remaining
            .checked_sub(n)
            .ok_or("WITH diagnostics exceed the work limit")?;
        Ok(())
    };
    charge(path.len())?;
    let ReferenceScratch { scopes, subqueries } = scratch;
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
    let mut found = [None; 3];
    visit_reference(
        scopes,
        reference,
        context,
        |node, ctx| {
            if ctx.counter_input && matches!(node.0.kind, Kind::Aggregate(..)) {
                found[0] = Some(COUNTER);
            }
            if candidates.selector && !ctx.filtered && broad_selector(node) {
                found[1] = Some(BROAD);
            }
            if candidates.subquery
                && found[2].is_none()
                && matches!(
                    node.0.kind,
                    Kind::Subquery { .. } | Kind::Extra(Extra::Subquery(..))
                )
            {
                found[2] = *subqueries
                    .entry(Arc::as_ptr(&node.0))
                    .or_insert_with(|| subquery_warning(node));
            }
            (!candidates.counter || found[0].is_some())
                && (!candidates.selector || found[1].is_some())
                && (!candidates.subquery || found[2].is_some())
        },
        descend,
        charge,
    )?;
    Ok(found)
}

// A WITH definition or argument only contributes through a resolved use.
// A filter narrows the base selector but not an independent @ timestamp.
fn descend(parent: &Expr, slot: usize, ctx: Context) -> Option<Context> {
    match &parent.0.kind {
        Kind::Template(Template::With(bindings, _)) => {
            return (slot == bindings.len()).then_some(ctx)
        }
        Kind::Template(Template::Reference(..))
        | Kind::Extra(Extra::Matcher(..) | Extra::FilterRef(..)) => return None,
        Kind::Call(name, _) if slot == 1 && name.eq_ignore_ascii_case("info") => return None,
        Kind::Extra(Extra::Selectors(..)) => return Some(ctx),
        Kind::Extra(Extra::BoundSelector(_, filters)) => {
            let filtered = !unfiltered(filters);
            return (slot == 0).then_some(Context {
                counter_input: ctx.counter_input && !filtered,
                filtered: ctx.filtered || filtered,
            });
        }
        _ => {}
    }
    Some(Context {
        counter_input: slot == 0
            && (counter_call(parent) || ctx.counter_input && transparent_input(parent).is_some()),
        filtered: slot == 0 && ctx.filtered,
    })
}

// A bare x{} or an empty alternative still selects all of x.
fn unfiltered(filters: &Expr) -> bool {
    super::syntax::selector_counts(filters).is_some_and(|(_, empty)| empty > 0)
}

// Selector alternatives render together. Inspect the actual branches once
// before enabling reference expansion, including nested groups from builders.
fn has_broad_selector(node: &Expr) -> bool {
    let Kind::Extra(Extra::Selectors(branches, ..)) = &node.0.kind else {
        return broad_selector(node);
    };
    let mut pending = vec![branches];
    while let Some(group) = pending.pop() {
        for branch in group {
            if let Kind::Extra(Extra::Selectors(nested, ..)) = &branch.0.kind {
                pending.push(nested);
            } else if broad_selector(branch) {
                return true;
            }
        }
    }
    false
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

fn warning(node: &Expr, ctx: Context) -> Option<Warning> {
    match &node.0.kind {
        Kind::Call(_, args) if counter_call(node) && args.first().is_some_and(aggregated) => {
            Some(COUNTER)
        }
        Kind::Selector(_) if !ctx.filtered && broad_selector(node) => Some(BROAD),
        _ => subquery_warning(node),
    }
}

fn subquery_warning(node: &Expr) -> Option<Warning> {
    match &node.0.kind {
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
