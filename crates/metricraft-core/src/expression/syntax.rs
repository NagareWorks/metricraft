//! Structured syntax extensions; no field is interpreted as a raw query fragment.
use super::literals::DurationRule;
use super::templates::{Names, Scope};
use super::{Expr, Kind, Mode, Result, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MatcherMode {
    Expression,
    Bound,
    // Only names originally conditional on a shared list may propagate.
    AlternativeName(bool),
}

#[derive(Debug)]
pub(super) enum Extra {
    Selectors(Vec<Expr>, usize, usize), // branches, expanded alternatives, empty alternatives
    FilterRef(Expr, Expr, usize),
    BoundSelector(Expr, Expr), // binding reference, additional selectors
    Matcher(Expr, String, &'static str, Expr, usize, MatcherMode),
    Duration(String),
    TemplateNumber(String, f64),
    BoundRange(Expr, Expr),
    BoundOffset(Expr, Expr),
    Range(Expr, Expr),
    Subquery(Expr, Expr, Option<Expr>),
    At(Expr, Expr),
    Offset(Expr, Expr, DurationRule),
    Suffix(Expr, &'static str),
    Limit(Expr, i64),
}

impl Extra {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Selectors(..) => "selector_alternatives",
            Self::Matcher(..) => "computed_matcher",
            Self::FilterRef(..) => "filter_reference",
            Self::BoundSelector(..) => "bound_selector",
            Self::Duration(..) => "duration",
            Self::TemplateNumber(..) => "number",
            Self::BoundRange(..) => "range_expression",
            Self::BoundOffset(..) => "offset_expression",
            Self::Range(..) => "range_expression",
            Self::Subquery(..) => "subquery_expression",
            Self::At(..) => "at_expression",
            Self::Offset(..) => "offset_expression",
            Self::Suffix(_, name) => name,
            Self::Limit(..) => "aggregate_limit",
        }
    }
    pub fn children(&self) -> Vec<&Expr> {
        match self {
            Self::Selectors(args, ..) => args.iter().collect(),
            Self::Matcher(source, _, _, value, ..) | Self::FilterRef(source, value, _) => {
                vec![source, value]
            }
            Self::BoundRange(a, b)
            | Self::BoundOffset(a, b)
            | Self::BoundSelector(a, b)
            | Self::Range(a, b)
            | Self::At(a, b)
            | Self::Offset(a, b, _) => {
                vec![a, b]
            }
            Self::Subquery(a, b, c) => {
                let mut v = vec![a, b];
                v.extend(c.as_ref());
                v
            }
            Self::Duration(_) | Self::TemplateNumber(..) => Vec::new(),
            Self::Suffix(a, _) | Self::Limit(a, _) => vec![a],
        }
    }
    pub fn detach(self, out: &mut Vec<Expr>) {
        match self {
            Self::Selectors(args, ..) => out.extend(args),
            Self::Matcher(source, _, _, value, ..) | Self::FilterRef(source, value, _) => {
                out.extend([source, value])
            }
            Self::BoundRange(a, b)
            | Self::BoundOffset(a, b)
            | Self::BoundSelector(a, b)
            | Self::Range(a, b)
            | Self::At(a, b)
            | Self::Offset(a, b, _) => out.extend([a, b]),
            Self::Subquery(a, b, c) => {
                out.extend([a, b]);
                out.extend(c);
            }
            Self::Duration(_) | Self::TemplateNumber(..) => {}
            Self::Suffix(a, _) | Self::Limit(a, _) => out.push(a),
        }
    }
    pub fn parts<'a>(&'a self, emit: &mut impl FnMut(super::render::Part<'a>)) {
        use super::render::Part::*;
        match self {
            Self::Selectors(..) | Self::Matcher(..) | Self::FilterRef(..) => {
                emit(Text("{"));
                self.matcher_parts(emit);
                emit(Text("}"));
            }
            Self::BoundSelector(reference, filters) => {
                let name = selector_reference(reference).unwrap();
                let (branches, empty) = selector_counts(filters).unwrap();
                if super::templates::quoted_only(name) {
                    // The metric has to be inside each branch. Visit the shared
                    // reference once, then emit its exact name with the filters.
                    emit(QuotedReference(reference, None));
                    emit(BoundAlternatives(filters, name, branches, branches - empty));
                } else {
                    emit(Child(reference));
                    if empty > 0 && branches > 1 {
                        emit(BoundAlternatives(filters, name, empty, 0));
                    } else {
                        emit(Child(filters));
                    }
                }
            }
            Self::Duration(text) | Self::TemplateNumber(text, _) => emit(Text(text)),
            Self::BoundRange(a, b) => super::render::range_parts(a, Fragment(b), emit),
            Self::BoundOffset(a, b) => super::render::offset_parts(a, Fragment(b), emit),
            Self::Range(a, b) => {
                emit(Child(a));
                emit(Text("["));
                emit(DurationChild(b, DurationRule::Finite));
                emit(Text("]"));
            }
            Self::Subquery(a, b, c) => {
                emit(Text("("));
                emit(Child(a));
                // Prometheus 3.16 accepts duration functions before the colon.
                emit(Text(")["));
                emit(DurationChild(b, DurationRule::Finite));
                emit(Text(":"));
                if let Some(c) = c {
                    emit(DurationChild(c, DurationRule::Finite));
                }
                emit(Text("]"));
            }
            Self::At(a, b) => {
                super::render::time_target(a, emit);
                emit(Text(" @ ("));
                emit(Child(b));
                emit(Text(")"));
            }
            Self::Offset(a, b, rule) => {
                emit(Child(a));
                emit(Text(" offset ("));
                emit(DurationChild(b, *rule));
                emit(Text(")"));
            }
            Self::Suffix(a, name) => {
                emit(Child(a));
                emit(Text(" "));
                emit(Text(name));
            }
            Self::Limit(a, n) => {
                emit(Child(a));
                emit(Text(" limit "));
                emit(Integer(*n));
            }
        }
    }
    pub fn feature(&self) -> u32 {
        match self {
            Self::Range(..) | Self::Subquery(..) | Self::Offset(..) => 2,
            // Anchored/smoothed selectors are stable in Prometheus 3.16.
            // The old opt-in bit remains accepted by the bindings.
            _ => 0,
        }
    }

    pub fn matcher_parts<'a>(&'a self, emit: &mut impl FnMut(super::render::Part<'a>)) {
        use super::render::Part::*;
        match self {
            Self::Selectors(args, ..) => {
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        emit(Text(" or "));
                    }
                    emit(SelectorInside(arg));
                }
            }
            Self::Matcher(source, ..) | Self::FilterRef(source, ..) => {
                emit(SelectorFilter(self));
                emit(SelectorInside(source));
                emit(EndSelectorFilter);
            }
            _ => unreachable!(),
        }
    }

    pub fn filter_parts<'a>(&'a self, emit: &mut impl FnMut(super::render::Part<'a>)) {
        use super::render::Part::*;
        if let Self::FilterRef(_, reference, _) = self {
            emit(super::render::identifier_ref(reference));
            return;
        }
        let Self::Matcher(_, label, op, value, ..) = self else {
            unreachable!()
        };
        emit(SelectorLabel(label));
        emit(Text(op));
        emit(SelectorValue(value));
    }
}

