//! Build a flat, child-first instruction list using the Python builder's core operations.
use super::NativeQuery;
use metricraft_core::Expr;

type Step = (String, String, String, Vec<usize>);

// Bound work before allocating the graph. A short plan may repeatedly scan
// a shared metric name, or ask the core to compare every pair of labels.
fn validate(steps: &[Step]) -> Result<(), &'static str> {
    let mut remaining = 16_777_216usize;
    let mut names = Vec::with_capacity(steps.len());
    // Signature checks can scan a string again at each reference, including
    // each element in a shared tuple of rollup names.
    let mut scan: Vec<usize> = Vec::with_capacity(steps.len());
    for (op, a, b, children) in steps {
        if children.iter().any(|&i| i >= names.len()) {
            return Err("Invalid builder reference");
        }
        let mut name_bytes = 0;
        let mut scan_bytes = 0usize;
        match (op.as_str(), children.as_slice()) {
            ("metric", []) if b.is_empty() => name_bytes = a.len(),
            ("string", []) if b.is_empty() => scan_bytes = a.len() + 1,
            ("number" | "numeric_literal" | "duration_literal", []) | ("range", [_])
                if b.is_empty() => {}
            ("call" | "aggregate", _) if !a.is_empty() && b.is_empty() => {
                for &arg in children {
                    remaining = remaining
                        .checked_sub(scan[arg])
                        .ok_or("Argument scan limit exceeded")?;
                }
            }
            ("tuple", _) if a.is_empty() && b.is_empty() => {
                scan_bytes = children
                    .iter()
                    .fold(1usize, |sum, &i| sum.saturating_add(scan[i].max(1)));
            }
            ("selector", pairs)
                if a.is_empty() && b.is_empty() && pairs.len().is_multiple_of(2) =>
            {
                for &part in pairs {
                    let (kind, value, ..) = &steps[part];
                    if kind != "string" {
                        return Err("Expected selector label or value");
                    }
                    remaining = remaining
                        .checked_sub(value.len() + 1)
                        .ok_or("Selector work limit exceeded")?;
                }
            }
            ("=" | "!=" | "=~" | "!~", [base]) => {
                name_bytes = names[*base];
                remaining = remaining
                    .checked_sub(name_bytes)
                    .ok_or("Metric scan limit exceeded")?;
            }
            ("rate" | "sum", [_]) | ("/" | "+" | ">", [_, _]) if a.is_empty() && b.is_empty() => {}
            ("by" | "without", [source, labels @ ..]) if a.is_empty() && b.is_empty() => {
                // Regrouping copies the vector of shared handles even with no labels.
                let bytes = steps[*source]
                    .3
                    .len()
                    .saturating_mul(std::mem::size_of::<Expr>());
                remaining = remaining
                    .checked_sub(bytes)
                    .ok_or("Grouping work limit exceeded")?;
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
        scan.push(scan_bytes);
    }
    Ok(())
}

impl NativeQuery {
    pub(crate) fn from_plan(input: &str, vm: bool) -> Result<Self, String> {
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
            let mut args: Vec<_> = children.into_iter().map(|i| nodes[i].clone()).collect();
            nodes.push(if op == "aggregate" {
                Expr::aggregate(&a, &args)?
            } else if !vm && op == "call" && a == "histogram_quantiles" && args.len() >= 2 {
                // PromQL's public order is vector first. The parser and editor
                // use label, quantiles, vector in both dialects.
                args.rotate_left(1);
                Expr::apply("histogram_quantiles_auto", "", "", &args)?
            } else {
                Expr::apply(&op, &a, &b, &args)?
            });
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
        assert!(matches!(NativeQuery::from_plan(plan, false),Err(e) if e.contains("arity")));
    }

    #[test]
    fn repeated_arguments_and_empty_groups_are_bounded_before_build() {
        let label = ("string".into(), "a".repeat(4096), String::new(), vec![]);
        let join = (
            "call".into(),
            "label_join".into(),
            String::new(),
            vec![0; 4096],
        );
        assert_eq!(
            validate(&[label, join]),
            Err("Argument scan limit exceeded")
        );
        let mut steps = vec![
            ("metric".into(), "up".into(), String::new(), vec![]),
            (
                "aggregate".into(),
                "sum".into(),
                String::new(),
                vec![0; 8192],
            ),
        ];
        steps.resize(1026, ("by".into(), String::new(), String::new(), vec![1]));
        assert_eq!(validate(&steps), Err("Grouping work limit exceeded"));
    }

    #[test]
    fn reject_invalid_edges_and_grouping_operands() {
        for plan in [
            r#"[["string","job","",[]],["selector","","",[0]]]"#,
            r#"[["metric","x","",[]],["selector","","",[0,0]]]"#,
            r#"[["metric","x","",[]],["aggregate","abs","",[0]]]"#,
            r#"[["metric","x","",[]],["call","sum","",[0]]]"#,
            r#"[["rate","","",[0]]]"#,
            r#"[["metric","up","",[]],["by","","",[0,0]]]"#,
            r#"[["metric","up","",[]],["sum","","",[0,0]]]"#,
        ] {
            assert!(NativeQuery::from_plan(plan, false).is_err());
        }
    }
}
