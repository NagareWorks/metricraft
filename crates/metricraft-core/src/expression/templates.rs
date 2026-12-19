//! Lexically scoped MetricsQL WITH values and functions. All names are validated.
use super::render::Part;
use super::{Expr, Kind, Mode, Result, Type};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod capture;
mod matchers;
mod resolve;
pub(super) use matchers::names::Names;
mod signatures;

pub(super) fn default_template(name: &str) -> bool {
    matches!(name, "ru" | "ttf" | "range_median" | "alias")
}

impl Expr {
    // VM substitutes a template body without copying the call's suffix.
    // Keep its syntax, but never let an edit change whether it takes effect.
    pub(super) fn template_suffix_target(&self) -> bool {
        match &self.0.kind {
            Kind::Call(name, _) => default_template(name),
            Kind::Template(Template::Reference(_, _, kind)) => matches!(
                kind,
                ReferenceKind::InferredCall
                    | ReferenceKind::ValueCall
                    | ReferenceKind::DeferredCall
            ),
            _ => false,
        }
    }
}

/// Builder templates leave types open. Parsed templates keep the signature
/// of each observed call. One representative signature types the shared body.
#[derive(Debug)]
pub(super) struct Signature {
    names: Arc<Vec<String>>,
    types: Option<Vec<Type>>,
    variants: Option<Box<signatures::Calls>>,
}

impl Signature {
    pub(super) fn inferred(names: Vec<String>, types: Vec<Type>) -> Self {
        Self {
            names: names.into(),
            types: Some(types),
            variants: None,
        }
    }

    pub(super) fn parameters(&self) -> &[String] {
        &self.names
    }

    pub(super) fn arity(&self) -> usize {
        self.names.len()
    }

    pub(super) fn primary(&self, args: &[Expr]) -> bool {
        self.names.len() == args.len()
            && self
                .types
                .as_ref()
                .is_none_or(|types| types.iter().copied().eq(args.iter().map(|arg| arg.0.ty)))
    }

    pub(super) fn define(self: &Arc<Self>, body: Expr) -> Expr {
        let ty = body.0.ty;
        Expr::new(
            Kind::Template(Template::Definition(self.clone(), body)),
            ty,
            Some(Mode::MetricsQl),
        )
    }
}

// A builder binding can be rendered before a nested definition consumes it.
// Track dynamic uses across one outer WITH, in either order, without walking
// shared subtrees again or storing validation state on the AST.
#[derive(Default)]
pub(super) struct TypeChecks<'a> {
    pub(super) validation: super::Validation,
    inferred: bool,
    patterns: matchers::patterns::Patterns<'a>,
    deferred: HashSet<*const Expr>,
    inherited_alternatives: HashSet<*const Expr>,
    dynamic_names: HashSet<*const Expr>,
    dynamic_reference: Option<&'a str>,
    dynamic_call: Option<&'a str>,
    pub(super) substitutions: capture::Candidates<'a>,
    pub(super) explicit_references: bool,
    captured_metric: Option<&'a str>,
    unchecked_metric: bool,
    filtered_metric: bool,
    pub(super) saw_string_group: bool,
    checked_patterns: HashSet<&'a str>,
    checked_filters: HashSet<*const super::Node>,
    named_filters: HashSet<*const Expr>,
    propagation: matchers::propagation::Pending<'a>,
    filter_slots: HashMap<*const Expr, Vec<(&'a Expr, usize)>>,
    checked_labels: HashSet<*const super::Node>,
    checked_tuples: HashSet<*const super::Node>,
    // Key by declaration slot, not signature: two edited definitions can
    // share their signature but impose different constraints on arguments.
    argument_requirements: HashMap<(*const Expr, usize), matchers::Requirements>,
    // Builder parameters permit numeric scalar/vector substitution. Strings
    // must remain strings or a concatenation may turn into vector arithmetic.
    string_parameters: HashMap<(*const Expr, usize), bool>,
}

