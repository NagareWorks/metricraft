//! Return types for numeric WITH functions that are called with several
//! argument types. Compute dependencies once from the shared body.
use super::{Expr, HashMap, HashSet, Kind, ReferenceKind, Signature, Template, Type};

#[derive(Debug)]
pub(super) struct Calls {
    used: Vec<bool>,
    vector: bool,
    observed: HashSet<Vec<Type>>,
}

impl Calls {
    fn analyze(names: &[String], body: &Expr) -> Option<Self> {
        let indices: HashMap<_, _> = names.iter().enumerate().map(|(i, n)| (n, i)).collect();
        let mut used = vec![false; names.len()];
        let mut vector = false;
        let mut pending = vec![body];
        let mut seen = HashSet::new();
        while let Some(expr) = pending.pop() {
            if !seen.insert(std::sync::Arc::as_ptr(&expr.0)) {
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
                Kind::Selector(_) => vector = true,
                Kind::Unary(_, arg) | Kind::Parenthesized(arg) => pending.push(arg),
                Kind::Template(Template::Reference(
                    name,
                    _,
                    ReferenceKind::ParsedValue | ReferenceKind::Value,
                )) => {
                    if let Some(&index) = indices.get(name) {
                        used[index] = true
                    } else {
                        vector |= expr.0.ty == Type::Instant;
                    }
                }
                Kind::Binary(b)
                    if b.matching.is_none()
                        && b.grouping.is_none()
                        && b.extra.is_none()
                        && matches!(b.op.as_str(), "+" | "-" | "*" | "/" | "%" | "^" | "atan2") =>
                {
                    pending.extend([&b.lhs, &b.rhs]);
                }
                // These VM transforms accept numbers and series in all slots
                // and produce a vector regardless of which input is a scalar.
                Kind::Call(name, args)
                    if matches!(
                        name.as_str(),
                        "clamp"
                            | "clamp_min"
                            | "clamp_max"
                            | "abs"
                            | "ceil"
                            | "floor"
                            | "sqrt"
                            | "round"
                            | "exp"
                            | "ln"
                            | "log2"
                            | "log10"
                    ) =>
                {
                    vector = true;
                    pending.extend(args);
                }
                _ => return None,
            }
        }
        Some(Self {
            used,
            vector,
            observed: HashSet::new(),
        })
    }

    fn output(&self, types: &[Type]) -> Type {
        if self.vector
            || self
                .used
                .iter()
                .zip(types)
                .any(|(used, ty)| *used && *ty == Type::Instant)
        {
            Type::Instant
        } else {
            Type::Scalar
        }
    }
}

impl Signature {
    pub(in crate::expression) fn specialize(&mut self, body: &Expr, args: &[Expr]) -> Option<Type> {
        let first = self.types.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        if !first
            .iter()
            .chain(&types)
            .all(|t| matches!(t, Type::Instant | Type::Scalar))
        {
            return None;
        }
        if self.variants.is_none() {
            let calls = Calls::analyze(&self.names, body)?;
            if calls.output(first) != body.0.ty {
                return None;
            }
            self.variants = Some(Box::new(calls));
        }
        let calls = self.variants.as_mut()?;
        let result = calls.output(&types);
        calls.observed.insert(types);
        Some(result)
    }

    pub(super) fn variant_result(&self, args: &[Expr]) -> Option<Type> {
        let calls = self.variants.as_ref()?;
        let types: Vec<_> = args.iter().map(|arg| arg.0.ty).collect();
        calls
            .observed
            .contains(&types)
            .then(|| calls.output(&types))
    }

    pub(in crate::expression) fn check_edit(&self, body: &Expr) -> super::Result<()> {
        if let Some(calls) = &self.variants {
            let revised =
                Calls::analyze(&self.names, body).ok_or("expected numeric template body")?;
            if calls
                .observed
                .iter()
                .any(|ts| revised.output(ts) != calls.output(ts))
            {
                return Err("edited template changes a call signature".into());
            }
        }
        Ok(())
    }
}
