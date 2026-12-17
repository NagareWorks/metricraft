//! Return types for WITH functions that are called with several
//! argument types. Compute dependencies once from the shared body.
use super::{Expr, HashMap, HashSet, Kind, ReferenceKind, Signature, Template, Type};
use std::sync::Arc;

mod scalars;
use scalars::{Group, Groups};

#[derive(Debug)]
pub(super) struct Calls {
    output: Output,
    observed: Arc<HashSet<Vec<Type>>>,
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
    Series {
        used: Vec<Usage>,
        vector: bool,
        additive: bool,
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
                    Kind::Binary(_) | Kind::Unary(..) => {
                        groups.require(group, Type::Scalar);
                        operand = Role::Result(Group::NUMBER);
                    }
                    _ => groups.require(group, expr.0.ty),
                }
            }
            match &expr.0.kind {
                Kind::Number(_)
                | Kind::Extra(
                    super::super::Extra::Duration(_) | super::super::Extra::TemplateNumber(..),
                )
                | Kind::Selector(_) => additive &= !contributes,
                Kind::String(_) | Kind::ByteString(_) => {}
                Kind::Unary(_, arg) => {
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
                    // Label and prefix parameters have independent constraints.
                    if matches!(b.op.as_str(), "</" | ">/")
                        || b.prefix_expr().is_some()
                        || b.matching.iter().chain(&b.grouping).any(|m| {
                            m.1.iter().any(|label| {
                                matches!(label, super::super::ModifierLabel::Parameter(_))
                            })
                        })
                    {
                        return None;
                    }
                    additive &= !contributes || b.op == "+";
                    // A literal consumes bare names as raw string fragments
                    // before VM can treat + as a numeric operator.
                    let right = if b.strings.raw_literal || role == Role::Fragment {
                        Role::Fragment
                    } else {
                        operand
                    };
                    pending.extend([(&b.lhs, operand), (&b.rhs, right)]);
                }
                Kind::Aggregate(name, args, ..) => {
                    // Labels are not series arguments. Retain only literal
                    // labels when checking shared parameter uses.
                    let literal = |arg: &Expr| {
                        matches!(
                            arg.ungrouped().0.kind,
                            Kind::String(_) | Kind::ByteString(_)
                        )
                    };
                    let args = match name.as_str() {
                        "count_values" | "quantiles" if !args.is_empty() => {
                            if !literal(&args[0]) {
                                return None;
                            }
                            &args[1..]
                        }
                        _ if args.len() == 3
                            && (name.starts_with("topk_") || name.starts_with("bottomk_")) =>
                        {
                            if !literal(&args[2]) {
                                return None;
                            }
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
            additive,
        })
    }

    fn resolve(&self, types: &[Type]) -> Option<Type> {
        match self {
            Self::Parameter(i) => types.get(*i).copied(),
            Self::Series {
                used,
                vector,
                additive,
            } => {
                if types.len() != used.len() {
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
                Some(if string {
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
        Arc::make_mut(&mut calls.observed).insert(types);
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
        observed.insert(previous.types?);
        if body.0.ty != Type::String
            || output.resolve(selected)? != Type::String
            || observed.iter().any(|types| {
                output.resolve(types).is_none()
                    || output.resolve(types) != calls.output.resolve(types)
            })
        {
            return None;
        }
        calls.output = output;
        self.variants = Some(calls);
        Some(())
    }

    pub(super) fn variant_result(&self, args: &[Expr]) -> Option<Type> {
        let calls = self.variants.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        if !calls.observed.contains(&types) {
            return None;
        }
        calls.output.resolve(&types)
    }

    pub(in crate::expression) fn redefine(self: &Arc<Self>, body: Expr) -> super::Result<Expr> {
        if let Some(calls) = &self.variants {
            let revised = Output::analyze(&self.names, &body)
                .ok_or("edited body cannot preserve the call signatures")?;
            // The primary call types the shared body and is not stored among
            // the variants. An edit must remain valid for that call too.
            if self
                .types
                .iter()
                .chain(calls.observed.iter())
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