impl<'a> TypeChecks<'a> {
    pub(super) fn new(validation: super::Validation) -> Self {
        Self {
            validation,
            ..Self::default()
        }
    }

    pub(super) fn finish(&self, budget: &mut super::parser::regex::Budget) -> Result<()> {
        self.substitutions.finish(budget, self.validation)
    }

    pub(super) fn parameters(&mut self, params: &'a Signature) -> Result<()> {
        if params.types.is_some() {
            self.inferred = true;
            self.substitutions.parameters(&params.names);
        }
        self.validate()
    }

    pub(super) fn metric_name(&mut self, scopes: &[Scope<'a>], value: &'a Expr) -> Result<()> {
        if let Kind::String(name) = &value.0.kind {
            return self.check_capture(scopes, name, false);
        }
        // A literal with invalid UTF-8 cannot equal a WITH identifier.
        if matches!(value.0.kind, Kind::ByteString(_)) {
            return Ok(());
        }
        // Builder expressions have no parsed name constraints. Parsed
        // fragments are checked separately, once the arguments are known.
        if !scopes.is_empty() {
            self.unchecked_metric = true;
            self.validate()?;
        }
        Ok(())
    }

    // Declarations render before their users. Propagate unresolved calls to
    // each referring declaration without expanding a function or alias.
    fn use_binding(&mut self, scopes: &[Scope<'a>], value: &'a Expr) -> Result<()> {
        if self.deferred.contains(&(value as *const Expr)) {
            self.defer(scopes)?;
        }
        Ok(())
    }

    // A moved reference resolves in its destination scope. Check each
    // actual tuple once, whether supplied by a binding or a call argument.
    fn check_union(&mut self, value: &Expr) -> Result<()> {
        if self.checked_tuples.insert(Arc::as_ptr(&value.0)) && value.singleton_tuple().is_some() {
            return Err("a single parenthesized item is not a series union".into());
        }
        Ok(())
    }

    fn defer(&mut self, scopes: &[Scope<'a>]) -> Result<()> {
        for scope in scopes.iter().rev() {
            if let Scope::Bindings(_, Some(owner)) = scope {
                self.deferred.insert(*owner as *const Expr);
                return Ok(());
            }
        }
        Err("unknown MetricsQL function in a reachable expression".into())
    }

    fn validate(&self) -> Result<()> {
        // Batches require explicit references even in value-only WITH scopes.
        if self.inferred || self.filtered_metric || self.explicit_references {
            if self.unchecked_metric {
                return Err("computed metric name may capture a typed WITH binding".into());
            }
            if let Some(name) = self.captured_metric {
                return Err(format!("WITH binding would capture {name:?}"));
            }
        }
        if self.inferred {
            if let Some(name) = self.dynamic_call {
                return Err(format!("template call {name:?} needs a typed signature"));
            }
            if let Some(name) = self.dynamic_reference {
                return Err(format!("reference {name:?} has the wrong declared type"));
            }
        }
        Ok(())
    }
}

// A parsed call requires a typed definition even after it is detached,
// edited, or rebound by the builder.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct AggregateModifiers {
    pub(super) grouping: Option<(bool, Vec<String>)>,
    pub(super) limit: Option<i64>,
    pub(super) called: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ReferenceKind {
    Value,
    ParsedValue,
    Call,
    InferredCall,
    // Keep the parentheses when a suffix follows a value or parameter call.
    ValueCall,
    DeferredCall,
    Aggregate(Arc<AggregateModifiers>),
}

impl ReferenceKind {
    fn requires_call(&self) -> bool {
        match self {
            Self::Aggregate(modifiers) => modifiers.called,
            Self::ValueCall => false,
            _ => self.is_call(),
        }
    }

    pub(super) fn is_call(&self) -> bool {
        matches!(
            self,
            Self::Call
                | Self::InferredCall
                | Self::ValueCall
                | Self::DeferredCall
                | Self::Aggregate(_)
        )
    }

    pub(super) fn reference(self, name: &str, args: Vec<Expr>, ty: Type) -> Expr {
        Expr::new(
            Kind::Template(Template::Reference(name.to_owned(), args, self)),
            ty,
            Some(Mode::MetricsQl),
        )
    }
}

#[derive(Debug)]
pub(super) enum Template {
    Reference(String, Vec<Expr>, ReferenceKind),
    Definition(Arc<Signature>, Expr),
    With(Vec<(String, Expr)>, Expr),
}

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Bindings(&'a [(String, Expr)], Option<&'a Expr>),
    Parameters(&'a Signature, &'a Expr),
}

impl<'a> Scope<'a> {
    pub(super) fn parameterized(&self) -> bool {
        matches!(self, Self::Parameters(sig, _) if !sig.names.is_empty())
    }

    fn declaration(&self) -> Option<&'a Expr> {
        match self {
            Self::Bindings(_, owner) => *owner,
            Self::Parameters(sig, decl) if sig.names.is_empty() => Some(decl),
            _ => None,
        }
    }
}

// VM looks up exact metric names again after expanding a filter list.
pub(super) fn metric_binding<'a>(scopes: &[Scope<'a>], name: &str) -> Option<&'a Expr> {
    for scope in scopes.iter().rev() {
        match scope {
            Scope::Parameters(params, decl) if params.names.iter().any(|p| p == name) => {
                return Some(decl)
            }
            Scope::Bindings(values, _) => {
                if let Some((_, value)) = values.iter().rev().find(|(key, _)| key == name) {
                    return (!matches!(&value.0.kind, Kind::Template(Template::Definition(sig, _)) if !sig.names.is_empty())).then_some(value);
                }
            }
            _ => {}
        }
    }
    None
}