// Counts are cached on selector extension roots so shared OR composition and
// adding a common filter never traverse or materialize expanded alternatives.
pub(super) fn selector_counts(expr: &Expr) -> Option<(usize, usize)> {
    match &expr.0.kind {
        Kind::Selector(s) => Some((1, usize::from(s.name.is_empty() && s.matchers.is_none()))),
        Kind::Extra(Extra::Selectors(_, count, empty)) => Some((*count, *empty)),
        Kind::Extra(Extra::Matcher(_, _, _, _, count, _) | Extra::FilterRef(_, _, count)) => {
            Some((*count, 0))
        }
        _ => None,
    }
}

pub(super) fn direct_target(expr: &Expr) -> bool {
    selector_counts(expr).is_some()
        || selector_reference(expr).is_some()
        || matches!(expr.0.kind, Kind::Extra(Extra::BoundSelector(..)))
}

// VM adds matchers below a single rollup. An explicit group inside a
// rollup is significant, so never strip parentheses or descend through calls.
pub(super) fn metric_source(mut expr: &Expr) -> &Expr {
    while let Kind::Offset(child, _)
    | Kind::At(child, _)
    | Kind::Extra(Extra::At(child, _))
    | Kind::Extra(Extra::BoundOffset(child, _)) = &expr.0.kind
    {
        expr = child;
    }
    match &expr.0.kind {
        Kind::Range(child, _)
        | Kind::Extra(Extra::BoundRange(child, _))
        | Kind::Subquery {
            child,
            direct: true,
            ..
        } => child,
        _ => expr,
    }
}

