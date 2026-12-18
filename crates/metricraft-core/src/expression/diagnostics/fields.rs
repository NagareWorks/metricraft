//! Local metadata only. Never walk expression children or expand shared subtrees.
use super::super::{
    templates::{ReferenceKind, Template},
    Expr, Extra, JoinPrefix, Kind, ModifierLabel, Result,
};
use super::{Json, Write};
use std::fmt;

// Keep the existing graph format. Graph selectors use IDs instead of inline lists.
pub(super) fn common(out: &mut Json, kind: &Kind) -> fmt::Result {
    match kind {
        Kind::Number(n) | Kind::Extra(Extra::TemplateNumber(_, n)) => {
            out.write_str(",\"value\":")?;
            if n.is_finite() {
                write!(out, "{n}")?;
            } else {
                out.quoted(&n.to_string())?;
            }
        }
        Kind::ByteString(bytes) => {
            out.write_str(",\"value_hex\":")?;
            out.hex(bytes)?;
        }
        Kind::String(s)
        | Kind::Call(s, _)
        | Kind::Unary(s, _)
        | Kind::Range(_, s)
        | Kind::Offset(_, s)
        | Kind::At(_, s) => {
            out.write_str(",\"value\":")?;
            out.quoted(s)?;
        }
        Kind::Aggregate(n, _, groups, without) => {
            out.write_str(",\"name\":")?;
            out.quoted(n)?;
            write!(out, ",\"without\":{without},\"grouping\":")?;
            if let Some(groups) = groups {
                out.strings(groups.iter().map(ModifierLabel::as_str))?;
            } else {
                out.write_str("null")?;
            }
        }
        Kind::Binary(b) => {
            out.write_str(",\"operator\":")?;
            out.quoted(&b.op)?;
            write!(out, ",\"bool\":{}", b.return_bool)?;
            for (key, modifier) in [("matching", &b.matching), ("grouping", &b.grouping)] {
                write!(out, ",\"{key}\":")?;
                if let Some(m) = modifier {
                    out.write_str("{\"kind\":")?;
                    out.quoted(&m.0)?;
                    out.write_str(",\"labels\":")?;
                    out.strings(m.1.iter().map(ModifierLabel::as_str))?;
                    out.write_char('}')?;
                } else {
                    out.write_str("null")?;
                }
            }
        }
        Kind::Subquery {
            window: w, step: s, ..
        } => {
            out.write_str(",\"window\":")?;
            out.quoted(w.as_str())?;
            out.write_str(",\"step\":")?;
            out.quoted(s.as_str())?;
        }
        _ => {}
    }
    Ok(())
}

fn parameter_indexes(out: &mut Json, key: &str, labels: &[ModifierLabel]) -> fmt::Result {
    write!(out, ",\"{key}_parameters\":[")?;
    let mut separator = "";
    for (index, label) in labels.iter().enumerate() {
        if matches!(label, ModifierLabel::Parameter(_)) {
            write!(out, "{separator}{index}")?;
            separator = ",";
        }
    }
    out.write_char(']')
}

fn entries(kind: &Kind) -> usize {
    match kind {
        Kind::Selector(s) => s.matchers.as_ref().map_or(0, |m| m.count),
        Kind::Binary(b) => [&b.matching, &b.grouping]
            .into_iter()
            .flatten()
            .map(|m| m.1.len())
            .sum(),
        Kind::Aggregate(_, _, Some(labels), _) => labels.len(),
        Kind::Template(Template::With(values, _)) => values.len(),
        Kind::Template(Template::Definition(sig, _)) => sig.arity(),
        Kind::Template(Template::Reference(_, _, ReferenceKind::Aggregate(m))) => {
            m.grouping.as_ref().map_or(0, |g| g.1.len())
        }
        _ => 0,
    }
}

