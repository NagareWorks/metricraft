//! Build a flat, child-first instruction list using the Python builder's core operations.
use super::NativeQuery;
use metricraft_core::Expr;

type Step = (String, String, String, Vec<usize>);

// Bound work before allocating the graph. A short plan may repeatedly scan
// a shared metric name, or ask the core to compare every pair of labels.
fn validate(steps: &[Step]) -> Result<(), &'static str> {
    let mut remaining = 16_777_216usize;
    let mut names = Vec::with_capacity(steps.len());
    for (op, a, b, children) in steps {
        if children.iter().any(|&i| i >= names.len()) {
            return Err("Invalid builder reference");
        }
        let mut name_bytes = 0;
        match (op.as_str(), children.as_slice()) {
            ("metric", []) if b.is_empty() => name_bytes = a.len(),
            ("string" | "number", []) | ("range", [_]) if b.is_empty() => {}
            ("=" | "!=" | "=~" | "!~", [base]) => {
                name_bytes = names[*base];
                remaining = remaining
                    .checked_sub(name_bytes)
                    .ok_or("Metric scan limit exceeded")?;
            }
            ("rate" | "sum", [_]) | ("/" | "+" | ">", [_, _]) if a.is_empty() && b.is_empty() => {}
            ("by" | "without", [_, labels @ ..]) if a.is_empty() && b.is_empty() => {
                for &label in labels {
                    let (kind, value, ..) = &steps[label];
                    if kind != "string" {
                        return Err("Expected grouping label");
                    }
                    let comparisons = (value.len() + 1).saturating_mul(labels.len());
                    remaining = remaining
                        .checked_sub(comparisons)
                        .ok_or("Grouping work limit exceeded")?;
                }
            }
            _ => return Err("Unsupported builder instruction or arity"),
        }
        names.push(name_bytes);
    }
    Ok(())
}

impl NativeQuery {
    pub(crate) fn from_plan(input: &str) -> Result<Self, String> {
        if input.len() > 4 * 1024 * 1024 {
            return Err("Builder plan exceeds 4 MiB".into());
        }
        let steps: Vec<Step> = serde_json::from_str(input).map_err(|e| e.to_string())?;
        if steps.len() > 100_000 {
            return Err("Too many builder steps".into());
        }
        validate(&steps)?;
        let mut nodes: Vec<Expr> = Vec::with_capacity(steps.len());
        for (op, a, b, children) in steps {
            let args: Vec<_> = children.into_iter().map(|i| nodes[i].clone()).collect();
            nodes.push(Expr::apply(&op, &a, &b, &args)?);
        }
        nodes
            .pop()
            .map(Self)
            .ok_or_else(|| "Empty builder plan".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_matcher_cannot_dispatch_as_a_binary_operator() {
        let plan = r#"[["metric","up","",[]],["metric","down","",[]],["!=","job","api",[0,1]]]"#;
        assert!(matches!(NativeQuery::from_plan(plan),Err(e) if e.contains("arity")));
    }

    #[test]
    fn reject_invalid_edges_and_grouping_operands() {
        for plan in [
            r#"[["rate","","",[0]]]"#,
            r#"[["metric","up","",[]],["by","","",[0,0]]]"#,
            r#"[["metric","up","",[]],["sum","","",[0,0]]]"#,
        ] {
            assert!(NativeQuery::from_plan(plan).is_err());
        }
    }
}
