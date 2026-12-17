//! Return types for WITH functions that are called with several
//! argument types. Compute dependencies once from the shared body.
use super::{Expr, HashMap, HashSet, Kind, ReferenceKind, Signature, Template, Type};

#[derive(Debug)]
pub(super) struct Calls {
    output: Output,
    observed: HashSet<Vec<Type>>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Usage {
    transformed: bool,
    numeric: bool,
    contributes: bool,
}

#[derive(Debug)]
enum Output {
    Parameter(usize),
    Numeric { used: Vec<Usage>, vector: bool },
}

impl Output {
    fn analyze(names: &[String], body: &Expr) -> Option<Self> {
        // A direct reference has no operators to retype. Resolve its
        // parameter position once, then reuse it for every observed call.
        if let Kind::Template(Template::Reference(
            name,
            _,
            ReferenceKind::ParsedValue | ReferenceKind::Value,
        )) = &body.0.kind
        {
            if let Some(index) = names.iter().position(|p| p == name) {
                return Some(Self::Parameter(index));
            }
        }
        let indices: HashMap<_, _> = names.iter().enumerate().map(|(i, n)| (n, i)).collect();
        let mut used = vec![Usage::default(); names.len()];
        let mut vector = false;
        let mut pending = vec![(body, true)];
        let mut seen = HashSet::new();
        while let Some((expr, contributes)) = pending.pop() {
            if !seen.insert((std::sync::Arc::as_ptr(&expr.0), contributes)) {
                continue;
            }
            if !matches!(expr.0.ty, Type::Instant | Type::Scalar) {
                return None;
            }
            match &expr.0.kind {
                Kind::Number(_)
                | Kind::Extra(
                    super::super::Extra::Duration(_) | super::super::Extra::TemplateNumber(..),
                ) => {}
                Kind::Selector(_) => vector |= contributes,
                Kind::Unary(_, arg) | Kind::Parenthesized(arg) | Kind::KeepNames(arg) => {
                    pending.push((arg, contributes))
                }
                Kind::Template(Template::Reference(
                    name,
                    _,
                    ReferenceKind::ParsedValue | ReferenceKind::Value,
                )) => {
                    if let Some(&index) = indices.get(name) {
                        used[index].numeric = true;
                        used[index].contributes |= contributes;
                    } else {
                        vector |= contributes && expr.0.ty == Type::Instant;
                    }
                }
                Kind::Binary(b)
                    if b.matching.is_none()
                        && b.grouping.is_none()
                        && b.extra.is_none()
                        && matches!(b.op.as_str(), "+" | "-" | "*" | "/" | "%" | "^" | "atan2") =>
                {
                    pending.extend([(&b.lhs, contributes), (&b.rhs, contributes)]);
                }
                Kind::Call(name, args) => {
                    let folded;
                    let keyword = if name.bytes().any(|b| b.is_ascii_uppercase()) {
                        folded = name.to_ascii_lowercase();
                        folded.as_str()
                    } else {
                        name.as_str()
                    };
                    if matches!(keyword, "clamp" | "clamp_min" | "clamp_max" | "round") {
                        vector |= contributes;
                        pending.extend(args.iter().map(|arg| (arg, false)));
                        continue;
                    }
                    if !super::super::functions::vm_unary_transform(keyword) {
                        return None;
                    }
                    // Each transform has a fixed result type. A direct parameter
                    // may carry VM string samples or a range, but using it in
                    // arithmetic elsewhere still requires a numeric argument.
                    vector |= contributes && keyword != "scalar";
                    let mut arg = &args[0];
                    while let Kind::Parenthesized(inner) = &arg.0.kind {
                        arg = inner;
                    }
                    match &arg.0.kind {
                        Kind::Template(Template::Reference(
                            name,
                            _,
                            ReferenceKind::ParsedValue | ReferenceKind::Value,
                        )) => {
                            if let Some(&index) = indices.get(name) {
                                used[index].transformed = true;
                            }
                        }
                        Kind::String(_) | Kind::ByteString(_) => {}
                        _ => pending.push((arg, false)),
                    }
                }
                _ => return None,
            }
        }
        Some(Self::Numeric { used, vector })
    }

    fn resolve(&self, types: &[Type]) -> Option<Type> {
        match self {
            Self::Parameter(i) => types.get(*i).copied(),
            Self::Numeric { used, vector } => {
                if types.len() != used.len()
                    || !used.iter().zip(types).all(|(usage, ty)| {
                        matches!(ty, Type::Instant | Type::Scalar)
                            || (usage.transformed
                                && !usage.numeric
                                && matches!(ty, Type::String | Type::Range))
                    })
                {
                    return None;
                }
                if *vector
                    || used
                        .iter()
                        .zip(types)
                        .any(|(usage, ty)| usage.contributes && *ty == Type::Instant)
                {
                    Some(Type::Instant)
                } else {
                    Some(Type::Scalar)
                }
            }
        }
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
                observed: HashSet::new(),
            }));
        }
        let calls = self.variants.as_mut()?;
        let result = calls.output.resolve(&types)?;
        calls.observed.insert(types);
        Some(result)
    }

    pub(super) fn variant_result(&self, args: &[Expr]) -> Option<Type> {
        let calls = self.variants.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        if !calls.observed.contains(&types) {
            return None;
        }
        calls.output.resolve(&types)
    }

    pub(in crate::expression) fn check_edit(&self, body: &Expr) -> super::Result<()> {
        if let Some(calls) = &self.variants {
            let revised = Output::analyze(&self.names, body)
                .ok_or("edited body cannot preserve the call signatures")?;
            // The first call types the shared body and is not stored among
            // the variants. An edit must remain valid for that call too.
            if self
                .types
                .iter()
                .chain(&calls.observed)
                .any(|ts| revised.resolve(ts) != calls.output.resolve(ts))
            {
                return Err("edited template changes a call signature".into());
            }
        }
        Ok(())
    }
}
