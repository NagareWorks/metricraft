//! One ordered snapshot for the C and WASM bindings. No YAML or AST handle escapes.
use super::{RuleEdit, RuleFile, RuleKind, RulePreview};
use crate::expression::{diagnose_query, diagnostics_json, Json};
use std::fmt::{self, Write};

impl RuleFile<'_> {
    fn report_buffer(&self) -> Result<Json, String> {
        if self.path.len() > Self::MAX_BYTES {
            return Err("rule path exceeds 8 MiB".into());
        }
        self.options.validate_limits().map_err(|e| e.message)?;
        Ok(Json::new(32 * 1024 * 1024))
    }

    /// Return the complete candidate and decoded before/after pairs in file order.
    pub fn preview_json(&self, edits: &[RuleEdit<'_>]) -> Result<String, String> {
        let mut out = self.report_buffer()?;
        self.replace_many(edits)?
            .write_report(&mut out)
            .map_err(|_| "rule preview exceeds 32 MiB".to_owned())?;
        Ok(out.text)
    }

    /// Inspect all rules in source order. Limits on query text and work apply
    /// independently to each expression. Never return a truncated file.
    pub fn inspect_json(&self) -> Result<String, String> {
        let mut out = self.report_buffer()?;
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
                identity(out, rule.kind, &rule.name)?;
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

fn identity(out: &mut Json, kind: RuleKind, name: &str) -> fmt::Result {
    out.write_str(r#"{"kind":"#)?;
    out.quoted(match kind {
        RuleKind::Alert => "alert",
        RuleKind::Record => "record",
    })?;
    out.write_str(r#","name":"#)?;
    out.quoted(name)
}

impl RulePreview<'_, '_> {
    fn write_report(&self, out: &mut Json) -> fmt::Result {
        out.write_str(r#"{"source":"#)?;
        out.quoted(&self.source)?;
        out.write_str(r#","changes":["#)?;
        for (i, change) in self.changes.iter().enumerate() {
            if i != 0 {
                out.write_char(',')?;
            }
            identity(out, change.kind, change.name)?;
            write!(
                out,
                r#","group":{},"rule":{},"before":"#,
                change.group, change.rule
            )?;
            out.quoted(change.before)?;
            out.write_str(r#","after":"#)?;
            out.quoted(&change.after)?;
            out.write_char('}')?;
        }
        out.write_str("]}")
    }
}
