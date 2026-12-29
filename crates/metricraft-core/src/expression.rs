//! Immutable PromQL/MetricsQL expressions. No transport, handles or Python state.
use std::{
    fmt::{self, Write},
    sync::Arc,
};
mod aggregation;
mod analysis;
mod diagnostics;
mod editing;
mod functions;
mod literals;
mod operators;
mod parser;
mod plan;
mod render;
mod search;
mod selector;
mod syntax;
mod templates;
pub use analysis::{diagnose_query, diagnostics_json, Diagnostic, Location, Severity};
pub(crate) use diagnostics::Json;
pub use parser::{ParseError, ParseErrorKind, ParseOptions};
pub use plan::Step;
pub use render::{BuildLimits, BuildOptions, Complexity};
pub use search::{Filter, Search};
use selector::Selector;
use syntax::Extra;

const VM_INTERVALS: [&str; 2] = ["$__interval", "$__rate_interval"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    PromQl,
    MetricsQl,
}
// Source operations keep editable VM syntax without granting permission
// to build it. The choice belongs to each operation, never to an Expr.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Validation {
    #[default]
    Strict,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Type {
    Scalar,
    String,
    Instant,
    Range,
    Tuple,
}

impl Type {
    // VM evaluates strings as NaN series and lists as unions. Only
    // parsing and rebuilding VM operations opt into these conversions.
    fn series_input(self, parsed: Option<Mode>) -> bool {
        matches!(self, Self::Scalar | Self::Instant | Self::Range)
            || matches!(self, Self::String | Self::Tuple) && parsed == Some(Mode::MetricsQl)
    }
}

#[derive(Clone)]
pub struct Expr(Arc<Node>);
#[derive(Debug)]
struct Node {
    kind: Kind,
    ty: Type,
    required_mode: Option<Mode>,
    complexity: Complexity,
    vm_output_bytes: usize,
}
#[derive(Debug)]
enum Kind {
    Selector(Selector),
    Number(f64),
    String(String),
    ByteString(Arc<[u8]>),
    Tuple(Vec<Expr>),
    Extra(Extra),
    Template(templates::Template),
    Range(Expr, String),
    Call(String, Vec<Expr>),
    Aggregate(String, Vec<Expr>, Option<Vec<ModifierLabel>>, bool),
    Binary(Binary),
    Unary(String, Expr),
    Parenthesized(Expr),
    KeepNames(Expr),
    Subquery {
        child: Expr,
        window: syntax::Interval,
        step: syntax::Interval,
        direct: bool,
    },
    Offset(Expr, String),
    At(Expr, String),
}

#[derive(Clone, Debug)]
struct Binary {
    strings: render::StringEdges,
    op: String,
    lhs: Expr,
    rhs: Expr,
    return_bool: bool,
    matching: Option<Arc<(String, Vec<ModifierLabel>)>>,
    grouping: Option<Arc<(String, Vec<ModifierLabel>)>>,
    extra: Option<Arc<BinaryExtra>>,
}
#[derive(Clone, Debug, Default)]
struct BinaryExtra {
    copy_all: bool,
    prefix: Option<JoinPrefix>,
    fill_left: Option<f64>,
    fill_right: Option<f64>,
    vm_fill_both: bool,
}