// A symbol is always a shared handle, never an expanded selector. Check
// its target when rendering so a moved use resolves in its new scope.
pub(super) fn selector_reference(reference: &Expr) -> Option<&str> {
    use super::templates::{ReferenceKind, Template};
    let Kind::Template(Template::Reference(name, _, kind)) = &reference.0.kind else {
        return None;
    };
    // Only parsed values can use contextual keywords as metric names.
    if kind.is_call()
        || (*kind == ReferenceKind::Value && !super::templates::symbol(&name.to_ascii_lowercase()))
    {
        return None;
    }
    matches!(reference.0.ty, Type::Instant | Type::Range).then_some(name)
}

pub(super) fn bound_selector(reference: &Expr, filters: &Expr) -> Result<Expr> {
    use super::templates::{numeric_keyword, ReferenceKind, Template};
    // Preserve the builder's metric-name restriction. A filter reference
    // may use the same name inside braces without any escaping.
    if selector_reference(reference).is_none()
        || matches!(&reference.0.kind, Kind::Template(Template::Reference(name, _, ReferenceKind::Value)) if numeric_keyword(name))
    {
        return Err("expected a WITH metric reference".into());
    }
    if selector_counts(filters).is_none() {
        return Err("WITH metric requires a selector for additional filters".into());
    }
    Ok(Expr::new(
        Kind::Extra(Extra::BoundSelector(reference.clone(), filters.clone())),
        reference.0.ty,
        Some(Mode::MetricsQl),
    ))
}

pub(super) fn filter_ref(source: &Expr, reference: &Expr) -> Result<Expr> {
    let (count, _) = selector_counts(source).ok_or("filter reference requires a selector")?;
    if reference.0.ty != Type::Instant || selector_reference(reference).is_none() {
        return Err("expected a WITH filter reference".into());
    }
    Ok(Expr::new(
        Kind::Extra(Extra::FilterRef(source.clone(), reference.clone(), count)),
        Type::Instant,
        Some(Mode::MetricsQl),
    ))
}

// Only a single unnamed conjunction can be spliced into another selector.
// Nested references are independently checked in their own lexical scopes.
pub(super) fn is_filter_list(expr: &Expr) -> bool {
    valid_filters(expr, false)
}

// A list may constrain the name without supplying one. Only the receiving
// metric allows OR between matcher groups.
// Check the complete graph after the build limits, including after an edit.
pub(super) fn valid_filters(mut expr: &Expr, on_metric: bool) -> bool {
    let allowed = |label: &[u8], op: &str| label != b"__name__" || op != "=";
    let mut pending = Vec::new();
    loop {
        match &expr.0.kind {
            Kind::Selector(s) if s.name.is_empty() => {
                let mut current = s.matchers.as_deref();
                while let Some(matcher) = current {
                    // getMetricName treats an empty exact name as an unnamed
                    // filter list. Direct additions to a bound name remain strict.
                    let empty_filter = !on_metric && matcher.value.is_empty();
                    if !empty_filter && !allowed(&matcher.label, matcher.op) {
                        return false;
                    }
                    current = matcher.previous.as_deref();
                }
                let Some(next) = pending.pop() else {
                    return true;
                };
                expr = next;
            }
            Kind::Extra(Extra::Selectors(branches, ..)) if on_metric => {
                expr = &branches[0];
                pending.extend(&branches[1..]);
            }
            Kind::Extra(Extra::Matcher(source, label, op, ..)) if allowed(label.as_bytes(), op) => {
                expr = source
            }
            Kind::Extra(Extra::FilterRef(source, ..)) => expr = source,
            _ => return false,
        }
    }
}

pub(super) fn matcher(label: &str, op: &str, args: &[Expr]) -> Result<Expr> {
    make_matcher(label, op, args, MatcherMode::Expression)
}

pub(super) fn bound_matcher(label: &str, op: &str, args: &[Expr]) -> Result<Expr> {
    // Inspect individual terms during rendering, after the expansion limits.
    make_matcher(label, op, args, MatcherMode::Bound)
}

// Mixed exact names remain literal even when they spell a WITH binding.
pub(super) fn alternative_name(args: &[Expr], conditional: bool) -> Result<Expr> {
    if !matches!(args.get(1).map(|v| &v.0.kind), Some(Kind::String(_))) {
        return Err("literal metric alternative requires a string".into());
    }
    make_matcher(
        "__name__",
        "=",
        args,
        MatcherMode::AlternativeName(conditional),
    )
}

