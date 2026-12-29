//! Atomic previews over positions in the original file.
use super::{yaml, Result, Rule, RuleFile, RuleKind};
use crate::Expr;
use saphyr_parser::ScalarStyle;
use std::{borrow::Cow, collections::BTreeMap};

/// A replacement AST at zero-based group and rule indices in the original file.
#[derive(Debug, Clone, Copy)]
pub struct RuleEdit<'e> {
    pub group: usize,
    pub rule: usize,
    pub replacement: &'e Expr,
}

/// One changed rule, with the decoded YAML scalar on each side of the edit.
#[derive(Debug)]
pub struct RuleChange<'file> {
    pub group: usize,
    pub rule: usize,
    pub group_name: &'file str,
    pub name: &'file str,
    pub kind: RuleKind,
    pub before: &'file str,
    pub after: String,
}

/// A complete file and its changes in source order. Nothing is written to disk.
#[derive(Debug)]
pub struct RulePreview<'source, 'file> {
    pub source: Cow<'source, str>,
    pub changes: Vec<RuleChange<'file>>,
}

impl<'a> RuleFile<'a> {
    /// Preview all replacements or return an error without a partial result.
    /// Indices refer to the original file. Duplicate targets are errors, even
    /// for identical replacements. Canonical no-ops preserve the original bytes
    /// and are omitted from the diff. An empty diff borrows the source.
    ///
    /// The resulting YAML is indexed once and each changed query is reparsed
    /// with this file's dialect, flags and limits. Unchanged siblings may still
    /// contain query errors. Validate the full file with the backend before use.
    ///
    /// ```
    /// use metricraft_core::{Expr, Mode::PromQl, rules::{RuleEdit, RuleFile}};
    ///
    /// let yaml = "groups: [{name: api, rules: [{record: r, expr: up}, {alert: Down, expr: up}]}]";
    /// let file = RuleFile::parse("api.yml", yaml, PromQl)?;
    /// let total = Expr::parse("sum(up)", PromQl)?;
    /// let down = Expr::parse("up == 0", PromQl)?;
    /// let preview = file.replace_many(&[
    ///     RuleEdit { group: 0, rule: 0, replacement: &total },
    ///     RuleEdit { group: 0, rule: 1, replacement: &down },
    /// ])?;
    /// assert_eq!(preview.changes[1].before, "up");
    /// assert_eq!(preview.changes[1].after, "(up == 0)");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn replace_many(&self, edits: &[RuleEdit<'_>]) -> Result<RulePreview<'a, '_>> {
        let mut ordered = BTreeMap::new();
        for edit in edits {
            let (group, rule) = (edit.group, edit.rule);
            let item = self.rule(group, rule)?;
            if ordered
                .insert((group, rule), (item, edit.replacement))
                .is_some()
            {
                return Err(format!(
                    "{}: duplicate edit at groups[{group}].rules[{rule}]",
                    self.path
                ));
            }
        }

        let mut changes = Vec::new();
        let mut out = String::new();
        let mut cursor = 0;
        for ((group, rule), (item, replacement)) in ordered {
            let query = replacement
                .build_with_options(self.mode, self.options.build)
                .map_err(|e| self.expr_error(group, rule, item, e))?;
            // A malformed original is repairable. Don't copy the group name into
            // a diagnostic we would discard for every broken rule in that group.
            if let Ok(original) = Expr::parse_with_options(&item.expr, self.mode, self.options) {
                if original
                    .build_with_options(self.mode, self.options.build)
                    .is_ok_and(|old| old == query)
                {
                    continue;
                }
            }

            if changes.is_empty() {
                out.reserve(self.source.len());
            }
            out.push_str(&self.source[cursor..item.range.start]);
            item.write_scalar(&query, &mut out);
            cursor = item.range.end;
            // Stop while assembling the prefix. A repeated AST could otherwise
            // expand to many GiB before the final YAML size check.
            if out.len() > yaml::MAX_BYTES {
                return Err(self.expr_error(group, rule, item, "rule YAML exceeds 8 MiB"));
            }
            changes.push(RuleChange {
                group,
                rule,
                group_name: &self.groups[group].name,
                name: &item.name,
                kind: item.kind,
                before: &item.expr,
                after: query,
            });
        }

        if changes.is_empty() {
            return Ok(RulePreview {
                source: Cow::Borrowed(self.source),
                changes,
            });
        }
        out.push_str(&self.source[cursor..]);
        let preview = RuleFile::parse_with_options(self.path, &out, self.mode, self.options)?;
        for change in &mut changes {
            let (group, rule) = (change.group, change.rule);
            let item = preview.rule(group, rule)?;
            if item.expr.trim() != change.after {
                return Err(preview.expr_error(
                    group,
                    rule,
                    item,
                    "YAML changed the replacement expression",
                ));
            }
            preview.expression(group, rule)?;
            // Block chomping may retain a terminal newline in the decoded scalar.
            if item.expr != change.after {
                change.after.clear();
                change.after.push_str(&item.expr);
            }
        }
        Ok(RulePreview {
            source: Cow::Owned(out),
            changes,
        })
    }
}

impl Rule<'_> {
    fn write_scalar(&self, query: &str, out: &mut String) {
        match self.style {
            ScalarStyle::Literal | ScalarStyle::Folded => out.push_str(query),
            ScalarStyle::DoubleQuoted => crate::expression::quote(query, out),
            // Plain queries may start with YAML syntax or include flow delimiters.
            ScalarStyle::SingleQuoted | ScalarStyle::Plain => {
                out.push('\'');
                for part in query.split_inclusive('\'') {
                    out.push_str(part);
                    if part.ends_with('\'') {
                        out.push('\'');
                    }
                }
                out.push('\'');
            }
        }
    }
}