impl BinaryExtra {
    fn fills(&self) -> [(&'static str, Option<f64>); 2] {
        if self.vm_fill_both {
            [("fill", self.fill_left), ("fill_right", None)]
        } else {
            [
                ("fill_left", self.fill_left),
                ("fill_right", self.fill_right),
            ]
        }
    }
}

// The existing group_*_all API keeps literal metadata. Parsed prefixes
// retain the expression so symbols and concatenation stay editable.
#[derive(Clone, Debug)]
enum JoinPrefix {
    Literal(String),
    Expression(Expr),
}

impl Binary {
    fn prefix_expr(&self) -> Option<&Expr> {
        match self.extra.as_ref()?.prefix.as_ref()? {
            JoinPrefix::Expression(expr) => Some(expr),
            JoinPrefix::Literal(_) => None,
        }
    }
}

fn comparison(op: &str) -> bool {
    matches!(op, "==" | "!=" | ">" | "<" | ">=" | "<=")
}
fn set_operator(op: &str) -> bool {
    matches!(op, "and" | "or" | "unless")
}

// Like literal labels, parameters are modifier metadata. Retain the
// reference handle so rebuilding an operand never turns it into a literal.
#[derive(Clone, Debug)]
enum ModifierLabel {
    Literal(String),
    Parameter(Expr),
}

impl ModifierLabel {
    fn as_str(&self) -> &str {
        match self {
            Self::Literal(name) => name,
            Self::Parameter(reference) => syntax::selector_reference(reference).unwrap(),
        }
    }
    fn overlaps(&self, other: &Self) -> bool {
        // VM expands symbolic labels at the call site. The same name
        // can stand for an empty list on both sides of the join.
        matches!((self,other),(Self::Literal(a),Self::Literal(b)) if a==b)
    }
    fn expr(&self) -> Result<Expr> {
        match self {
            Self::Literal(name) => Expr::apply("string", name, "", &[]),
            Self::Parameter(reference) => Ok(reference.clone()),
        }
    }
}

fn labels(args: &[Expr], parsed: Option<Mode>) -> Result<Vec<ModifierLabel>> {
    let mut result: Vec<ModifierLabel> = Vec::new();
    for arg in args {
        let label = match &arg.0.kind {
            Kind::String(s) => ModifierLabel::Literal(s.clone()),
            _ if syntax::selector_reference(arg).is_some() => ModifierLabel::Parameter(arg.clone()),
            _ => return Err("expected a label or WITH label parameter".into()),
        };
        let name = label.as_str();
        if name.is_empty()
            || parsed.is_none() && !valid_name(name)
            || parsed.is_none() && result.iter().any(|v| v.as_str() == name)
        {
            return Err("invalid or duplicate label".into());
        }
        result.push(label);
    }
    Ok(result)
}
type Result<T> = std::result::Result<T, String>;

fn valid_name(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(char::is_control)
}

fn clock_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("start") || name.eq_ignore_ascii_case("end")
}