// A selector or built-in introduced by an edit must not silently change
// into a template reference when VM parses the emitted text.
impl<'a> TypeChecks<'a> {
    pub(super) fn check_capture(
        &mut self,
        scopes: &[Scope<'a>],
        name: &'a str,
        call: bool,
    ) -> Result<()> {
        if scopes.is_empty() || name.is_empty() {
            return Ok(());
        }
        if call {
            if super::clock_name(name) && metric_binding(scopes, name).is_some() {
                return Err(format!("WITH binding would capture {name:?}"));
            }
            self.substitutions.observe(name);
        }
        for scope in scopes.iter().rev() {
            match scope {
                Scope::Parameters(params, _) if params.names.iter().any(|p| p == name) => {
                    if params.types.is_some() {
                        return Err(format!("WITH parameter would capture {name:?}"));
                    }
                    if !call {
                        self.captured_metric = Some(name);
                        return self.validate();
                    }
                    return Ok(());
                }
                Scope::Bindings(values, _) => {
                    if let Some((_, value)) = values.iter().rev().find(|(key, _)| key == name) {
                        if !call
                            && matches!(&value.0.kind, Kind::Template(Template::Definition(sig, _)) if !sig.names.is_empty())
                        {
                            return Ok(());
                        }
                        self.use_binding(scopes, value)?;
                        if call {
                            return Err(format!("WITH binding would capture {name:?}"));
                        }
                        self.captured_metric = Some(name);
                        return self.validate();
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

// Numeric keywords are ordinary identifiers in WITH declarations, raw
// string fragments and durations. An expression needs an escaped reference.
pub(super) fn numeric_keyword(name: &str) -> bool {
    name.eq_ignore_ascii_case("inf") || name.eq_ignore_ascii_case("nan")
}

// VM accepts these runes inside quoted parameter identifiers. They have
// no bare spelling because the identifier lexer reads only four hex digits.
pub(super) fn quoted_only(name: &str) -> bool {
    !name.is_ascii()
        && name
            .chars()
            .any(|c| c as u32 > 0xffff && !super::parser::names::printable(c))
}

pub(super) fn symbol(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
        && !matches!(
            name,
            "with" | "WITH" | "on" | "ignoring" | "bool" | "group_left" | "group_right"
        )
}

impl Expr {
    /// Local traversal role. Classifying a reference never copies its name.
    pub fn template_role(&self) -> &'static str {
        match &self.0.kind {
            Kind::Template(Template::With(..)) => "with",
            Kind::Template(Template::Definition(s, _)) if s.types.is_some() => "typed_parameters",
            Kind::Template(Template::Definition(..)) => "parameters",
            Kind::Template(Template::Reference(_, _, ReferenceKind::DeferredCall)) => "unbound",
            Kind::Template(Template::Reference(_, _, kind)) if kind.requires_call() => "call",
            Kind::Template(Template::Reference(..)) => "value",
            _ => "none",
        }
    }

    /// JSON quoting preserves every decoded reference name across the C boundary.
    pub fn reference_name_json(&self) -> Result<String> {
        let Kind::Template(Template::Reference(name, ..)) = &self.0.kind else {
            return Err("expected a template reference".into());
        };
        let mut text = String::new();
        super::quote(name, &mut text);
        Ok(text)
    }
}

impl Template {
    // Names have already been validated and checked for duplicates by the
    // parser or builder. Edits change only the child expressions.
    pub(super) fn bind(bindings: Vec<(String, Expr)>, body: Expr) -> Expr {
        let ty = body.0.ty;
        Expr::new(
            Kind::Template(Self::With(bindings, body)),
            ty,
            Some(Mode::MetricsQl),
        )
    }

    pub fn children(&self) -> Vec<&Expr> {
        match self {
            Self::Reference(_, args, _) => args.iter().collect(),
            Self::Definition(_, body) => vec![body],
            Self::With(bindings, body) => bindings.iter().map(|(_, v)| v).chain([body]).collect(),
        }
    }
    pub fn detach(self, out: &mut Vec<Expr>) {
        match self {
            Self::Reference(_, args, _) => out.extend(args),
            Self::Definition(_, body) => out.push(body),
            Self::With(bindings, body) => {
                out.extend(bindings.into_iter().map(|(_, v)| v));
                out.push(body);
            }
        }
    }
    pub fn parts<'a>(&'a self, emit: &mut impl FnMut(Part<'a>)) {
        use Part::*;
        match self {
            Self::Reference(name, args, kind) => {
                if *kind == ReferenceKind::ParsedValue && quoted_only(name) {
                    emit(Text("{__name__="));
                    emit(Quoted(name));
                    emit(Text("}"));
                    return;
                }
                // Escape calls that would start an aggregate or WITH block.
                if numeric_keyword(name)
                    || kind.is_call() && name.eq_ignore_ascii_case("with")
                    || matches!(
                        kind,
                        ReferenceKind::InferredCall
                            | ReferenceKind::ValueCall
                            | ReferenceKind::DeferredCall
                    ) && super::aggregation::NAMES
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(name))
                {
                    emit(Text("\\"));
                }
                emit(Symbol(name));
                if kind.is_call() {
                    emit(Text("("));
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            emit(Text(", "));
                        }
                        emit(Child(arg));
                    }
                    emit(Text(")"));
                    if let ReferenceKind::Aggregate(modifiers) = kind {
                        if let Some((without, labels)) = &modifiers.grouping {
                            emit(Text(if *without { " without (" } else { " by (" }));
                            for (i, name) in labels.iter().enumerate() {
                                if i > 0 {
                                    emit(Text(", "));
                                }
                                emit(ShadowLabel(name));
                            }
                            emit(Text(")"));
                        }
                        if let Some(n) = modifiers.limit {
                            emit(Text(" limit "));
                            emit(Integer(n));
                        }
                    }
                }
            }
            Self::Definition(_, body) => emit(Child(body)),
            Self::With(bindings, body) => {
                emit(Text("WITH ("));
                for (i, (name, value)) in bindings.iter().enumerate() {
                    if i > 0 {
                        emit(Text(", "));
                    }
                    emit(Symbol(name));
                    emit(Bindings(&bindings[..i], Some(value)));
                    if let Kind::Template(Self::Definition(params, definition)) = &value.0.kind {
                        emit(Text("("));
                        for (j, param) in params.names.iter().enumerate() {
                            if j > 0 {
                                emit(Text(", "));
                            }
                            emit(if quoted_only(param) {
                                ShadowLabel(param)
                            } else {
                                Symbol(param)
                            });
                        }
                        emit(Text(") = "));
                        emit(Parameters(params, value));
                        emit(Child(definition));
                        emit(EndScope);
                    } else {
                        emit(Text(" = "));
                        emit(Child(value));
                    }
                    emit(EndScope);
                }
                // VM substitutes string tokens before removing parentheses.
                // A grouped string body cannot be used as a string argument.
                let group = body.0.ty != Type::String;
                emit(Text(if group { ") (" } else { ") " }));
                emit(Bindings(bindings, None));
                emit(Child(body));
                emit(EndScope);
                if group {
                    emit(Text(")"));
                }
            }
        }
    }
    pub fn check<'a>(
        &'a self,
        ty: Type,
        scopes: &[Scope<'a>],
        checks: &mut TypeChecks<'a>,
        budget: &mut super::parser::regex::Budget,
    ) -> Result<()> {
        match self {
            Self::Definition(..) => {
                return Err("template definitions can only appear as WITH bindings".into())
            }
            Self::Reference(name, args, kind) => {
                if *kind == ReferenceKind::DeferredCall {
                    if scopes.iter().any(|s| match s {
                        Scope::Parameters(p, _) => p.names.contains(name),
                        Scope::Bindings(b, _) => b.iter().any(|(key, _)| key == name),
                    }) {
                        return Err("WITH binding would capture an unknown call".into());
                    }
                    return checks.defer(scopes);
                }
                let called = kind.requires_call();
                for scope in scopes.iter().rev() {
                    match scope {
                        Scope::Parameters(params, decl) if !called || params.types.is_some() => {
                            if let Some(i) = params.names.iter().position(|n| n == name) {
                                if called {
                                    return Err(format!("cannot call WITH parameter {name:?}"));
                                }
                                if ty == Type::Tuple && params.types.is_none() {
                                    return Err(
                                        "a series union requires a typed WITH parameter".into()
                                    );
                                }
                                if params.types.is_none() {
                                    let string = ty == Type::String;
                                    let expected = checks
                                        .string_parameters
                                        .entry((*decl as *const Expr, i))
                                        .or_insert(string);
                                    if *expected != string {
                                        return Err(format!(
                                            "conflicting string use of parameter {name:?}"
                                        ));
                                    }
                                }
                                if params.types.as_ref().is_some_and(|types| types[i] != ty) {
                                    return Err(format!("wrong parameter type for {name:?}"));
                                }
                                return Ok(());
                            }
                        }
                        Scope::Bindings(bindings, _) => {
                            if let Some((_, value)) =
                                bindings.iter().rev().find(|(key, _)| key == name)
                            {
                                checks.use_binding(scopes, value)?;
                                if ty == Type::Tuple {
                                    checks.check_union(value)?;
                                }
                                if let Kind::Template(Self::Definition(p, _)) = &value.0.kind {
                                    let expected = if p.primary(args) {
                                        Some(value.0.ty)
                                    } else {
                                        p.variant_result(args)
                                    };
                                    if !called && (p.types.is_none() || !p.names.is_empty())
                                        || expected.is_none()
                                        || matches!(
                                            kind,
                                            ReferenceKind::InferredCall
                                                | ReferenceKind::Aggregate(_)
                                        ) && p.types.is_none()
                                        || p.types.is_some() && expected != Some(ty)
                                    {
                                        return Err(format!(
                                            "invalid template call {name:?}: signature mismatch"
                                        ));
                                    }
                                    if p.types.is_some() {
                                        for arg in args.iter().filter(|arg| arg.0.ty == Type::Tuple)
                                        {
                                            checks.check_union(arg)?;
                                        }
                                    }
                                    checks.check_arguments(scopes, value, args, budget)?;
                                    checks.propagate_arguments(scopes, value, args, budget)?;
                                    checks.check_call_fragments(scopes, value, args, budget)?;
                                    if p.types.is_some() {
                                        return checks.validate();
                                    }
                                    if !args.is_empty() {
                                        checks.dynamic_call = Some(name);
                                    }
                                } else if called {
                                    return Err(format!("invalid template call {name:?}"));
                                }
                                if (ty == Type::String) != (value.0.ty == Type::String)
                                    || ty == Type::Tuple && value.0.ty != Type::Tuple
                                {
                                    return Err(format!(
                                        "reference {name:?} has the wrong declared type"
                                    ));
                                }
                                if ty != value.0.ty {
                                    checks.dynamic_reference = Some(name);
                                }
                                return checks.validate();
                            }
                        }
                        _ => {}
                    }
                }
                return Err(format!("unbound template reference {name:?}"));
            }
            Self::With(bindings, _) => {
                if scopes.is_empty() {
                    checks.finish(budget)?;
                    *checks = TypeChecks {
                        explicit_references: checks.explicit_references,
                        ..TypeChecks::new(checks.validation)
                    };
                    checks.substitutions.root = Some(self);
                }
                for (name, value) in bindings {
                    if let Kind::Template(Self::Definition(sig, _)) = &value.0.kind {
                        for index in 0..sig.names.len() {
                            checks
                                .argument_requirements
                                .remove(&(value as *const Expr, index));
                        }
                    }
                    checks.patterns.reset(value);
                    let slot = value as *const Expr;
                    checks.dynamic_names.remove(&slot);
                    checks.propagation.remove(&(value as *const Expr));
                    checks.filter_slots.remove(&(value as *const Expr));
                    checks.named_filters.remove(&(value as *const Expr));
                    checks.inherited_alternatives.remove(&slot);
                    checks.deferred.remove(&(value as *const Expr));
                    checks.substitutions.bind(name);
                }
                checks.validate()?;
            }
        }
        Ok(())
    }
}

pub(super) fn apply(op: &str, name: &str, kind: &str, args: &[Expr]) -> Result<Expr> {
    let string = |value: &Expr| -> Result<String> {
        let Kind::String(s) = &value.0.kind else {
            return Err("template names must be literal strings".into());
        };
        if !symbol(s) {
            return Err("invalid template symbol".into());
        }
        Ok(s.clone())
    };
    match op {
        "reference" | "template_call" => {
            if !symbol(name) || op == "reference" && !args.is_empty() {
                return Err("invalid reference".into());
            }
            let ty = match kind {
                "scalar" => Type::Scalar,
                "string" => Type::String,
                "instant" => Type::Instant,
                "range" => Type::Range,
                _ => return Err("invalid reference type".into()),
            };
            let reference = if op == "template_call" {
                ReferenceKind::Call
            } else {
                ReferenceKind::Value
            };
            Ok(reference.reference(name, args.to_vec(), ty))
        }
        "template" => {
            let Some(body) = args.last() else {
                return Err("template needs a body".into());
            };
            let params = args[..args.len() - 1]
                .iter()
                .map(string)
                .collect::<Result<Vec<_>>>()?;
            if params
                .iter()
                .enumerate()
                .any(|(i, p)| params[..i].contains(p))
            {
                return Err("duplicate template parameter".into());
            }
            let signature = Signature {
                names: params.into(),
                types: None,
                variants: None,
            };
            Ok(Arc::new(signature).define(body.clone()))
        }
        "with" if !args.is_empty() && args.len() % 2 == 1 => {
            let mut bindings = Vec::new();
            for pair in args[1..].chunks_exact(2) {
                let key = string(&pair[0])?;
                if bindings.iter().any(|(name, _)| name == &key) {
                    return Err("duplicate WITH binding".into());
                }
                bindings.push((key, pair[1].clone()));
            }
            if bindings.is_empty() {
                return Err("WITH needs at least one binding".into());
            }
            Ok(Template::bind(bindings, args[0].clone()))
        }
        _ => Err("invalid template arguments".into()),
    }
}