// VM propagates exact metric names across OR alternatives before it
// expands shared filters. Accumulate both facts in either branch order.
#[derive(Default)]
pub(super) struct FilterCapture<'a> {
    pub(super) fallback: Option<&'a str>,
    pub(super) repeated_name: Option<&'a str>,
    shared: bool,
    conditional: bool,
    protected: bool,
    parameters: Vec<(&'a Expr, usize)>,
    opaque: bool,
    target: Option<&'a Expr>,
    literal: Option<&'a str>,
    names: Names<'a>,
    owner: Option<&'a Expr>,
    dynamic: bool,
    mixed: bool,
    bound: bool,
    filtered: bool,
    multiple: bool,
    remaining: usize,
}

impl<'a> FilterCapture<'a> {
    pub(super) fn new(branches: usize, expr: &Expr, scopes: &[Scope<'a>]) -> Self {
        Self {
            owner: if branches == 1 {
                super::templates::TypeChecks::metric_owner(scopes, expr)
            } else {
                None
            },
            multiple: branches > 1,
            remaining: branches,
            ..Self::default()
        }
    }

    // VM substitutes a name only when every alternative agrees after
    // propagation. Validate once, independently of branch order.
    fn finish_branch(
        &mut self,
        scopes: &[super::templates::Scope<'a>],
        checks: &mut super::templates::TypeChecks<'a>,
        budget: &mut super::parser::regex::Budget,
    ) -> Result<()> {
        self.remaining -= 1;
        if !self.multiple && !self.parameters.is_empty() {
            checks.remember_filter_slots(scopes, std::mem::take(&mut self.parameters));
        }
        if self.shared && self.opaque {
            return Err("WITH binding would capture the filtered metric name".into());
        }
        if self.remaining == 0
            && self.names.defer(
                self.owner,
                scopes,
                checks,
                budget,
                self.multiple,
                self.filtered,
                self.shared,
            )?
        {
            return Ok(());
        }
        if self.remaining == 0 && self.bound && !self.mixed {
            if let Some(value) = self.target {
                if let Some(name) = self.literal.filter(|_| self.conditional && !self.protected) {
                    return checks.conditional_metric(
                        scopes,
                        name,
                        std::mem::take(&mut self.parameters),
                        budget,
                    );
                }
                if self.literal.is_some() && !self.dynamic {
                    return Err("edit would capture a literal metric alternative".into());
                }
                if self.shared {
                    return Err("WITH binding would capture the filtered metric name".into());
                }
                checks.computed_selector(self.owner, value, self.multiple && self.filtered)?;
            }
        }
        Ok(())
    }
}

// Both the pending filters and the persistent matcher chain run from
// the last filter to the first. Compare exact names within each branch.
pub(super) fn check_bound_names<'a>(
    selector: &'a super::selector::Selector,
    filters: &[&'a Extra],
    scopes: &[super::templates::Scope<'a>],
    budget: &mut super::parser::regex::Budget,
    checks: &mut super::templates::TypeChecks<'a>,
    capture: &mut FilterCapture<'a>,
) -> Result<()> {
    let bound = filters.iter().any(|f| {
        matches!(
            f,
            Extra::Matcher(.., MatcherMode::Bound | MatcherMode::AlternativeName(_))
                | Extra::FilterRef(..)
        )
    });
    // Builder expressions can append exact names outside a WITH scope.
    // Resolve their string fragments if there is another name to compare.
    let mut appended = filters
        .iter()
        .filter(|f| matches!(f, Extra::Matcher(_, label, "=", ..) if label == "__name__"));
    let compare_names = bound
        || (appended.next().is_some()
            && (!selector.name.is_empty()
                || selector.has_name_filter()
                || appended.next().is_some()));
    if !compare_names && scopes.is_empty() {
        return Ok(());
    }
    let shared = filters.iter().any(|f| matches!(f, Extra::FilterRef(..)));
    capture.shared |= shared;
    capture.bound |= bound;
    capture.filtered |= capture.shared;
    let mut name_filter = filters.iter().any(|f| {
        matches!(f, Extra::FilterRef(_, reference, _) if checks.filter_has_name(scopes, reference))
    });
    if name_filter {
        checks.note_name_filter(scopes);
    }
    let mut exact = false;
    let mut distinct_literal = false;
    let mut empty_name = false;
    use std::borrow::Cow;
    let mut next: Option<Cow<'a, [u8]>> = None;
    let in_function = scopes.iter().any(Scope::parameterized);
    let mut prepend = |name: Cow<'a, [u8]>, names: &mut Names<'a>| -> Result<()> {
        if let (true, Cow::Borrowed(text)) = (in_function, &name) {
            names.literal(text);
        }
        if name.is_empty() {
            empty_name = true;
        } else {
            exact = true;
            match std::str::from_utf8(&name)
                .ok()
                .and_then(|s| super::templates::metric_binding(scopes, s))
            {
                Some(target) => {
                    let previous = capture.target.get_or_insert(target);
                    capture.mixed |= !std::ptr::eq(*previous, target);
                }
                None => capture.mixed = true,
            }
        }
        if let Some(later) = next.as_deref().filter(|_| compare_names) {
            super::selector::check_exact_name(&name, later)?;
        }
        next = Some(name);
        Ok(())
    };
    for filter in filters {
        if let Extra::Matcher(_, label, op, value, _, origin) = filter {
            name_filter |= label == "__name__";
            capture.filtered |= label != "__name__" || *op != "=";
            if label == "__name__" {
                if let Kind::ByteString(bytes) = &value.0.kind {
                    if *op == "=" {
                        prepend(Cow::Borrowed(bytes), &mut capture.names)?;
                    }
                    continue;
                }
                let Kind::String(name) = &value.0.kind else {
                    if *op == "=" {
                        if compare_names {
                            capture.dynamic = true;
                            if let Some(actual) = capture.names.computed(scopes, value, budget)? {
                                prepend(Cow::Owned(actual), &mut capture.names)?;
                            }
                        } else {
                            capture.opaque = true;
                        }
                    }
                    continue;
                };
                if *op == "=" {
                    if let MatcherMode::AlternativeName(conditional) = origin {
                        capture.protected |= !conditional;
                        // Parameters in one declaration share their owner.
                        let previous = capture.literal.get_or_insert(name);
                        distinct_literal |= *previous != name;
                    }
                    prepend(Cow::Borrowed(name.as_bytes()), &mut capture.names)?;
                }
            }
        }
    }
    let mut current = selector.matchers.as_deref();
    while let Some(matcher) = current {
        name_filter |= matcher.label.as_ref() == b"__name__";
        capture.filtered |= matcher.label.as_ref() != b"__name__" || matcher.op != "=";
        if matcher.op == "=" && matcher.label.as_ref() == b"__name__" {
            prepend(Cow::Borrowed(&matcher.value), &mut capture.names)?;
        }
        current = matcher.previous.as_deref();
    }
    if !selector.name.is_empty() {
        prepend(Cow::Borrowed(selector.name.as_bytes()), &mut capture.names)?;
    }
    // An explicit empty exact matcher survives deduplication alongside
    // a nonempty name. An omitted leading metric contributes no matcher.
    capture.filtered |= empty_name;
    // A regex or negative name prevents propagation to this branch.
    if shared && !name_filter && !exact {
        capture.conditional = true;
        for filter in filters {
            if let Extra::FilterRef(_, reference, _) = filter {
                checks.filter_parameters(scopes, reference, &mut capture.parameters, budget)?;
            }
        }
    }
    if in_function {
        capture.names.end_branch(name_filter);
    }
    capture.mixed |= distinct_literal || name_filter && !exact;
    capture.finish_branch(scopes, checks, budget)
}

fn make_matcher(label: &str, op: &str, args: &[Expr], mode: MatcherMode) -> Result<Expr> {
    if (mode != MatcherMode::Bound && !super::valid_name(label))
        || args.len() != 2
        || args[1].0.ty != Type::String
        || selector_counts(&args[0]).is_none()
    {
        return Err("computed matcher requires a selector, label and string expression".into());
    }
    let op = match op {
        "=" => "=",
        "!=" => "!=",
        "=~" => "=~",
        "!~" => "!~",
        _ => return Err("invalid matcher operator".into()),
    };
    Ok(Expr::new(
        Kind::Extra(Extra::Matcher(
            args[0].clone(),
            label.into(),
            op,
            args[1].clone(),
            selector_counts(&args[0]).unwrap().0,
            mode,
        )),
        Type::Instant,
        Some(Mode::MetricsQl),
    ))
}

fn duration_reference(reference: &Expr) -> Result<()> {
    use super::templates::Template;
    let valid = matches!(&reference.0.kind,Kind::Template(Template::Reference(name,_,kind))
        if !kind.is_call() && super::parser::names::valid(name,false,true));
    if !valid || reference.0.ty != Type::Scalar {
        return Err("expected a scalar WITH duration reference".into());
    }
    Ok(())
}

// Literal window and step values stay inline. Only a binding contributes
// another editable child, in source order after the subquery target.
#[derive(Debug, Clone)]
pub(super) enum Interval {
    Literal(String),
    Binding(Expr),
}
impl Interval {
    pub(super) fn reference(&self) -> Option<&Expr> {
        if let Self::Binding(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Literal(text) => text,
            Self::Binding(expr) => match &expr.0.kind {
                Kind::Template(super::templates::Template::Reference(name, ..)) => name,
                _ => unreachable!("validated duration binding"),
            },
        }
    }
    // In VM a colon starts an identifier token. An attached step such
    // as :1e-3 splits at the sign, leaving an incomplete exponent.
    pub(super) fn needs_vm_separator(&self) -> bool {
        matches!(self, Self::Literal(s) if s.contains(['+', '-']))
    }
    pub(super) fn part(&self) -> super::render::Part<'_> {
        match self {
            Self::Literal(s) => super::render::Part::Text(s),
            Self::Binding(value) => super::render::Part::Fragment(value),
        }
    }
}

// VM allows a grouped rollup to be the input of another rollup.
// The parser still consumes only one ungrouped suffix per operand.
pub(super) fn range_target(child: &Expr, syntax: Mode) -> bool {
    matches!(child.0.ty, Type::Instant | Type::Scalar)
        || syntax == Mode::MetricsQl
        || matches!(child.0.kind, Kind::Extra(Extra::BoundSelector(..)))
}

pub(super) fn subquery(
    child: &Expr,
    window: Interval,
    step: Interval,
    direct: bool,
    syntax: Mode,
) -> Result<Expr> {
    if direct && !direct_target(child) {
        return Err("expected a direct MetricsQL subquery selector".into());
    }
    if !range_target(child, syntax) {
        return Err("subquery requires an instant vector and positive durations".into());
    }
    let mut vm = direct
        || child.0.ty != Type::Instant
        || matches!(&window,Interval::Literal(s) if s.is_empty());
    for duration in [&window, &step] {
        match duration {
            Interval::Binding(reference) => {
                duration_reference(reference)?;
                vm = true;
            }
            Interval::Literal(s) if !s.is_empty() => {
                vm |= super::literals::mode(s, false, syntax)?.is_some()
            }
            _ => {}
        }
    }
    Ok(Expr::new(
        Kind::Subquery {
            child: child.clone(),
            window,
            step,
            direct,
        },
        Type::Range,
        vm.then_some(Mode::MetricsQl),
    ))
}

pub(super) fn time_input(source: &Expr, syntax: Mode) -> bool {
    matches!(source.0.ty, Type::Instant | Type::Range) || syntax == Mode::MetricsQl
}

// VM rolls up string samples and list unions as instant vectors.
// The result cannot substitute for a string literal or a list of names.
pub(super) fn time_output(source: &Expr) -> Type {
    match source.0.ty {
        Type::String | Type::Tuple => Type::Instant,
        ty => ty,
    }
}

pub(super) fn bound_time(source: &Expr, reference: &Expr, offset: bool) -> Result<Expr> {
    duration_reference(reference)?;
    let (node, ty) = if offset {
        if !time_input(source, Mode::MetricsQl) || source.has_time_modifier("offset") {
            return Err("expected a numeric expression without an existing offset".into());
        }
        (
            Extra::BoundOffset(source.clone(), reference.clone()),
            time_output(source),
        )
    } else {
        if !range_target(source, Mode::MetricsQl) {
            return Err("range requires a selector or instant expression".into());
        }
        (
            Extra::BoundRange(source.clone(), reference.clone()),
            Type::Range,
        )
    };
    Ok(Expr::new(Kind::Extra(node), ty, Some(Mode::MetricsQl)))
}

// Preserve all decimal digits across edits. The builder still accepts u32.
pub(super) fn aggregate_limit(source: &Expr, limit: i64) -> Result<Expr> {
    if !matches!(source.0.kind, Kind::Aggregate(..)) || limit < 0 {
        return Err("limit requires an aggregation and a nonnegative integer".into());
    }
    Ok(Expr::new(
        Kind::Extra(Extra::Limit(source.clone(), limit)),
        Type::Instant,
        Some(Mode::MetricsQl),
    ))
}

pub(super) fn apply(op: &str, args: &[Expr], parsed: Option<Mode>) -> Result<Expr> {
    let syntax_mode = parsed.unwrap_or(Mode::PromQl);
    let Some(source) = args.first() else {
        return Err(format!("{op} requires a source"));
    };
    if matches!(op, "at_expr" | "offset_expr")
        && source.has_time_modifier(if op == "at_expr" { "at" } else { "offset" })
    {
        return Err("time modifier is already set".into());
    }
    let scalar = |i: usize| -> Result<Expr> {
        let value = args
            .get(i)
            .ok_or_else(|| format!("{op} requires a duration/timestamp"))?;
        if value.0.ty != Type::Scalar {
            return Err("duration/timestamp must be scalar".into());
        }
        if let Kind::Number(n) = value.0.kind {
            if !n.is_finite() || matches!(op, "range_expr" | "subquery_expr") && n <= 0.0 {
                return Err(
                    "duration/timestamp must be finite; range windows and steps must be positive"
                        .into(),
                );
            }
        }
        Ok(value.clone())
    };
    let (kind, ty, mode) = match op {
        "selector_or" if args.len() >= 2 => {
            let (mut count, mut empty) = (0usize, 0usize);
            for arg in args {
                let (alternatives, empty_alternatives) =
                    selector_counts(arg).ok_or("selector alternatives require selectors")?;
                count = count.saturating_add(alternatives);
                empty = empty.saturating_add(empty_alternatives);
            }
            (
                Extra::Selectors(args.to_vec(), count, empty),
                Type::Instant,
                Mode::MetricsQl,
            )
        }
        "range_expr" if args.len() == 2 && matches!(source.0.kind, Kind::Selector(_)) => (
            Extra::Range(source.clone(), scalar(1)?),
            Type::Range,
            Mode::PromQl,
        ),
        "subquery_expr" if (2..=3).contains(&args.len()) && source.0.ty == Type::Instant => (
            Extra::Subquery(
                source.clone(),
                scalar(1)?,
                if args.len() == 3 {
                    Some(scalar(2)?)
                } else {
                    None
                },
            ),
            Type::Range,
            Mode::PromQl,
        ),
        "at_expr" if args.len() == 2 && time_input(source, syntax_mode) => {
            // VM checks for one series with a non-NaN value at execution.
            let timestamp = match args[1].0.ty {
                Type::Instant | Type::Range if syntax_mode == Mode::MetricsQl => args[1].clone(),
                _ => scalar(1)?,
            };
            (
                Extra::At(source.clone(), timestamp),
                time_output(source),
                Mode::MetricsQl,
            )
        }
        "offset_expr" if args.len() == 2 && source.time_target() => (
            Extra::Offset(
                source.clone(),
                scalar(1)?,
                if parsed == Some(Mode::PromQl) {
                    DurationRule::ParsedOffset
                } else {
                    DurationRule::Finite
                },
            ),
            source.0.ty,
            Mode::PromQl,
        ),
        "anchored" | "smoothed"
            if args.len() == 1
                && (matches!(
                    source.0.kind,
                    Kind::Range(..) | Kind::Extra(Extra::Range(..))
                ) || (op == "smoothed" || parsed == Some(Mode::PromQl))
                    && matches!(source.0.kind, Kind::Selector(_))) =>
        {
            (
                Extra::Suffix(
                    source.clone(),
                    if op == "anchored" {
                        "anchored"
                    } else {
                        "smoothed"
                    },
                ),
                source.0.ty,
                Mode::PromQl,
            )
        }
        "aggregate_limit" if args.len() == 2 && matches!(source.0.kind, Kind::Aggregate(..)) => {
            let Kind::Number(n) = scalar(1)?.0.kind else {
                return Err("limit must be an integer literal".into());
            };
            if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > u32::MAX as f64 {
                return Err("limit must be an unsigned 32-bit integer".into());
            }
            return aggregate_limit(source, n as i64);
        }
        _ => return Err(format!("invalid source or argument count for {op}")),
    };
    Ok(Expr::new(Kind::Extra(kind), ty, Some(mode)))
}