fn identifier(s: &str, metric: bool) -> bool {
    // Keep modifier-looking metric names as __name__ matchers. Both dialects
    // recognize keywords without regard to case; VM also reads `prefix` after
    // a join modifier. Quoting the name works in every expression position.
    if metric
        && [
            "bool",
            "on",
            "ignoring",
            "group_left",
            "group_right",
            "prefix",
            "fill",
            "fill_left",
            "fill_right",
            "with",
            "inf",
            "nan",
        ]
        .iter()
        .chain(aggregation::NAMES)
        .any(|word| s.eq_ignore_ascii_case(word))
    {
        return false;
    }
    let mut chars = s.chars();
    let start = |c: char| c.is_ascii_alphabetic() || c == '_' || (metric && c == ':');
    chars.next().is_some_and(start) && chars.all(|c| start(c) || c.is_ascii_digit())
}
fn classic_duration(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut previous = 8;
    let mut positive = false;
    while i < bytes.len() {
        let begin = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            positive |= bytes[i] != b'0';
            i += 1;
        }
        if begin == i || i == bytes.len() {
            return false;
        }
        let rank = match bytes[i] {
            b'y' => 7,
            b'w' => 6,
            b'd' => 5,
            b'h' => 4,
            b'm' if bytes.get(i + 1) == Some(&b's') => {
                i += 1;
                1
            }
            b'm' => 3,
            b's' => 2,
            _ => return false,
        };
        if rank >= previous {
            return false;
        }
        previous = rank;
        i += 1;
    }
    positive
}
pub(crate) fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || c == '\u{fffd}' => {
                write!(out, "\\u{:04x}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn quote_len(s: &str) -> usize {
    s.chars().fold(2usize, |n, c| {
        n.saturating_add(match c {
            '"' | '\\' | '\n' | '\r' | '\t' => 2,
            c if c.is_control() || c == '\u{fffd}' => 6,
            c => c.len_utf8(),
        })
    })
}
impl Expr {
    // Built-ins inspect literal arguments after grouping. Keep the original
    // nodes on the tree for template substitution and shared edits.
    fn ungrouped(&self) -> &Self {
        let mut value = self;
        while let Kind::Parenthesized(child) = &value.0.kind {
            value = child;
        }
        value
    }

    // Tuple-valued references are checked at their own lexical bindings.
    // Strip only transparent wrappers here, never expand another reference.
    fn singleton_tuple(&self) -> Option<&Self> {
        let mut item = self;
        while let Kind::Parenthesized(inner)
        | Kind::Template(
            templates::Template::With(_, inner) | templates::Template::Definition(_, inner),
        ) = &item.0.kind
        {
            item = inner;
        }
        matches!(&item.0.kind, Kind::Tuple(items) if items.len() == 1).then_some(item)
    }

    fn new(kind: Kind, ty: Type, required_mode: Option<Mode>) -> Self {
        let (complexity, vm_output_bytes) = render::complexity(&kind);
        Self(Arc::new(Node {
            complexity,
            vm_output_bytes,
            kind,
            ty,
            required_mode,
        }))
    }
    /// Construct a catalog aggregation without exposing the general operation dispatcher.
    pub fn aggregate(name: &str, args: &[Expr]) -> Result<Self> {
        if !aggregation::is_name(name) {
            return Err("unsupported aggregation".into());
        }
        aggregation::construct(name, args, None)
    }

    /// Validated operation boundary shared by native language bindings.
    /// `a` and `b` are data fields, never raw query fragments.
    pub fn apply(op: &str, a: &str, b: &str, args: &[Expr]) -> Result<Self> {
        Self::apply_with_mode(op, a, b, args, None)
    }

    // A known dialect means we are parsing a saved expression or rebuilding
    // its existing metadata. New builder calls keep stricter input checks.
    fn apply_with_mode(
        op: &str,
        a: &str,
        b: &str,
        args: &[Expr],
        parsed: Option<Mode>,
    ) -> Result<Self> {
        let syntax_mode = parsed.unwrap_or(Mode::PromQl);
        let arity = |n| {
            if args.len() == n {
                Ok(())
            } else {
                Err(format!("{op} expects {n} expressions"))
            }
        };
        match op {
            "histogram_quantiles_auto" => {
                if !args.first().is_some_and(|arg| arg.0.ty == Type::String) {
                    return Err("histogram_quantiles requires a label first".into());
                }
                functions::variadic::quantiles("histogram_quantiles", args, None)?;
                let common = args.len() <= 12
                    && args.last().is_some_and(|a| a.0.ty == Type::Instant)
                    && args[1..args.len() - 1]
                        .iter()
                        .all(|a| a.0.ty == Type::Scalar);
                Ok(Self::new(
                    Kind::Call("histogram_quantiles".into(), args.to_vec()),
                    Type::Instant,
                    if common { None } else { Some(Mode::MetricsQl) },
                ))
            }
            "match_expr" => syntax::matcher(a, b, args),
            "reference" | "template_call" | "template" | "with" => templates::apply(op, a, b, args),
            "duration_literal" if args.is_empty() => literals::duration_expr(a),
            "numeric_literal" if args.is_empty() => literals::numeric(a),
            "range_expr" | "subquery_expr" | "offset_expr" | "at_expr" | "anchored"
            | "selector_or" | "smoothed" | "aggregate_limit" => syntax::apply(op, args, parsed),
            "selector" => {
                if !args.len().is_multiple_of(2) {
                    return Err("from_labels requires label/value pairs".into());
                }
                let mut selector = Selector::new("");
                for pair in args.chunks_exact(2) {
                    let (Kind::String(label), Kind::String(value)) =
                        (&pair[0].0.kind, &pair[1].0.kind)
                    else {
                        return Err("selector labels and values must be strings".into());
                    };
                    if !valid_name(label) {
                        return Err("invalid label name".into());
                    }
                    selector = selector.with_matcher(label, "=", value)?;
                }
                Ok(Self::new(Kind::Selector(selector), Type::Instant, None))
            }
            "metric" => {
                arity(0)?;
                if a.is_empty() || (parsed != Some(Mode::MetricsQl) && !valid_name(a)) {
                    return Err(format!("invalid metric name: {a:?}"));
                }
                Ok(Self::new(
                    Kind::Selector(Selector::new(a)),
                    Type::Instant,
                    None,
                ))
            }
            "number" => {
                arity(0)?;
                let n: f64 = a.parse().map_err(|_| "invalid number")?;
                Ok(Self::new(Kind::Number(n), Type::Scalar, None))
            }
            "string" => {
                arity(0)?;
                Ok(Self::new(Kind::String(a.into()), Type::String, None))
            }
            // In an expression, VM treats a parenthesized list as a union
            // of time series. Keep builder string and scalar tuples distinct.
            "series_tuple" => {
                if args.len() == 1 || args.iter().any(|arg| !arg.0.ty.series_input(parsed)) {
                    return Err("expected a MetricsQL series list".into());
                }
                Ok(Self::new(
                    Kind::Tuple(args.to_vec()),
                    Type::Instant,
                    Some(Mode::MetricsQl),
                ))
            }
            "tuple" => {
                if args.is_empty()
                    || !matches!(args[0].0.ty, Type::String | Type::Scalar)
                    || args.iter().any(|arg| arg.0.ty != args[0].0.ty)
                {
                    return Err(
                        "tuple requires nonempty, uniformly string or scalar expressions".into(),
                    );
                }
                Ok(Self::new(
                    Kind::Tuple(args.to_vec()),
                    Type::Tuple,
                    Some(Mode::MetricsQl),
                ))
            }
            "=" | "!=" | "=~" | "!~" if args.len() == 1 => {
                arity(1)?;
                if !valid_name(a) {
                    return Err("invalid label name".into());
                }
                if matches!(
                    args[0].0.kind,
                    Kind::Extra(Extra::Matcher(..) | Extra::Selectors(..) | Extra::FilterRef(..))
                ) {
                    return syntax::matcher(
                        a,
                        op,
                        &[args[0].clone(), Self::apply("string", b, "", &[])?],
                    );
                }
                let Kind::Selector(selector) = &args[0].0.kind else {
                    return Err("matchers require a metric selector".into());
                };
                Ok(Self::new(
                    Kind::Selector(selector.with_matcher(a, op, b)?),
                    Type::Instant,
                    None,
                ))
            }
            "range" => {
                arity(1)?;
                // Automatic lookbehind isn't one fixed step. Keep the
                // explicit range marker on parsed selectors through edits.
                let mut mode = if syntax_mode == Mode::MetricsQl && VM_INTERVALS.contains(&a) {
                    Some(Mode::MetricsQl)
                } else {
                    literals::mode(a, false, syntax_mode)?
                };
                if !syntax::range_target(&args[0], syntax_mode) {
                    return Err(
                        "range requires a metric selector; use subquery() for expressions".into(),
                    );
                }
                if !matches!(args[0].0.kind, Kind::Selector(_)) {
                    mode = Some(Mode::MetricsQl);
                }
                Ok(Self::new(
                    Kind::Range(args[0].clone(), a.into()),
                    Type::Range,
                    mode,
                ))
            }
            _ if aggregation::is_name(op) => aggregation::construct(op, args, parsed),
            "by" | "without" => {
                if args.is_empty() {
                    return Err("grouping requires an aggregation".into());
                }
                let Kind::Aggregate(name, child, grouping, _) = &args[0].0.kind else {
                    return Err("grouping requires an aggregation".into());
                };
                if grouping.is_some() {
                    return Err("aggregation already has grouping; derive by/without from the ungrouped expression".into());
                }
                let labels = labels(&args[1..], parsed)?;
                Ok(Self::new(
                    Kind::Aggregate(name.clone(), child.clone(), Some(labels), op == "without"),
                    Type::Instant,
                    args[0].0.required_mode,
                ))
            }
            _ if operators::is_name(op) => operators::apply(op, a, args, parsed),
            "subquery" | "selector_subquery" => {
                arity(1)?;
                syntax::subquery(
                    &args[0],
                    syntax::Interval::Literal(a.into()),
                    syntax::Interval::Literal(b.into()),
                    op == "selector_subquery",
                    syntax_mode,
                )
            }
            "offset" | "at" => {
                arity(1)?;
                if !syntax::time_input(&args[0], syntax_mode) {
                    return Err("time modifiers require a vector".into());
                }
                let mut mode = if args[0].time_target() {
                    None
                } else {
                    Some(Mode::MetricsQl)
                };
                if args[0].has_time_modifier(op) {
                    return Err(format!("{op} is already set"));
                }
                let kind = if op == "offset" {
                    let unsigned = a.strip_prefix('-').unwrap_or(a);
                    mode = if mode.is_none() && parsed == Some(Mode::PromQl) && unsigned == "NaN" {
                        // Converting NaN to a numeric duration loses the input.
                        Some(Mode::PromQl)
                    } else {
                        mode.or(literals::mode(unsigned, true, syntax_mode)?)
                    };
                    Kind::Offset(args[0].clone(), a.into())
                } else {
                    let value = match a {
                        "start" => "start()".into(),
                        "end" => "end()".into(),
                        // Lowercasing a VM clock can turn it into a WITH call.
                        _ if clock_name(a) => {
                            mode = Some(Mode::MetricsQl);
                            format!("{a}()")
                        }
                        _ => {
                            let n: f64 = a.parse().map_err(|_| "invalid timestamp")?;
                            if !n.is_finite() {
                                return Err("timestamp must be finite".into());
                            }
                            n.to_string()
                        }
                    };
                    Kind::At(args[0].clone(), value)
                };
                Ok(Self::new(kind, syntax::time_output(&args[0]), mode))
            }
            "keep_metric_names" => {
                arity(1)?;
                let target = &args[0].0;
                let vm = parsed == Some(Mode::MetricsQl);
                let operation = matches!(target.kind, Kind::Call(..) | Kind::Binary(..))
                    || vm && matches!(&target.kind, Kind::Unary(sign, _) if sign == "-");
                let numeric = target.ty == Type::Instant || vm && target.ty == Type::Scalar;
                let string_operation =
                    vm && target.ty == Type::String && render::string_operation(&args[0]);
                if !(operation && numeric
                    || string_operation
                    || vm && args[0].template_suffix_target())
                {
                    return Err(
                        "keep_metric_names requires a vector function or binary operation".into(),
                    );
                }
                Ok(Self::new(
                    Kind::KeepNames(args[0].clone()),
                    target.ty,
                    Some(Mode::MetricsQl),
                ))
            }
            "call" => Self::call(a, args, parsed),
            _ => Self::call(op, args, parsed),
        }
    }
    fn call(name: &str, args: &[Expr], parsed: Option<Mode>) -> Result<Self> {
        // The 0.3 builder accepted info(v, {}). Its equivalent spelling on
        // Prometheus 3.17 is info(v). Keep parsing strict for saved queries.
        let args = if parsed.is_none()
            && name == "info"
            && args.len() == 2
            && matches!(&args[1].0.kind, Kind::Selector(s) if s.name.is_empty() && s.matchers.is_none())
        {
            &args[..1]
        } else {
            args
        };
        let (ty, required_mode) = if (parsed == Some(Mode::MetricsQl) || clock_name(name))
            && name.bytes().any(|b| b.is_ascii_uppercase())
        {
            let keyword = name.to_ascii_lowercase();
            if templates::default_template(&keyword) {
                return Err("unknown MetricsQL template".into());
            }
            // Spelling restricts portable calls to VM, but cannot make
            // a PromQL-only signature available in MetricsQL.
            let (ty, required) = functions::validate(&keyword, args, parsed)?;
            (ty, required.or(Some(Mode::MetricsQl)))
        } else {
            functions::validate(name, args, parsed)?
        };
        Ok(Self::new(
            Kind::Call(name.into(), args.to_vec()),
            ty,
            required_mode,
        ))
    }
    fn time_target(&self) -> bool {
        match &self.0.kind {
            Kind::Extra(
                Extra::BoundRange(..)
                | Extra::Range(..)
                | Extra::Subquery(..)
                | Extra::Selectors(..),
            ) => true,
            Kind::Extra(
                Extra::BoundOffset(base, _)
                | Extra::Offset(base, ..)
                | Extra::At(base, _)
                | Extra::Suffix(base, _),
            ) => base.time_target(),
            Kind::Selector(_) | Kind::Range(..) | Kind::Subquery { .. } => true,
            Kind::Offset(base, _) | Kind::At(base, _) => base.time_target(),
            _ => false,
        }
    }
    fn has_time_modifier(&self, op: &str) -> bool {
        match &self.0.kind {
            Kind::Offset(base, _) => op == "offset" || base.has_time_modifier(op),
            Kind::At(base, _) => op == "at" || base.has_time_modifier(op),
            Kind::Extra(Extra::BoundOffset(base, _) | Extra::Offset(base, ..)) => {
                op == "offset" || base.has_time_modifier(op)
            }
            Kind::Extra(Extra::At(base, _)) => op == "at" || base.has_time_modifier(op),
            Kind::Extra(Extra::Suffix(base, _)) => base.has_time_modifier(op),
            _ => false,
        }
    }
    /// Render with bounded expansion. Limits apply to query text, not unique DAG nodes.
    pub fn build(&self, mode: Mode) -> Result<String> {
        self.build_with_limits(mode, BuildLimits::default())
    }

    pub fn build_with_limits(&self, mode: Mode, limits: BuildLimits) -> Result<String> {
        self.build_with_options(
            mode,
            BuildOptions {
                limits,
                ..BuildOptions::default()
            },
        )
    }

    pub fn build_with_options(&self, mode: Mode, options: BuildOptions) -> Result<String> {
        render::build(self, mode, options)
    }

    /// Inspect unique nodes and matcher links, without expanding a shared DAG.
    /// The work budget counts the root, child edges and unique matcher links.
    pub fn inspect(
        &self,
        analysis_only: bool,
        max_bytes: usize,
        max_items: usize,
    ) -> Result<String> {
        diagnostics::inspect(self, analysis_only, max_bytes, max_items)
    }

    /// Render byte spans for expression occurrences with the ordinary build checks.
    pub fn positions(&self, mode: Mode, options: BuildOptions) -> Result<String> {
        diagnostics::positions(self, mode, options)
    }

    /// Saturating size estimates cached without retaining rendered strings.
    /// Shared expressions default to PromQL. Use `complexity_for` to select a dialect.
    pub fn complexity(&self) -> Complexity {
        self.complexity_for(self.0.required_mode.unwrap_or(Mode::PromQl))
    }

    /// Exact output size including any dialect-specific label escapes.
    pub fn complexity_for(&self, mode: Mode) -> Complexity {
        let mut cost = self.0.complexity;
        if mode == Mode::MetricsQl {
            cost.output_bytes = self.0.vm_output_bytes;
        }
        cost
    }
}

impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Expr")
            .field("type", &self.0.ty)
            .field("complexity", &self.0.complexity)
            .finish_non_exhaustive()
    }
}

