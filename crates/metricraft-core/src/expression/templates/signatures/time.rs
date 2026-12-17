//! Only a direct source can pass a range through @ or offset. A window
//! always produces a range. Arithmetic consumes one as an instant series.
use super::super::super::Extra;
use super::{Expr, HashMap, HashSet, Kind, ReferenceKind, Template, Type};
use std::sync::Arc;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Range {
    Never,
    Always,
    Parameter(usize),
}

fn parameter(value: &Expr, indices: &HashMap<&String, usize>) -> Option<usize> {
    match &value.0.kind {
        Kind::Template(Template::Reference(
            name,
            _,
            ReferenceKind::ParsedValue | ReferenceKind::Value,
        )) => indices.get(name).copied(),
        _ => None,
    }
}

impl Range {
    pub(super) fn source(mut value: &Expr, indices: &HashMap<&String, usize>) -> Self {
        while let Kind::Offset(base, _)
        | Kind::At(base, _)
        | Kind::Extra(Extra::At(base, _) | Extra::BoundOffset(base, _)) =
            &value.ungrouped().0.kind
        {
            value = base;
        }
        if let Some(i) = parameter(value.ungrouped(), indices) {
            Self::Parameter(i)
        } else if value.0.ty == Type::Range {
            Self::Always
        } else {
            Self::Never
        }
    }

    pub(super) fn returns_range(&self, types: &[Type]) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Parameter(i) => types[*i] == Type::Range,
        }
    }
}

// The parser accepts numeric timestamps. Another signature can turn a
// direct argument into a string/list, or an addition into a concatenation.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) enum Timestamp {
    Parameter(usize),
    Sum(Vec<usize>),
}

impl Timestamp {
    pub(super) fn constraint(value: &Expr, indices: &HashMap<&String, usize>) -> Option<Self> {
        if let Some(i) = parameter(value.ungrouped(), indices) {
            return Some(Self::Parameter(i));
        }
        let mut pending = vec![value];
        let mut seen = HashSet::new();
        let mut terms = Vec::new();
        while let Some(expr) = pending.pop() {
            let expr = expr.ungrouped();
            if !seen.insert(Arc::as_ptr(&expr.0)) {
                continue;
            }
            if let Some(i) = parameter(expr, indices) {
                terms.push(i);
                continue;
            }
            match &expr.0.kind {
                Kind::KeepNames(child) => pending.push(child),
                Kind::Binary(b) if b.op == "+" => pending.extend([&b.lhs, &b.rhs]),
                _ if expr.0.ty == Type::String => {}
                _ => return None,
            }
        }
        terms.sort_unstable();
        terms.dedup();
        Some(Self::Sum(terms))
    }

    pub(super) fn work(&self) -> usize {
        match self {
            Self::Parameter(_) => 1,
            Self::Sum(terms) => terms.len() + 1,
        }
    }

    pub(super) fn accepts(&self, types: &[Type]) -> bool {
        match self {
            Self::Parameter(i) => !matches!(types[*i], Type::String | Type::Tuple),
            Self::Sum(terms) => terms.iter().any(|i| types[*i] != Type::String),
        }
    }
}
