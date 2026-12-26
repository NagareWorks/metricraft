//! Decode the SDK wire format before constructing the shared Rust graph.
use super::{mode, NativeQuery};
use metricraft_core::{expression::Step, Expr};

impl NativeQuery {
    pub(crate) fn from_plan(input: &str, vm: bool) -> Result<Self, String> {
        if input.len() > 4 * 1024 * 1024 {
            return Err("Builder plan exceeds 4 MiB".into());
        }
        let steps: Vec<Step> = serde_json::from_str(input).map_err(|e| e.to_string())?;
        Expr::from_steps(steps, mode(vm)).map(Self)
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