impl Expr {
    /// Schema 1 JSON for one node. Charge one item plus each repeated field.
    pub fn node_fields(&self, max_bytes: usize, max_items: usize) -> Result<String> {
        if entries(&self.0.kind) >= max_items {
            return Err("node fields exceed max_items".into());
        }
        let mut out = Json::new(max_bytes);
        self.write_fields(&mut out)
            .map_err(|_| "node fields exceed max_output_bytes")?;
        Ok(out.text)
    }

    fn write_fields(&self, out: &mut Json) -> fmt::Result {
        write!(out, "{{\"schema\":1,\"kind\":\"{}\"", self.node_kind())?;
        common(out, &self.0.kind)?;
        match &self.0.kind {
            Kind::Selector(s) => {
                out.write_str(",\"metric\":")?;
                out.quoted(&s.name)?;
                out.write_str(",\"matchers\":[")?;
                let chain = std::iter::successors(s.matchers.as_deref(), |m| m.previous.as_deref());
                for (i, m) in chain.collect::<Vec<_>>().into_iter().rev().enumerate() {
                    if i != 0 {
                        out.write_char(',')?;
                    }
                    write!(out, "{{\"op\":\"{}\"", m.op)?;
                    out.field("label", &m.label)?;
                    out.field("value", &m.value)?;
                    out.write_char('}')?;
                }
                out.write_char(']')?;
            }
            Kind::Template(Template::With(values, _)) => {
                out.write_str(",\"bindings\":")?;
                out.strings(values.iter().map(|v| v.0.as_str()))?;
            }
            Kind::Template(Template::Definition(sig, _)) => {
                out.write_str(",\"parameters\":")?;
                out.strings(sig.parameters().iter().map(String::as_str))?;
            }
            Kind::Template(Template::Reference(name, _, kind)) => {
                out.write_str(",\"name\":")?;
                out.quoted(name)?;
                if let ReferenceKind::Aggregate(m) = kind {
                    write!(out, ",\"called\":{}", m.called)?;
                    if let Some((without, labels)) = &m.grouping {
                        write!(out, ",\"without\":{without},\"grouping\":")?;
                        out.strings(labels.iter().map(String::as_str))?;
                    }
                    if let Some(limit) = m.limit {
                        write!(out, ",\"limit\":{limit}")?;
                    }
                } else {
                    write!(out, ",\"called\":{}", kind.is_call())?;
                }
            }
            Kind::Extra(Extra::Duration(s) | Extra::TemplateNumber(s, _)) => {
                out.write_str(",\"literal\":")?;
                out.quoted(s)?;
            }
            Kind::Extra(Extra::Matcher(_, label, op, ..)) => {
                write!(out, ",\"operator\":\"{op}\",\"label\":")?;
                out.quoted(label)?;
            }
            Kind::Extra(Extra::Limit(_, n)) => write!(out, ",\"limit\":{n}")?,
            Kind::Aggregate(_, _, Some(labels), _) => parameter_indexes(out, "grouping", labels)?,
            Kind::Binary(b) => {
                for (key, modifier) in [("matching", &b.matching), ("grouping", &b.grouping)] {
                    if let Some(m) = modifier {
                        parameter_indexes(out, key, &m.1)?;
                    }
                }
                if let Some(extra) = &b.extra {
                    write!(out, ",\"copy_all\":{}", extra.copy_all)?;
                    match &extra.prefix {
                        Some(JoinPrefix::Literal(s)) => {
                            out.write_str(",\"prefix\":")?;
                            out.quoted(s)?;
                        }
                        Some(JoinPrefix::Expression(_)) => {
                            out.write_str(",\"prefix_expression\":true")?
                        }
                        None => {}
                    }
                    for (key, value) in extra.fills() {
                        if let Some(n) = value {
                            write!(out, ",\"{key}\":\"{n}\"")?;
                        }
                    }
                }
            }
            Kind::Subquery {
                window,
                step,
                direct,
                ..
            } => write!(
                out,
                ",\"direct\":{direct},\"window_reference\":{},\"step_reference\":{}",
                window.reference().is_some(),
                step.reference().is_some()
            )?,
            _ => {}
        }
        out.write_char('}')
    }
}
