//! One ordered snapshot for the C and WASM bindings. No YAML or AST handle escapes.
use super::{RuleFile, RuleKind};
use crate::expression::{diagnose_query, diagnostics_json, Json};
use std::fmt::{self, Write};

impl RuleFile<'_> {
    /// Inspect all rules in source order. Limits on query text and work apply
    /// independently to each expression. Never return a truncated file.
    pub fn inspect_json(&self) -> Result<String, String> {
        if self.path.len() > Self::MAX_BYTES {
            return Err("rule path exceeds 8 MiB".into());
        }
        self.options.validate_limits().map_err(|e| e.message)?;
        let mut out = Json::new(32 * 1024 * 1024);
        self.write_report(&mut out)
            .map_err(|_| "rule report exceeds 32 MiB".to_owned())?;
        Ok(out.text)
    }

    fn write_report(&self, out: &mut Json) -> fmt::Result {
        out.write_str(r#"{"path":"#)?;
        out.quoted(self.path)?;
        out.write_str(r#","groups":["#)?;
        for (g, group) in self.groups.iter().enumerate() {
            if g != 0 {
                out.write_char(',')?;
            }
            out.write_str(r#"{"name":"#)?;
            out.quoted(&group.name)?;
            out.write_str(r#","rules":["#)?;
            for (r, rule) in group.rules.iter().enumerate() {
                if r != 0 {
                    out.write_char(',')?;
                }
                out.write_str(r#"{"kind":"#)?;
                out.quoted(match rule.kind {
                    RuleKind::Alert => "alert",
                    RuleKind::Record => "record",
                })?;
                out.write_str(r#","name":"#)?;
                out.quoted(&rule.name)?;
                out.write_str(r#","expr":"#)?;
                out.quoted(&rule.expr)?;
                out.write_str(r#","diagnostics":"#)?;
                let findings = diagnose_query(&rule.expr, self.mode, self.options);
                out.write_str(&diagnostics_json(&findings))?;
                out.write_char('}')?;
            }
            out.write_str("]}")?;
        }
        out.write_str("]}")
    }
}
