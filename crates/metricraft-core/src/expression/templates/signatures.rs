//! Return types for WITH functions that are called with several
//! argument types. Compute dependencies once from the shared body.
use super::{Expr, HashMap, HashSet, Kind, ReferenceKind, Signature, Template, Type};
use std::sync::Arc;

mod forward;
mod scalars;
mod time;
use super::super::Extra;
use scalars::{Group, Groups};

#[derive(Debug)]
pub(super) struct Calls {
    output: Output,
    observed: Arc<HashMap<Vec<Type>, Type>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Usage {
    fragment: bool,
    input: bool,
    arithmetic: bool,
    scalar: Option<Group>,
}

// A fixed-output function stops return-type propagation, but an
// operator inside its argument still consumes its operands as arithmetic.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Result(Group),
    Operand,
    Input,
    Fragment,
}

#[derive(Debug, PartialEq, Eq)]
enum Output {
    Parameter(usize),
    Forwarded(forward::Dependencies),
    Series {
        used: Vec<Usage>,
        vector: bool,
        additive: bool,
        range: time::Range,
        timestamps: HashSet<time::Timestamp>,
    },
}

impl Output {
    fn analyze(names: &[String], body: &Expr) -> Option<Self> {
        // A direct reference has no operators to retype. Resolve its
        // parameter position once, then reuse it for every observed call.
        if let Kind::Template(Template::Reference(
            name,
            _,
            ReferenceKind::ParsedValue | ReferenceKind::Value,
        )) = &body.ungrouped().0.kind
        {
            if let Some(index) = names.iter().position(|p| p == name) {
                return Some(Self::Parameter(index));
            }
        }
        let indices: HashMap<_, _> = names.iter().enumerate().map(|(i, n)| (n, i)).collect();
        let mut used = vec![Usage::default(); names.len()];
        let mut groups = Groups::new(names.len());
        let mut additive = true;
        let mut timestamps = HashSet::new();
        let mut pending = vec![(body, Role::Result(Group::NUMBER))];
        let mut seen = HashSet::new();
        while let Some((expr, role)) = pending.pop() {
            if !seen.insert((Arc::as_ptr(&expr.0), role)) {
                continue;
            }
            let contributes = matches!(role, Role::Result(_));
            let mut operand = Role::Operand;
            if let Role::Result(group) = role {
                match &expr.0.kind {
                    Kind::Parenthesized(_) | Kind::KeepNames(_) | Kind::Template(_) => {}
                    Kind::Binary(b) if b.op == "+" => operand = role,
                    Kind::Binary(b) if super::super::comparison(&b.op) => {
                        groups.require(group, Type::Scalar);
                        operand = Role::Result(groups.comparison());
                    }
                    Kind::Binary(_)
                    | Kind::Unary(..)
                    | Kind::At(..)
                    | Kind::Offset(..)
                    | Kind::Extra(Extra::At(..) | Extra::BoundOffset(..)) => {
                        groups.require(group, Type::Scalar);
                        operand = Role::Result(Group::NUMBER);
                    }
                    _ => groups.require(group, expr.0.ty),
                }
            }
            match &expr.0.kind {
                Kind::Number(_)
                | Kind::Extra(Extra::Duration(_) | Extra::TemplateNumber(..))
                | Kind::Selector(_) => additive &= !contributes,
                Kind::String(_) | Kind::ByteString(_) => {}
                Kind::Range(source, _)
                | Kind::Subquery { child: source, .. }
                | Kind::Extra(Extra::BoundRange(source, _)) => {
                    // Bound intervals are validated as duration references at each call.
                    additive &= !contributes;
                    pending.push((source, Role::Input));
                }
                Kind::Extra(Extra::At(source, timestamp)) => {
                    additive &= !contributes;
                    if let Some(rule) = time::Timestamp::constraint(timestamp, &indices) {
                        timestamps.insert(rule);
                    }
                    pending.extend([(source, operand), (timestamp, Role::Input)]);
                }
                Kind::Offset(arg, _)
                | Kind::At(arg, _)
                | Kind::Extra(Extra::BoundOffset(arg, _))
                | Kind::Unary(_, arg) => {
                    additive &= !contributes;
                    pending.push((arg, operand));
                }
                Kind::Parenthesized(arg) | Kind::KeepNames(arg) => pending.push((arg, role)),
                Kind::Template(Template::Reference(
                    name,
                    _,
                    ReferenceKind::ParsedValue | ReferenceKind::Value,
                )) => {
                    if let Some(&index) = indices.get(name) {
                        used[index].fragment |= role == Role::Fragment;
                        used[index].input |= role == Role::Input;
                        used[index].arithmetic |= role != Role::Input;
                        if let Role::Result(group) = role {
                            groups.bind(group, index);
                            used[index].scalar = Some(group);
                        }
                    } else if let Role::Result(group) = role {
                        groups.require(group, expr.0.ty);
                        additive &= expr.0.ty == Type::String;
                    }
                }
                Kind::Binary(b) => {
                    if matches!(b.op.as_str(), "</" | ">/") {
                        return None;
                    }
                    // TypeChecks resolves symbolic label lists at each call.
                    // A prefix must also remain a string for every signature.
                    if let Some(prefix) = b.prefix_expr() {
                        pending.push((prefix, Role::Fragment));
                    }
                    additive &= !contributes || b.op == "+";
                    // A literal consumes bare names as raw string fragments
                    // before VM can treat + as a numeric operator.
                    if role == Role::Fragment {
                        operand = Role::Fragment;
                    }
                    let right = if b.strings.raw_literal {
                        Role::Fragment
                    } else {
                        operand
                    };
                    pending.extend([(&b.lhs, operand), (&b.rhs, right)]);
                }
                Kind::Aggregate(name, args, ..) => {
                    // The output is independent of a label's value. Keep
                    // the string constraint separate from series arguments.
                    let args = match name.as_str() {
                        "count_values" | "quantiles" if !args.is_empty() => {
                            pending.push((&args[0], Role::Fragment));
                            &args[1..]
                        }
                        _ if args.len() == 3
                            && (name.starts_with("topk_") || name.starts_with("bottomk_")) =>
                        {
                            pending.push((&args[2], Role::Fragment));
                            &args[..2]
                        }
                        _ => &args[..],
                    };
                    additive &= !contributes;
                    pending.extend(args.iter().map(|arg| (arg, Role::Input)));
                }
                Kind::Call(name, args) => {
                    let folded;
                    let keyword = if name.bytes().any(|b| b.is_ascii_uppercase()) {
                        folded = name.to_ascii_lowercase();
                        folded.as_str()
                    } else {
                        name.as_str()
                    };
                    if !super::super::functions::series_arguments(keyword) {
                        return None;
                    }
                    additive &= !contributes;
                    pending.extend(args.iter().map(|arg| (arg, Role::Input)));
                }
                _ => return None,
            }
        }
        for (index, usage) in used.iter_mut().enumerate() {
            if usage.scalar.is_some() {
                usage.scalar = Some(groups.rule(index));
            }
        }
        Some(Self::Series {
            used,
            vector: groups.vector,
            range: time::Range::source(body, &indices),
            timestamps,
            additive,
        })
    }

