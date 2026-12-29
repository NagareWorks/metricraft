//! One syntax emitter supplies both cached expansion sizes and iterative rendering.
use super::selector::{Matcher, Selector};
use super::templates::{Signature, Template, TypeChecks};
use super::{comparison, identifier, quote, quote_len, Expr, Kind, Mode, Result, Type, Validation};
use std::fmt::{self, Write};

pub(super) fn byte_string_len(bytes: &[u8]) -> usize {
    bytes.len().saturating_mul(4).saturating_add(2)
}

fn quote_bytes(bytes: &[u8], out: &mut String) {
    out.push('"');
    for byte in bytes {
        write!(out, "\\x{byte:02x}").unwrap();
    }
    out.push('"');
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Complexity {
    /// Expanded occurrences, including matchers. This is not unique node count.
    pub expanded_nodes: usize,
    /// Exact UTF-8 output size, saturating at usize::MAX on overflow.
    pub output_bytes: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct BuildLimits {
    pub max_output_bytes: usize,
    pub max_expanded_nodes: usize,
}

impl Default for BuildLimits {
    fn default() -> Self {
        Self {
            max_output_bytes: 1024 * 1024,
            max_expanded_nodes: 100_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BuildOptions {
    pub limits: BuildLimits,
    /// The caller's Prometheus server must enable promql-experimental-functions.
    pub experimental_functions: bool,
    /// Legacy bits 1 (duration expressions) and 2 (extended ranges) are no-ops.
    /// 3: binary fill, 4: legacy unquoted UTF-8 name opt-in (also a no-op).
    pub syntax_features: u32,
}

pub(super) enum Part<'a> {
    Text(&'a str),
    VmStepSpace,
    Symbol(&'a str),
    StringGroup,
    Quoted(&'a str),
    ByteString(&'a [u8]),
    Label(&'a str, bool),
    ShadowLabel(&'a str),
    LabelParameter(&'a Expr),
    Number(f64),
    Integer(i64),
    Child(&'a Expr),
    Fragment(&'a Expr),
    BoundAlternatives(&'a Expr, &'a str, usize, usize),
    QuotedReference(&'a Expr, Option<&'a str>),
    InfoSelector(&'a Expr),
    DurationChild(&'a Expr, super::literals::DurationRule),
    FinishDuration(&'a Expr, bool),
    Bindings(&'a [(String, Expr)], Option<&'a Expr>),
    Parameters(&'a Signature, &'a Expr),
    EndScope,
    Selector(&'a Selector),
    InfoLabels(&'a Selector),
    SelectorBody(&'a Selector),
    SelectorLabel(&'a str),
    SelectorInside(&'a Expr),
    SelectorFilter(&'a super::Extra),
    EndSelectorFilter,
    SelectorValue(&'a Expr),
    RestoreSelectorFilters,
    Matcher(&'a Matcher),
}

// Matchers are linked newest first. Check each earlier name against
// its successor while pushing the chain in reverse display order.
fn push_matchers<'a>(
    pending: &mut Vec<Part<'a>>,
    selector: &'a Selector,
    mode: Mode,
) -> Result<()> {
    let mut current = selector.matchers.as_deref();
    let mut next: Option<&[u8]> = None;
    while let Some(matcher) = current {
        if mode == Mode::MetricsQl && matcher.label.as_ref() == b"__name__" && matcher.op == "=" {
            if let Some(later) = next {
                super::selector::check_exact_name(&matcher.value, later)?;
            }
            next = Some(&matcher.value);
        }
        pending.push(Part::Matcher(matcher));
        current = matcher.previous.as_deref();
        if current.is_some() {
            pending.push(Part::Text(","));
        }
    }
    if let Some(later) = next {
        super::selector::check_exact_name(selector.name.as_bytes(), later)?;
    }
    Ok(())
}

pub(super) fn identifier_ref(reference: &Expr) -> Part<'_> {
    match super::syntax::selector_reference(reference) {
        Some(name) if super::templates::quoted_only(name) => {
            Part::QuotedReference(reference, Some(name))
        }
        _ => Part::Fragment(reference),
    }
}

fn identifier_ref_bytes(reference: &Expr) -> usize {
    match identifier_ref(reference) {
        Part::QuotedReference(_, Some(name)) => label_size(name, Mode::MetricsQl),
        _ => fragment_bytes(reference, reference.0.vm_output_bytes),
    }
}

fn labels<'a>(values: &'a [super::ModifierLabel], emit: &mut impl FnMut(Part<'a>)) {
    for (i, value) in values.iter().enumerate() {
        if i != 0 {
            emit(Part::Text(", "));
        }
        if let super::ModifierLabel::Parameter(reference) = value {
            emit(Part::LabelParameter(reference));
            continue;
        }
        let value = value.as_str();
        let quoted = ["inf", "nan", "without"]
            .iter()
            .any(|word| value.eq_ignore_ascii_case(word));
        emit(Part::Label(value, quoted));
    }
}

// VM unescapes identifiers separately from string values. A short escape
// such as '\n' names the letter n. Encode control characters as hex.
fn write_vm_identifier(s: &str, modifier: bool, out: &mut impl Write) -> fmt::Result {
    if identifier(s, false) {
        return out.write_str(s);
    }
    out.write_char('"')?;
    for (i, c) in s.chars().enumerate() {
        if modifier && i == 0 && c != ':' && !super::parser::names::start(c, true) {
            // The prefix must be an identifier start or one decoded escape.
            // VM reads exactly four hex digits. Its decoder maps an escaped
            // surrogate to U+FFFD but treats the escape for FFFD as invalid.
            match c {
                char::REPLACEMENT_CHARACTER => out.write_str("\\ud800")?,
                c if c as u32 <= 0xffff => write!(out, "\\u{:04x}", c as u32)?,
                _ => write!(out, "\\{c}")?,
            }
        } else if c.is_control() {
            write!(out, "\\u{:04x}", c as u32)?;
        } else {
            if matches!(c, '"' | '\\') {
                out.write_char('\\')?;
            }
            out.write_char(c)?;
        }
    }
    out.write_char('"')
}

pub(super) fn selector_label_sizes(name: &str) -> (usize, usize) {
    if identifier(name, false) {
        return (name.len(), name.len());
    }
    let mut vm = Count(0);
    write_vm_identifier(name, false, &mut vm).unwrap();
    (quote_len(name), vm.0)
}

fn write_selector_label(name: &str, mode: Mode, out: &mut String) {
    if mode == Mode::MetricsQl {
        write_vm_identifier(name, false, out).unwrap();
    } else if identifier(name, false) {
        out.push_str(name);
    } else {
        quote(name, out);
    }
}

fn label_size(s: &str, mode: Mode) -> usize {
    if identifier(s, false) {
        s.len()
    } else if mode == Mode::MetricsQl {
        let mut count = Count(0);
        write_vm_identifier(s, true, &mut count).unwrap();
        count.0
    } else if let Some(first) = s
        .chars()
        .next()
        .filter(|&c| c != ':' && c != '_' && !c.is_alphabetic())
    {
        quote_len(&s[first.len_utf8()..]) + if (first as u32) <= 0xffff { 6 } else { 10 }
    } else {
        quote_len(s)
    }
}

fn write_label(s: &str, out: &mut String, mode: Mode) -> Result<()> {
    if mode == Mode::MetricsQl {
        if s.chars()
            .next()
            .is_some_and(|c| c as u32 > 0xffff && !super::parser::names::printable(c))
        {
            return Err("unrepresentable first character in MetricsQL modifier label".into());
        }
        write_vm_identifier(s, true, out).unwrap();
    } else if identifier(s, false) {
        out.push_str(s);
    } else if let Some(first) = s
        .chars()
        .next()
        .filter(|&c| c != ':' && c != '_' && !c.is_alphabetic())
    {
        let start = out.len();
        quote(&s[first.len_utf8()..], out);
        let escaped = if (first as u32) <= 0xffff {
            format!("\\u{:04x}", first as u32)
        } else {
            format!("\\U{:08x}", first as u32)
        };
        out.insert_str(start + 1, &escaped);
    } else {
        quote(s, out);
    }
    Ok(())
}

fn arguments<'a>(values: &'a [Expr], emit: &mut impl FnMut(Part<'a>)) {
    for (i, value) in values.iter().enumerate() {
        if i != 0 {
            emit(Part::Text(", "));
        }
        emit(Part::Child(value));
    }
}

// A WITH body owns the rest of its expression. Delimit it before appending
// operators or rollups so a following sibling cannot enter the binding scope.
fn is_with(value: &Expr) -> bool {
    matches!(value.0.kind, Kind::Template(Template::With(..)))
}

// VM consumes a literal and following bare names as raw string fragments.
// Cache the two exposed ends so joining a shared subtree takes constant
// time. Only an escaped name in reach of a literal needs a new group.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct StringEdges {
    // Number of expression escapes omitted when the initial run of
    // bare names is consumed by VM's string-fragment parser.
    fragment_escapes: usize,
    names_only: bool,
    pub(super) raw_literal: bool,
    leading_escape: bool,
    trailing_literal: bool,
    trailing_with: bool,
    group_lhs: bool,
    group_rhs: bool,
}

impl StringEdges {
    fn of(expr: &Expr) -> Self {
        match &expr.0.kind {
            Kind::String(_) | Kind::ByteString(_) => Self {
                trailing_literal: true,
                raw_literal: true,
                ..Self::default()
            },
            Kind::Binary(b) => b.strings,
            Kind::Template(Template::With(..)) => Self {
                trailing_with: true,
                ..Self::default()
            },
            Kind::Template(Template::Reference(name, _, kind)) if !kind.is_call() => {
                let bare = super::parser::names::valid(name, true, true);
                Self {
                    fragment_escapes: usize::from(super::templates::numeric_keyword(name)),
                    names_only: bare,
                    leading_escape: !bare,
                    ..Self::default()
                }
            }
            _ => Self::default(),
        }
    }

    pub(super) fn grouped(self, rhs: &Expr) -> bool {
        self.group_lhs || self.group_rhs || ambiguous_operand(rhs, Position::Right)
    }

    pub(super) fn join(lhs: &Expr, rhs: &Expr, modified: bool) -> Self {
        let left = Self::of(lhs);
        let right = Self::of(rhs);
        // A modifier ends the raw string fragment before the right operand.
        let names_continue = !modified && left.names_only;
        let literal_continues = !modified && left.trailing_literal;
        let group_rhs = literal_continues && right.leading_escape;
        Self {
            fragment_escapes: if names_continue {
                left.fragment_escapes
                    .saturating_add(right.fragment_escapes)
                    .saturating_add(usize::from(
                        right.names_only && escape_operand(rhs, Position::Right, false),
                    ))
            } else {
                left.fragment_escapes
            },
            names_only: names_continue && right.names_only,
            raw_literal: !modified && left.raw_literal && (right.raw_literal || right.names_only),
            leading_escape: left.leading_escape || names_continue && right.leading_escape,
            trailing_literal: !group_rhs
                && (right.trailing_literal || right.names_only && literal_continues),
            // A terminal WITH may supply a raw string. Delimit the whole
            // left operand only when a following sibling would enter its scope.
            trailing_with: right.trailing_with && !group_rhs,
            group_lhs: left.trailing_with,
            group_rhs,
        }
    }
}

// A raw fragment such as "a" + "b" is a single primary in MetricsQL.
// An edit must not turn a suffix-bearing binary operation into that form.
pub(super) fn string_operation(expr: &Expr) -> bool {
    let child = match &expr.0.kind {
        Kind::Parenthesized(child) => child,
        _ => expr,
    };
    let Kind::Binary(binary) = &child.0.kind else {
        return false;
    };
    let rhs = &binary.rhs;
    let right = StringEdges::of(rhs);
    // Addition flattens. A raw run of literal fragments is still one
    // operand. Another exposed operation would take the suffix instead.
    if exposed_addition(rhs) && !right.raw_literal {
        return false;
    }
    if !matches!(expr.0.kind, Kind::Parenthesized(_)) {
        let takes_suffix = match &rhs.0.kind {
            Kind::Parenthesized(inner) => {
                exposed_addition(inner) && !StringEdges::of(inner).raw_literal
            }
            _ => rhs.template_suffix_target() || is_with(rhs),
        };
        if takes_suffix {
            return false;
        }
    }
    // The left literal must not absorb the operator into its own fragment.
    binary.modified()
        || !StringEdges::of(&binary.lhs).trailing_literal
        || !(right.raw_literal || right.names_only)
}

pub(super) fn exposed_addition(expr: &Expr) -> bool {
    matches!(expr.0.kind, Kind::Binary(_))
        || matches!(&expr.0.kind, Kind::KeepNames(child) if matches!(child.0.kind, Kind::Binary(_)))
}

fn fragment_bytes(expr: &Expr, bytes: usize) -> usize {
    if bytes == usize::MAX {
        return bytes;
    }
    bytes - StringEdges::of(expr).fragment_escapes
}

#[derive(Clone, Copy)]
enum Position {
    Left,
    Right,
    AfterJoin,
}

fn modifier_name(name: &str, position: Position) -> bool {
    !matches!(position, Position::Left)
        && ([
            "fill",
            "fill_left",
            "fill_right",
            "bool",
            "on",
            "ignoring",
            "group_left",
            "group_right",
        ]
        .iter()
        .any(|word| name.eq_ignore_ascii_case(word))
            || matches!(position, Position::AfterJoin) && name.eq_ignore_ascii_case("prefix"))
}

fn ambiguous_operand(value: &Expr, position: Position) -> bool {
    // Rollup suffixes leave the first token exposed, e.g. "or fill offset 1h".
    // Stop at an explicit group or any node that supplies its own leading token.
    let mut first = value;
    while let Kind::Extra(
        super::Extra::BoundRange(child, _)
        | super::Extra::BoundOffset(child, _)
        | super::Extra::At(child, _),
    )
    | Kind::Offset(child, _)
    | Kind::At(child, _)
    | Kind::Range(child, _)
    | Kind::Subquery {
        child,
        direct: true,
        ..
    }
    | Kind::KeepNames(child) = &first.0.kind
    {
        first = child;
    }
    // A bound selector starts with its symbol too, even before a rollup.
    if let Kind::Extra(super::Extra::BoundSelector(reference, _)) = &first.0.kind {
        first = reference;
    }
    // Only a call after an operator can be mistaken for a modifier.
    // Grouping a leading fill("b") in fill("b") + "c" would prevent VM
    // from substituting the concatenation into a string parameter.
    if !matches!(position, Position::Left) {
        while let Kind::Binary(binary) = &first.0.kind {
            if !binary.concatenation() {
                break;
            }
            first = &binary.lhs;
        }
    }
    match &first.0.kind {
        Kind::Template(Template::Reference(name, _, kind)) if kind.is_call() => {
            // A direct string reference can be escaped without grouping.
            (value.0.ty != Type::String || !matches!(value.0.kind, Kind::Template(_)))
                && modifier_name(name, position)
        }
        Kind::Template(Template::Reference(name, ..)) => {
            // A direct string can escape its name. A rollup exposes
            // that name through a non-string operand, so group the rollup.
            if first.0.ty == Type::String {
                value.0.ty != Type::String && modifier_name(name, position)
            } else {
                !identifier(name, true)
            }
        }
        _ => false,
    }
}

// The expression spelling may need an extra backslash on the RHS.
fn escape_operand(value: &Expr, position: Position, fragment: bool) -> bool {
    value.0.ty == Type::String
        && matches!(&value.0.kind, Kind::Template(Template::Reference(name, _, kind))
            if (!fragment || kind.is_call()) && modifier_name(name, position))
}

fn operand<'a>(
    value: &'a Expr,
    group: bool,
    position: Position,
    fragment: bool,
    emit: &mut impl FnMut(Part<'a>),
) {
    let ambiguous = ambiguous_operand(value, position);
    // VM resolves raw fragments before stripping parentheses. Escape
    // modifier-like names in operand position, but never in a bare fragment.
    if !group && escape_operand(value, position, fragment) {
        emit(Part::Text("\\"));
    }
    if group || ambiguous {
        emit(if value.0.ty == Type::String {
            Part::StringGroup
        } else {
            Part::Text("(")
        });
    }
    emit(if fragment {
        Part::Fragment(value)
    } else {
        Part::Child(value)
    });
    if group || ambiguous {
        emit(Part::Text(")"));
    }
}

// Keep a time modifier on the complete string operation, including
// any keep_metric_names suffix already attached to a grouped addition.
fn group_string_source(child: &Expr) -> bool {
    child.0.ty == Type::String && matches!(child.0.kind, Kind::Binary(_) | Kind::KeepNames(_))
}

pub(super) fn range_parts<'a>(child: &'a Expr, window: Part<'a>, emit: &mut impl FnMut(Part<'a>)) {
    use Part::*;

    // VM ranges on expressions are implicit subqueries. Delimit the
    // complete target, including unary and already time-shifted nodes.
    let grouped = matches!(
        child.0.kind,
        Kind::Unary(..)
            | Kind::Range(..)
            | Kind::Subquery { .. }
            | Kind::Extra(super::Extra::BoundRange(..))
            | Kind::Offset(..)
            | Kind::At(..)
            | Kind::Extra(super::Extra::BoundOffset(..) | super::Extra::At(..))
    ) || matches!(child.0.kind, Kind::Number(n) if n.is_sign_negative())
        || group_string_source(child)
        || is_with(child);
    if grouped {
        emit(Text("("));
    }
    emit(Child(child));
    if grouped {
        emit(Text(")"));
    }
    emit(Text("["));
    emit(window);
    emit(Text("]"));
}

pub(super) fn time_target<'a>(child: &'a Expr, emit: &mut impl FnMut(Part<'a>)) {
    use Part::*;

    let grouped = matches!(child.0.kind, Kind::Unary(..))
        || matches!(child.0.kind, Kind::Number(n) if n.is_sign_negative())
        || group_string_source(child)
        || is_with(child);
    if grouped {
        emit(Text("("));
    }
    emit(Child(child));
    if grouped {
        emit(Text(")"));
    }
}

pub(super) fn offset_parts<'a>(child: &'a Expr, window: Part<'a>, emit: &mut impl FnMut(Part<'a>)) {
    use Part::*;
    time_target(child, emit);
    emit(Text(" offset "));
    emit(window);
}

fn modifiers<'a>(binary: &'a super::Binary, mut emit: impl FnMut(Part<'a>)) -> Position {
    use Part::*;
    if binary.return_bool {
        emit(Text(" bool"));
    }
    for (name, values) in [binary.matching.as_deref(), binary.grouping.as_deref()]
        .into_iter()
        .flatten()
    {
        emit(Text(" "));
        emit(Text(name));
        emit(Text(" ("));
        if name.starts_with("group_") && binary.extra.as_ref().is_some_and(|x| x.copy_all) {
            emit(Text("*"));
        } else {
            labels(values, &mut emit);
        }
        emit(Text(")"));
    }
    if let Some(extra) = &binary.extra {
        if let Some(prefix) = &extra.prefix {
            emit(Text(" prefix "));
            match prefix {
                super::JoinPrefix::Literal(s) => emit(Quoted(s)),
                super::JoinPrefix::Expression(expr) => {
                    emit(Fragment(expr));
                    // A final + name followed by ( or { starts the RHS
                    // in VM. A literal terminator keeps the name inside
                    // the prefix even if an edit changes the RHS shape.
                    if matches!(&expr.0.kind, Kind::Binary(b) if !matches!(b.rhs.0.kind, Kind::String(_) | Kind::ByteString(_)))
                    {
                        emit(Text(" + \"\""));
                    }
                }
            }
        }
        for (name, value) in extra.fills() {
            if let Some(value) = value {
                emit(Text(" "));
                emit(Text(name));
                emit(Text("("));
                emit(Number(value));
                emit(Text(")"));
            }
        }
    }
    emit(Text(" "));
    if binary.grouping.is_some()
        && binary
            .extra
            .as_ref()
            .is_none_or(|extra| extra.prefix.is_none())
    {
        Position::AfterJoin
    } else {
        Position::Right
    }
}

fn parts<'a>(kind: &'a Kind, mode: Mode, fragment: bool, mut emit: impl FnMut(Part<'a>)) {
    use Part::*;
    match kind {
        Kind::Template(Template::Reference(name, _, kind))
            if fragment && !kind.is_call() && super::templates::numeric_keyword(name) =>
        {
            emit(Symbol(name))
        }
        Kind::Template(template) => template.parts(&mut emit),
        Kind::Extra(extra) => extra.parts(&mut emit),
        Kind::Selector(selector) => emit(Selector(selector)),
        Kind::Number(number) => emit(Number(*number)),
        Kind::String(value) => emit(Quoted(value)),
        Kind::ByteString(value) => emit(ByteString(value)),
        Kind::Tuple(values) => {
            emit(Text("("));
            arguments(values, &mut emit);
            emit(Text(")"));
        }
        Kind::Parenthesized(child) => {
            emit(Text("("));
            emit(Child(child));
            emit(Text(")"));
        }
        Kind::Range(child, window) => range_parts(child, Text(window), &mut emit),
        Kind::Call(name, args) => {
            emit(Text(name));
            emit(Text("("));
            if name == "histogram_quantiles" && mode == Mode::PromQl && args[0].0.ty == Type::String
            {
                emit(Child(args.last().unwrap()));
                emit(Text(", "));
                arguments(&args[..args.len() - 1], &mut emit);
            } else if name == "info" && args.len() == 2 {
                emit(Child(&args[0]));
                emit(Text(", "));
                emit(Part::InfoSelector(&args[1]));
            } else {
                arguments(args, &mut emit);
            }
            emit(Text(")"));
        }
        Kind::Aggregate(name, args, grouped, without) => {
            emit(Text(name));
            if let Some(grouped) = grouped {
                emit(Text(if *without { " without (" } else { " by (" }));
                labels(grouped, &mut emit);
                emit(Text(")"));
            }
            emit(Text(" ("));
            arguments(args, &mut emit);
            emit(Text(")"));
        }
        Kind::Binary(binary) => {
            if binary.concatenation() {
                // String concatenations flatten, so either side may acquire
                // a following sibling when nested inside another concatenation.
                let left = StringEdges::of(&binary.lhs);
                operand(
                    &binary.lhs,
                    binary.strings.group_lhs,
                    Position::Left,
                    fragment,
                    &mut emit,
                );
                emit(Text(" +"));
                let position = modifiers(binary, &mut emit);
                operand(
                    &binary.rhs,
                    binary.strings.group_rhs,
                    position,
                    !binary.modified()
                        && !binary.strings.group_rhs
                        && (left.trailing_literal || fragment && left.names_only),
                    &mut emit,
                );
                return;
            }
            emit(Text("("));
            // MetricsQL lowers unary minus to `0 - value`. Multiplicative
            // operators would otherwise be absorbed into that subtraction.
            // Use the same harmless grouping in PromQL so the shared cached
            // output-byte count remains exact in both dialects.
            let protect_sign = matches!(binary.op.as_str(), "^" | "*" | "/" | "%" | "atan2")
                && (matches!(binary.lhs.0.kind, Kind::Unary(..))
                    || matches!(binary.lhs.0.kind, Kind::Number(n) if n.is_sign_negative()));
            // A parenthesized computed offset greedily consumes following
            // duration arithmetic in PromQL. Isolate the whole left operand.
            let protect_offset = matches!(
                &binary.lhs.0.kind,
                Kind::Extra(super::Extra::Offset(..))
            ) || matches!(&binary.lhs.0.kind, Kind::At(child, _) if matches!(child.0.kind, Kind::Extra(super::Extra::Offset(..))));
            let group_left = protect_sign
                || protect_offset
                || is_with(&binary.lhs)
                // A flattened addition must stay together before a product.
                || binary.lhs.0.ty == Type::String && exposed_addition(&binary.lhs);
            operand(&binary.lhs, group_left, Position::Left, false, &mut emit);
            emit(Text(" "));
            emit(Text(&binary.op));
            let position = modifiers(binary, &mut emit);
            // A literal-led string consumes a following bare name as a
            // fragment. Delimit the vector operand even after replacement.
            // A bare string reference after vector + can also start a
            // modifier. Keep literal-led string concatenation unchanged.
            let protect_rhs = binary.lhs.0.ty == Type::String && binary.rhs.0.ty != Type::String
                || binary.rhs.0.ty == Type::String
                    && (exposed_addition(&binary.rhs)
                        || match &binary.rhs.0.kind {
                            Kind::Template(Template::Reference(name, ..)) => {
                                ["bool", "on", "ignoring"]
                                    .iter()
                                    .any(|keyword| name.eq_ignore_ascii_case(keyword))
                            }
                            _ => false,
                        });
            operand(&binary.rhs, protect_rhs, position, false, &mut emit);
            emit(Text(")"));
        }
        Kind::KeepNames(child) => {
            // A binary child already emits parentheses. A negation needs
            // its own pair so the suffix cannot attach to an outer binary.
            if matches!(child.0.kind, Kind::Unary(..)) {
                emit(Text("("));
                emit(Child(child));
                emit(Text(")"));
            } else {
                emit(Child(child));
            }
            emit(Text(" keep_metric_names"));
        }
        Kind::Unary(sign, child) => {
            emit(Text(sign));
            // WITH keeps string groups. Reuse a group on the next parse.
            if child.0.ty == Type::String && matches!(child.0.kind, Kind::Parenthesized(_)) {
                emit(Child(child));
            } else {
                emit(Text("("));
                emit(Child(child));
                emit(Text(")"));
            }
        }
        Kind::Subquery {
            child,
            window,
            step,
            direct,
        } => {
            let wrap = !direct && !matches!(child.0.kind, Kind::Parenthesized(_));
            if wrap {
                emit(Text("("));
            }
            emit(Child(child));
            if wrap {
                emit(Text(")"));
            }
            emit(Text("["));
            emit(window.part());
            emit(Text(":"));
            if mode == Mode::MetricsQl && step.needs_vm_separator() {
                emit(VmStepSpace);
            }
            emit(step.part());
            emit(Text("]"));
        }
        Kind::Offset(child, window) => offset_parts(child, Text(window), &mut emit),
        Kind::At(child, value) => {
            time_target(child, &mut emit);
            emit(Text(" @ "));
            emit(Text(value));
        }
    }
}

// Names enter the AST decoded. Encode every punctuation character that
// could split a binding or change the structure of a reference.
fn symbol(name: &str, out: &mut impl Write) -> fmt::Result {
    for (i, c) in name.chars().enumerate() {
        let bare = if i == 0 {
            super::parser::names::start(c, true)
        } else {
            super::parser::names::continuation(c, true)
        };
        if c == char::REPLACEMENT_CHARACTER {
            out.write_str("\\ud800")?;
            continue;
        }
        if !super::parser::names::printable(c) {
            write!(out, "\\u{:04x}", c as u32)?;
            continue;
        }
        if c != ':' && !bare {
            out.write_char('\\')?;
        }
        out.write_char(c)?;
    }
    Ok(())
}

struct Count(usize);
impl Write for Count {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0 = self.0.saturating_add(s.len());
        Ok(())
    }
}

pub(super) fn complexity(kind: &Kind) -> (Complexity, usize) {
    // The toolchain and pinned Unicode tables can disagree in either
    // direction. Count both renderings in the same pass over immediate children.
    let mut vm_output_bytes = 0usize;
    let mut cost = Complexity {
        output_bytes: 0,
        expanded_nodes: 1,
    };
    parts(kind, Mode::MetricsQl, false, |part| {
        let mut vm_bytes = None;
        let (bytes, nodes) = match part {
            Part::Bindings(..)
            | Part::FinishDuration(..)
            | Part::Parameters(..)
            | Part::EndScope
            | Part::EndSelectorFilter => (0, 0),
            Part::SelectorFilter(super::Extra::FilterRef(source, reference, count)) => {
                let (_, empty) = super::syntax::selector_counts(source).unwrap();
                let bytes = identifier_ref_bytes(reference).saturating_mul(*count);
                (bytes.saturating_add(count.saturating_sub(empty)), *count)
            }
            Part::SelectorFilter(super::Extra::Matcher(source, label, op, value, count, _)) => {
                let (_, empty) = super::syntax::selector_counts(source).unwrap();
                let (prom_label, vm_label) = selector_label_sizes(label);
                let size = |label_bytes: usize, value_bytes| {
                    label_bytes
                        .saturating_add(op.len())
                        .saturating_add(value_bytes)
                        .saturating_mul(*count)
                        .saturating_add(count.saturating_sub(empty))
                };
                vm_bytes = Some(size(
                    vm_label,
                    fragment_bytes(value, value.0.vm_output_bytes),
                ));
                (
                    size(
                        prom_label,
                        fragment_bytes(value, value.0.complexity.output_bytes),
                    ),
                    value.0.complexity.expanded_nodes.saturating_mul(*count),
                )
            }
            Part::SelectorFilter(_) => unreachable!(),
            Part::Symbol(s) => {
                let mut count = Count(0);
                symbol(s, &mut count).unwrap();
                (count.0, 0)
            }
            Part::Text(s) => (s.len(), 0),
            Part::VmStepSpace => {
                vm_bytes = Some(1);
                (0, 0)
            }
            Part::StringGroup => (1, 0),
            Part::Quoted(s) => (quote_len(s), 0),
            Part::ByteString(bytes) => (byte_string_len(bytes), 0),
            Part::Label(s, true) => (quote_len(s), 0),
            Part::Label(s, false) | Part::ShadowLabel(s) => {
                vm_bytes = Some(label_size(s, Mode::MetricsQl));
                (label_size(s, Mode::PromQl), 0)
            }
            Part::Integer(n) => (n.checked_ilog10().unwrap_or(0) as usize + 1, 0),
            Part::Number(n) => {
                let mut count = Count(0);
                write!(count, "{n}").unwrap();
                (count.0, 0)
            }
            Part::LabelParameter(child) => (
                identifier_ref_bytes(child),
                child.0.complexity.expanded_nodes,
            ),
            Part::QuotedReference(child, _) => (0, child.0.complexity.expanded_nodes),
            Part::Fragment(child) => {
                vm_bytes = Some(fragment_bytes(child, child.0.vm_output_bytes));
                (
                    fragment_bytes(child, child.0.complexity.output_bytes),
                    child.0.complexity.expanded_nodes,
                )
            }
            Part::Child(child)
            | Part::InfoSelector(child)
            | Part::DurationChild(child, _)
            | Part::SelectorValue(child) => {
                vm_bytes = Some(child.0.vm_output_bytes);
                (
                    child.0.complexity.output_bytes,
                    child.0.complexity.expanded_nodes,
                )
            }
            Part::BoundAlternatives(child, name, copies, commas) => {
                let extra = "__name__="
                    .len()
                    .saturating_add(quote_len(name))
                    .saturating_mul(copies)
                    .saturating_add(commas);
                vm_bytes = Some(child.0.vm_output_bytes.saturating_add(extra));
                (
                    child.0.complexity.output_bytes.saturating_add(extra),
                    child.0.complexity.expanded_nodes,
                )
            }
            Part::SelectorInside(expr) => match &expr.0.kind {
                Kind::Selector(s) => {
                    vm_bytes = Some(s.body_bytes(Mode::MetricsQl));
                    (
                        s.body_bytes(Mode::PromQl),
                        s.matchers.as_ref().map_or(0, |m| m.count).saturating_add(1),
                    )
                }
                _ => {
                    vm_bytes = Some(expr.0.vm_output_bytes.saturating_sub(2));
                    (
                        expr.0.complexity.output_bytes.saturating_sub(2),
                        expr.0.complexity.expanded_nodes,
                    )
                }
            },
            Part::SelectorBody(selector) => {
                vm_bytes = Some(selector.body_bytes(Mode::MetricsQl));
                (
                    selector.body_bytes(Mode::PromQl),
                    selector
                        .matchers
                        .as_ref()
                        .map_or(0, |m| m.count)
                        .saturating_add(1),
                )
            }
            Part::Selector(selector) | Part::InfoLabels(selector) => {
                vm_bytes = Some(selector.output_bytes(Mode::MetricsQl));
                (
                    selector.output_bytes(Mode::PromQl),
                    selector.matchers.as_ref().map_or(0, |m| m.count),
                )
            }
            Part::SelectorLabel(_) => unreachable!("included in selector filter cost"),
            Part::Matcher(_) => unreachable!("matcher frames are emitted only by the renderer"),
            Part::RestoreSelectorFilters => {
                unreachable!("filter frames are emitted only by the renderer")
            }
        };
        vm_output_bytes = vm_output_bytes.saturating_add(vm_bytes.unwrap_or(bytes));
        cost.output_bytes = cost.output_bytes.saturating_add(bytes);
        cost.expanded_nodes = cost.expanded_nodes.saturating_add(nodes);
    });
    (cost, vm_output_bytes)
}

pub(super) fn build(root: &Expr, mode: Mode, options: BuildOptions) -> Result<String> {
    build_observed(root, mode, options, |_, _| Ok(()))
}

pub(super) fn checked_complexity(
    root: &Expr,
    mode: Mode,
    limits: BuildLimits,
) -> Result<Complexity> {
    let cost = root.complexity_for(mode);
    if cost.output_bytes > limits.max_output_bytes {
        return Err(format!(
            "query output exceeds max_output_bytes ({})",
            limits.max_output_bytes
        ));
    }
    if cost.expanded_nodes > limits.max_expanded_nodes {
        return Err(format!(
            "query expansion exceeds max_expanded_nodes ({})",
            limits.max_expanded_nodes
        ));
    }
    Ok(cost)
}

pub(super) fn build_observed(
    root: &Expr,
    mode: Mode,
    options: BuildOptions,
    observe: impl FnMut(&Expr, usize) -> Result<()>,
) -> Result<String> {
    let mut budget = super::parser::regex::Budget::new(options.limits.max_output_bytes, usize::MAX);
    emit(
        root,
        mode,
        options,
        Validation::Strict,
        observe,
        &mut budget,
    )
}

impl Expr {
    /// Serialize the editable MetricsQL source without expanding WITH.
    /// Use build for the strict, execution-facing contract.
    pub fn render_metricsql_source(&self, options: BuildOptions) -> Result<String> {
        let mut budget =
            super::parser::regex::Budget::new(options.limits.max_output_bytes, usize::MAX);
        emit(
            self,
            Mode::MetricsQl,
            options,
            Validation::Source,
            |_, _| Ok(()),
            &mut budget,
        )
    }
}

pub(super) fn emit(
    root: &Expr,
    mode: Mode,
    options: BuildOptions,
    validation: Validation,
    observe: impl FnMut(&Expr, usize) -> Result<()>,
    budget: &mut super::parser::regex::Budget,
) -> Result<String> {
    emit_checked(
        root,
        mode,
        options,
        TypeChecks::new(validation),
        observe,
        budget,
        &mut None,
    )
}

// The batch API requires explicit lexical references. Existing single-path
// and builder operations allow bare selectors in untyped value-only scopes.
pub(super) fn validate_rewrite(
    root: &Expr,
    mode: Mode,
    options: BuildOptions,
    validation: Validation,
) -> Result<()> {
    let mut budget = super::parser::regex::Budget::new(options.limits.max_output_bytes, usize::MAX);
    let mut checks = TypeChecks::new(validation);
    checks.explicit_references = true;
    emit_checked(
        root,
        mode,
        options,
        checks,
        |_, _| Ok(()),
        &mut budget,
        &mut None,
    )
    .map(drop)
}

pub(super) fn emit_checked<'a>(
    root: &'a Expr,
    mode: Mode,
    options: BuildOptions,
    mut checks: TypeChecks<'a>,
    mut observe: impl FnMut(&Expr, usize) -> Result<()>,
    budget: &mut super::parser::regex::Budget,
    rejected: &mut Option<(&'static str, &'a Expr)>,
) -> Result<String> {
    let validation = checks.validation;
    let limits = options.limits;
    let cost = checked_complexity(root, mode, limits)?;
    let mut out = String::new();
    out.try_reserve_exact(cost.output_bytes)
        .map_err(|_| "unable to reserve query output")?;
    let mut pending = vec![Part::Child(root)];
    let mut duration_values = Vec::new();
    let mut scopes = Vec::new();
    let mut selector_filters = Vec::new();
    // Keep the selector context out of every Part. Its stack only grows
    // when a matcher contains an expression that can enter a selector.
    let mut saved_filters = Vec::new();
    let mut capture = super::syntax::FilterCapture::default();
    while let Some(part) = pending.pop() {
        match part {
            Part::FinishDuration(expr, root) => {
                super::literals::finish_duration(expr, root, &mut duration_values)?;
            }
            Part::SelectorFilter(filter) => {
                if let super::Extra::Matcher(_, label, op, value, _, origin) = filter {
                    if label == "__name__" && *op != "=" {
                        checks.note_name_filter(&scopes);
                    }
                    if label == "__name__"
                        && *op == "="
                        && (*origin == super::syntax::MatcherMode::Expression
                            || *origin == super::syntax::MatcherMode::Bound
                                && matches!(value.0.kind, Kind::String(_)))
                    {
                        checks.metric_name(&scopes, value)?;
                    }
                    // A builder may supply the regex as an expression too.
                    // Validate the combined fragments on every edited build.
                    if *origin == super::syntax::MatcherMode::Bound || matches!(*op, "=~" | "!~") {
                        checks.matcher_value(&scopes, value, Some(op), budget)?;
                    }
                }
                if let super::Extra::FilterRef(_, reference, _) = filter {
                    checks.filter_reference(&scopes, reference)?;
                }
                selector_filters.push(filter);
            }
            Part::EndSelectorFilter => {
                selector_filters.pop();
            }
            Part::SelectorValue(value) => {
                // Isolate computed values from the outer selector. The saved
                // context also marks the matcher boundary during traversal.
                let leaf = matches!(value.0.kind, Kind::String(_) | Kind::ByteString(_))
                    || matches!(&value.0.kind, Kind::Template(Template::Reference(_, args, _)) if args.is_empty());
                if !leaf {
                    saved_filters.push((
                        std::mem::take(&mut selector_filters),
                        std::mem::take(&mut capture),
                    ));
                    pending.push(Part::RestoreSelectorFilters);
                }
                pending.push(Part::Fragment(value));
            }
            Part::RestoreSelectorFilters => {
                (selector_filters, capture) = saved_filters.pop().expect("paired selector context");
            }
            Part::Bindings(bindings, owner) => {
                scopes.push(super::templates::Scope::Bindings(bindings, owner))
            }
            Part::Parameters(params, definition) => {
                params.check_forwarded(&scopes, budget)?;
                checks.parameters(params)?;
                scopes.push(super::templates::Scope::Parameters(params, definition));
            }
            Part::EndScope => {
                scopes.pop();
            }
            Part::Symbol(s) => symbol(s, &mut out).unwrap(),
            Part::Text(s) => out.push_str(s),
            Part::VmStepSpace => out.push(' '),
            Part::StringGroup => {
                checks.saw_string_group = true;
                out.push('(');
            }
            Part::Quoted(s) => quote(s, &mut out),
            Part::SelectorLabel(name) => write_selector_label(name, mode, &mut out),
            Part::ByteString(bytes) => quote_bytes(bytes, &mut out),
            Part::LabelParameter(reference) => {
                checks.label_parameter(&scopes, reference)?;
                checks.substitutions.label_parameter = true;
                pending.push(identifier_ref(reference));
            }
            Part::Label(s, quoted) => {
                if !scopes.is_empty() {
                    checks.substitutions.observe(s);
                    checks.check_capture(&scopes, s, false)?;
                }
                if quoted {
                    quote(s, &mut out);
                } else {
                    write_label(s, &mut out, mode)?;
                }
            }
            Part::ShadowLabel(s) => write_label(s, &mut out, mode)?,
            Part::Integer(n) => write!(out, "{n}").unwrap(),
            Part::Number(n) => write!(out, "{n}").unwrap(),
            Part::Selector(selector) | Part::InfoLabels(selector) => {
                checks.check_capture(&scopes, &selector.name, false)?;
                if mode == Mode::PromQl
                    && !matches!(part, Part::InfoLabels(_))
                    && !selector.prom_valid()
                {
                    return Err(
                        "PromQL selectors require a metric or a matcher that excludes empty values"
                            .into(),
                    );
                }
                let bare = !selector.name.is_empty()
                    && identifier(&selector.name, true)
                    && !(mode == Mode::PromQl && selector.has_name_filter());
                if bare {
                    out.push_str(&selector.name);
                } else {
                    out.push('{');
                    if !selector.name.is_empty() {
                        out.push_str("__name__=");
                        quote(&selector.name, &mut out);
                        if selector.matchers.is_some() {
                            out.push(',');
                        }
                    }
                }
                if selector.matchers.is_some() {
                    if bare {
                        out.push('{');
                    }
                    pending.push(Part::Text("}"));
                    push_matchers(&mut pending, selector, mode)?;
                } else if !bare {
                    out.push('}');
                }
            }
            Part::SelectorInside(expr) => match &expr.0.kind {
                Kind::Selector(s) => {
                    super::syntax::check_bound_names(
                        s,
                        &selector_filters,
                        &scopes,
                        budget,
                        &mut checks,
                        &mut capture,
                    )?;
                    let start = pending.len();
                    pending.push(Part::SelectorBody(s));
                    let mut nonempty = !s.name.is_empty() || s.matchers.is_some();
                    if let Some(name) = capture.repeated_name {
                        out.push_str("__name__=");
                        quote(name, &mut out);
                        if nonempty {
                            out.push(',');
                        }
                        nonempty = true;
                    } else if !nonempty && selector_filters.is_empty() {
                        let name = capture
                            .fallback
                            .ok_or("empty selector alternative requires a WITH metric reference")?;
                        out.push_str("__name__=");
                        quote(name, &mut out);
                    }
                    for filter in selector_filters.iter().rev() {
                        if nonempty {
                            pending.push(Part::Text(","));
                        }
                        filter.filter_parts(&mut |p| pending.push(p));
                        nonempty = true;
                    }
                    pending[start..].reverse();
                }
                Kind::Extra(extra) => {
                    let start = pending.len();
                    extra.matcher_parts(&mut |p| pending.push(p));
                    pending[start..].reverse();
                }
                _ => unreachable!(),
            },
            Part::SelectorBody(selector) => {
                checks.check_capture(&scopes, &selector.name, false)?;
                if !selector.name.is_empty() {
                    out.push_str("__name__=");
                    quote(&selector.name, &mut out);
                    if selector.matchers.is_some() {
                        out.push(',');
                    }
                }
                push_matchers(&mut pending, selector, mode)?;
            }
            Part::Matcher(matcher) => {
                let vm = mode == Mode::MetricsQl;
                let value = if vm && matches!(matcher.op, "=~" | "!~") {
                    Ok(super::parser::regex::pattern_text(&matcher.value)
                        .map_err(|(_, message)| message)?)
                } else {
                    std::str::from_utf8(&matcher.value)
                };
                if vm && matcher.label.as_ref() == b"__name__" {
                    if matcher.op == "=" {
                        // Invalid UTF-8 cannot name a WITH binding.
                        if let Ok(name) = value {
                            checks.check_capture(&scopes, name, false)?;
                        }
                    } else {
                        checks.note_name_filter(&scopes);
                    }
                }
                match std::str::from_utf8(&matcher.label) {
                    Ok(name) => write_selector_label(name, mode, &mut out),
                    Err(_) if mode == Mode::PromQl => quote_bytes(&matcher.label, &mut out),
                    _ => return Err("invalid MetricsQL selector label".into()),
                }
                out.push_str(matcher.op);
                match value {
                    Ok(text) => quote(text, &mut out),
                    Err(_) => quote_bytes(&matcher.value, &mut out),
                }
            }
            Part::Child(expr)
            | Part::Fragment(expr)
            | Part::QuotedReference(expr, _)
            | Part::BoundAlternatives(expr, ..)
            | Part::InfoSelector(expr)
            | Part::DurationChild(expr, _) => {
                let in_info = matches!(part, Part::InfoSelector(_));
                let duration = if let Part::DurationChild(_, rule) = part {
                    use super::literals::DurationRule;
                    super::literals::validate_duration_node(expr, rule)?;
                    if matches!(rule, DurationRule::Window | DurationRule::Term) {
                        pending.push(Part::FinishDuration(expr, rule == DurationRule::Window));
                        Some(DurationRule::Term)
                    } else {
                        Some(rule)
                    }
                } else {
                    None
                };
                observe(expr, out.len())?;
                match &expr.0.kind {
                    Kind::Offset(_, value) if mode == Mode::MetricsQl => {
                        // PromQL accepts unary signs. VM expects at most one
                        // leading minus followed by an unsigned duration token.
                        let token = value.strip_prefix('-').unwrap_or(value);
                        if token.starts_with(['+', '-'])
                            || !super::parser::vm_duration_literal(token)
                        {
                            return Err("invalid MetricsQL offset duration".into());
                        }
                    }
                    Kind::Parenthesized(_) if !saved_filters.is_empty() => {
                        return Err("a matcher value cannot contain parentheses".into());
                    }
                    Kind::Parenthesized(_) if expr.0.ty == Type::String && !scopes.is_empty() => {
                        checks.saw_string_group = true;
                    }
                    Kind::Extra(
                        super::Extra::Selectors(..)
                        | super::Extra::FilterRef(..)
                        | super::Extra::Matcher(..),
                    ) => {
                        let (branches, _) = super::syntax::selector_counts(expr).unwrap();
                        capture = super::syntax::FilterCapture::new(branches, expr, &scopes);
                    }
                    Kind::Subquery { window, step, .. } => {
                        for value in [window, step].into_iter().filter_map(|v| v.reference()) {
                            checks.duration_reference(&scopes, value)?;
                        }
                    }
                    Kind::Extra(
                        super::Extra::BoundRange(_, reference)
                        | super::Extra::BoundOffset(_, reference),
                    ) => {
                        checks.duration_reference(&scopes, reference)?;
                    }
                    Kind::Extra(super::Extra::BoundSelector(reference, filters)) => {
                        checks.bound_selector(&scopes, reference, filters)?;
                    }
                    Kind::Binary(binary) => {
                        if let Some(prefix) = binary.prefix_expr() {
                            checks.matcher_value(&scopes, prefix, None, budget)?;
                        }
                    }
                    Kind::Template(Template::Reference(_, _, kind))
                        if kind.is_call()
                            && (!saved_filters.is_empty() || !selector_filters.is_empty()) =>
                    {
                        return Err("bind a template call to a WITH name before using it in a matcher value".into());
                    }
                    // A parsed parameter moved into a builder matcher must
                    // still be a plain string fragment. A leaf uses the active
                    // selector stack, while a concatenation saves that stack.
                    Kind::Template(Template::Reference(
                        name,
                        _,
                        super::templates::ReferenceKind::ParsedValue,
                    )) if expr.0.ty == Type::String
                        && (!saved_filters.is_empty() || !selector_filters.is_empty())
                        && !super::parser::names::valid(name, true, true) =>
                    {
                        return Err("expected an unescaped WITH name in string fragment".into());
                    }
                    Kind::Template(Template::With(..)) if !saved_filters.is_empty() => {
                        return Err("a WITH block cannot appear inside a matcher value. Bind the string outside the selector and reference it by name".into());
                    }
                    Kind::Template(template) => {
                        template.check(expr.0.ty, &scopes, &mut checks, budget)?;
                        if matches!(part, Part::Fragment(_))
                            && expr.0.ty == Type::String
                            && matches!(template,Template::Reference(_, _, kind) if !kind.is_call())
                        {
                            checks.string_fragment(&scopes, expr, budget)?;
                        }
                    }
                    Kind::Aggregate(name, args, ..)
                        if validation == Validation::Strict
                            && super::aggregation::deferred_rank(name, args) =>
                    {
                        return Err(format!("invalid argument count for {name}"));
                    }
                    Kind::Call(name, _) | Kind::Aggregate(name, ..) => {
                        checks.check_capture(&scopes, name, true)?
                    }
                    Kind::At(_, value) => {
                        if let Some(name) = value.strip_suffix("()") {
                            checks.check_capture(&scopes, name, true)?;
                        }
                    }
                    _ => {}
                }
                if mode == Mode::PromQl && duration.is_none() && !options.experimental_functions {
                    if let Kind::Call(name, _) | Kind::Aggregate(name, _, _, _) = &expr.0.kind {
                        if super::functions::experimental(name) {
                            *rejected = Some(("promql.experimental_functions", expr));
                            return Err(format!("{name} requires experimental_functions=True and server --enable-feature=promql-experimental-functions"));
                        }
                    }
                }
                if let Some(required) = expr.0.required_mode {
                    if required != mode {
                        *rejected = Some(("query.dialect", expr));
                        return Err(match required {
                            Mode::MetricsQl => {
                                "MetricsQL-only operation cannot be built in PromQL mode"
                            }
                            Mode::PromQl => {
                                "PromQL-only operation cannot be built in MetricsQL mode"
                            }
                        }
                        .into());
                    }
                }
                if let Part::QuotedReference(_, name) = part {
                    if let Some(name) = name {
                        write_label(name, &mut out, mode)?;
                    }
                    continue;
                }
                if let Part::BoundAlternatives(_, name, ..) = part {
                    if super::templates::quoted_only(name) {
                        let (branches, _) = super::syntax::selector_counts(expr).unwrap();
                        capture = super::syntax::FilterCapture::new(branches, expr, &scopes);
                        capture.repeated_name = Some(name);
                        out.push('{');
                        pending.push(Part::Text("}"));
                        pending.push(Part::SelectorInside(expr));
                        continue;
                    }
                    capture.fallback = Some(name);
                }
                if let Kind::Binary(binary) = &expr.0.kind {
                    // The builder accepts either modifier order. Only a completed
                    // expression must pair a join with explicit vector matching.
                    if binary.grouping.is_some() && binary.matching.is_none() {
                        return Err("group_left and group_right require on or ignoring".into());
                    }
                    if mode == Mode::PromQl
                        && binary
                            .extra
                            .as_ref()
                            .is_some_and(|x| x.fill_left.is_some() || x.fill_right.is_some())
                        && options.syntax_features & 8 == 0
                    {
                        *rejected = Some(("promql.fill", expr));
                        return Err("fill requires features=('promql-binop-fill-modifiers',) and its server flag".into());
                    }
                    if mode == Mode::PromQl
                        && comparison(&binary.op)
                        && binary.lhs.0.ty == Type::Scalar
                        && binary.rhs.0.ty == Type::Scalar
                        && !binary.return_bool
                    {
                        return Err("scalar comparisons require bool in PromQL".into());
                    }
                }
                // VM would take an offset following @ -1 into the signed
                // timestamp. Move the two suffixes on the same rollup, after
                // visiting both nodes for validation, diagnostics and limits.
                let offset_first = mode == Mode::MetricsQl
                    && matches!(&expr.0.kind, Kind::At(_, at) if at.starts_with('-'))
                    && matches!(pending.last(), Some(Part::Text(" offset ")));
                let start = pending.len();
                let fragment = matches!(part, Part::Fragment(_));
                parts(&expr.0.kind, mode, fragment, |part| {
                    pending.push(if let Some(rule) = duration {
                        if let Part::Child(c) = part {
                            Part::DurationChild(c, rule)
                        } else {
                            part
                        }
                    } else if in_info {
                        if let Part::Selector(s) = part {
                            Part::InfoLabels(s)
                        } else {
                            part
                        }
                    } else {
                        part
                    })
                });
                pending[start..].reverse();
                if offset_first {
                    // Stack order: [window, " offset ", value, " @ ", target...].
                    pending[start - 2..start + 2].rotate_left(2);
                }
            }
        }
    }
    checks.finish(budget)?;
    debug_assert!(saved_filters.is_empty());
    debug_assert_eq!(out.len(), cost.output_bytes);
    Ok(out)
}