impl Kind {
    fn detach_children(&mut self, pending: &mut Vec<Expr>) {
        match std::mem::replace(self, Kind::Number(0.0)) {
            Kind::Template(template) => template.detach(pending),
            Kind::Extra(extra) => extra.detach(pending),
            Kind::Subquery {
                child,
                window,
                step,
                ..
            } => {
                pending.push(child);
                for interval in [window, step] {
                    if let syntax::Interval::Binding(value) = interval {
                        pending.push(value);
                    }
                }
            }
            Kind::Range(child, _)
            | Kind::Parenthesized(child)
            | Kind::Unary(_, child)
            | Kind::KeepNames(child)
            | Kind::Offset(child, _)
            | Kind::At(child, _) => pending.push(child),
            Kind::Call(_, children) | Kind::Aggregate(_, children, ..) | Kind::Tuple(children) => {
                pending.extend(children)
            }
            Kind::Binary(binary) => {
                pending.push(binary.lhs);
                pending.push(binary.rhs);
                if let Some(extra) = binary.extra.and_then(Arc::into_inner) {
                    if let Some(JoinPrefix::Expression(expr)) = extra.prefix {
                        pending.push(expr);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let mut pending = Vec::new();
        self.kind.detach_children(&mut pending);
        while let Some(expr) = pending.pop() {
            if let Some(mut node) = Arc::into_inner(expr.0) {
                node.kind.detach_children(&mut pending);
            }
        }
    }
}

#[cfg(test)]
mod tests;