    fn resolve(&self, types: &[Type]) -> Option<Type> {
        match self {
            Self::Parameter(i) => types.get(*i).copied(),
            Self::Forwarded(_) => None,
            Self::Series {
                used,
                vector,
                additive,
                range,
                timestamps,
            } => {
                if types.len() != used.len() || !timestamps.iter().all(|rule| rule.accepts(types)) {
                    return None;
                }
                let mut scalar = !vector;
                let mut string = *additive;
                for (usage, ty) in used.iter().zip(types) {
                    if usage.fragment && *ty != Type::String {
                        return None;
                    }
                    if let Some(group) = usage.scalar {
                        scalar &= group.accepts(*ty, types);
                        string &= *ty == Type::String;
                    }
                }
                Some(if range.returns_range(types) {
                    Type::Range
                } else if string {
                    Type::String
                } else if scalar {
                    Type::Scalar
                } else {
                    Type::Instant
                })
            }
        }
    }

    // An edit cannot start consuming a previously forwarded range,
    // string or list in arithmetic, even if its output stays a vector.
    fn preserves(&self, original: &Self, types: &[Type]) -> bool {
        if self.resolve(types) != original.resolve(types) {
            return false;
        }
        let Self::Series { used, .. } = self else {
            return true;
        };
        // A transform may read a different input and leave other parameters
        // unused. Keep rejecting a constant replacing a mixed passthrough.
        let dependent = used.iter().any(|u| u.input || u.arithmetic);
        types.iter().enumerate().all(|(i, ty)| {
            matches!(ty, Type::Instant | Type::Scalar)
                || match original {
                    Self::Forwarded(_) => false,
                    Self::Parameter(_) => dependent && !used[i].arithmetic,
                    Self::Series { used: prior, .. } => !used[i].arithmetic || prior[i].arithmetic,
                }
        })
    }
}

impl Signature {
    pub(in crate::expression) fn specialize(&mut self, body: &Expr, args: &[Expr]) -> Option<Type> {
        let first = self.types.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        if self.variants.is_none() {
            let output = Output::analyze(&self.names, body)?;
            if output.resolve(first)? != body.0.ty {
                return None;
            }
            self.variants = Some(Box::new(Calls {
                output,
                observed: Arc::default(),
            }));
        }
        let calls = self.variants.as_mut()?;
        let result = calls.output.resolve(&types)?;
        Arc::make_mut(&mut calls.observed).insert(types, result);
        Some(result)
    }

    // Only a string-producing addition needs to recover explicit groups.
    // A direct parameter return already preserves its source spelling.
    pub(in crate::expression) fn string_addition(&self) -> bool {
        self.variants
            .as_ref()
            .is_some_and(|calls| matches!(calls.output, Output::Series { additive: true, .. }))
    }

    pub(in crate::expression) fn take_names(&mut self) -> Vec<String> {
        Arc::unwrap_or_clone(std::mem::take(&mut self.names))
    }

    pub(in crate::expression) fn select_string_body(
        &mut self,
        previous: Self,
        body: &Expr,
    ) -> Option<()> {
        let mut calls = previous.variants?;
        let output = Output::analyze(&self.names, body)?;
        let selected = self.types.as_ref()?;
        let observed = Arc::make_mut(&mut calls.observed);
        observed.remove(selected);
        let first = previous.types?;
        let original = calls.output.resolve(&first)?;
        observed.insert(first, original);
        if body.0.ty != Type::String
            || output.resolve(selected)? != Type::String
            || observed
                .iter()
                .any(|(types, &expected)| output.resolve(types) != Some(expected))
        {
            return None;
        }
        calls.output = output;
        self.variants = Some(calls);
        Some(())
    }

    // The first analysis is linear in the parsed body. Account for every
    // subsequent scan before resolving a previously unseen signature.
    pub(in crate::expression) fn timestamp_work(&self) -> usize {
        match self.variants.as_deref().map(|calls| &calls.output) {
            Some(Output::Series { timestamps, .. }) => {
                timestamps.iter().map(time::Timestamp::work).sum()
            }
            _ => 0,
        }
    }

    pub(in crate::expression) fn invalid_timestamp(&self, args: &[Expr]) -> bool {
        let Some(Output::Series { timestamps, .. }) =
            self.variants.as_deref().map(|calls| &calls.output)
        else {
            return false;
        };
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        timestamps.iter().any(|rule| !rule.accepts(&types))
    }

    pub(in crate::expression) fn variant_result(&self, args: &[Expr]) -> Option<Type> {
        let calls = self.variants.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        calls.observed.get(&types).copied()
    }

    pub(in crate::expression) fn redefine(self: &Arc<Self>, body: Expr) -> super::Result<Expr> {
        if self.forwarded() {
            return Err("edited body cannot preserve forwarded signatures".into());
        }
        if let Some(calls) = &self.variants {
            let revised = Output::analyze(&self.names, &body)
                .ok_or("edited body cannot preserve the call signatures")?;
            // The primary call types the shared body and is not stored among
            // the variants. An edit must remain valid for that call too.
            if self
                .types
                .iter()
                .chain(calls.observed.keys())
                .any(|ts| !revised.preserves(&calls.output, ts))
            {
                return Err("edited template changes a call signature".into());
            }
            if revised != calls.output {
                // Subsequent edits must see this body's uses. Share all
                // observed signatures and the decoded parameter names.
                return Ok(Arc::new(Self {
                    names: Arc::clone(&self.names),
                    types: self.types.clone(),
                    variants: Some(Box::new(Calls {
                        output: revised,
                        observed: Arc::clone(&calls.observed),
                    })),
                })
                .define(body));
            }
        }
        Ok(self.define(body))
    }
}
