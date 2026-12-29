//! Borrowed, single-document Prometheus and vmalert rule files.
//! Indexing checks the rule envelope. Parsing a query is explicit so that a
//! broken sibling never prevents inspecting or repairing another expression.

mod batch;
mod report;
mod yaml;

pub use batch::{RuleChange, RuleEdit, RulePreview};

use crate::{
    expression::{diagnose_query, Diagnostic, ParseOptions},
    Expr, Mode,
};
use saphyr_parser::ScalarStyle;
use std::{borrow::Cow, ops::Range};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Alert,
    Record,
}

#[derive(Debug)]
pub struct Rule<'a> {
    pub kind: RuleKind,
    pub name: Cow<'a, str>,
    /// Decoded query text, before parsing or canonical rendering.
    pub expr: Cow<'a, str>,
    style: ScalarStyle,
    range: Range<usize>,
}

#[derive(Debug)]
pub struct Group<'a> {
    pub name: Cow<'a, str>,
    pub rules: Vec<Rule<'a>>,
}

/// Query diagnostics with borrowed rule identity. Source offsets are relative
/// to the decoded expression, not the YAML file.
#[derive(Debug)]
pub struct RuleDiagnostics<'file> {
    pub path: &'file str,
    pub group: usize,
    pub rule: usize,
    pub group_name: &'file str,
    pub name: &'file str,
    pub kind: RuleKind,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug)]
pub struct RuleFile<'a> {
    path: &'a str,
    source: &'a str,
    groups: Vec<Group<'a>>,
    mode: Mode,
    options: ParseOptions,
}

impl<'a> RuleFile<'a> {
    pub const MAX_BYTES: usize = yaml::MAX_BYTES;

    /// Index one UTF-8 document (up to 8 MiB and 100,000 YAML events).
    /// The caller owns file I/O. Anchors, tags, aliases and merge keys in
    /// the rule envelope are rejected. Unrelated fields are opaque.
    pub fn parse(path: &'a str, source: &'a str, mode: Mode) -> Result<Self> {
        Self::parse_with_options(path, source, mode, ParseOptions::default())
    }

    pub fn parse_with_options(
        path: &'a str,
        source: &'a str,
        mode: Mode,
        options: ParseOptions,
    ) -> Result<Self> {
        let groups = yaml::groups(source).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self {
            path,
            source,
            groups,
            mode,
            options,
        })
    }

    pub fn path(&self) -> &str {
        self.path
    }

    /// Source order and zero-based indices disambiguate repeated names.
    pub fn groups(&self) -> &[Group<'a>] {
        &self.groups
    }

    fn rule(&self, group: usize, rule: usize) -> Result<&Rule<'a>> {
        self.groups
            .get(group)
            .and_then(|g| g.rules.get(rule))
            .ok_or_else(|| format!("{}: no rule at groups[{group}].rules[{rule}]", self.path))
    }

    fn expr_error(
        &self,
        group: usize,
        rule: usize,
        item: &Rule<'_>,
        error: impl std::fmt::Display,
    ) -> String {
        format!(
            "{}: groups[{group}].rules[{rule}].expr ({} / {}): {error}",
            self.path, self.groups[group].name, item.name
        )
    }

    /// Query error offsets refer to the decoded expression.
    pub fn expression(&self, group: usize, rule: usize) -> Result<Expr> {
        let item = self.rule(group, rule)?;
        Expr::parse_with_options(&item.expr, self.mode, self.options)
            .map_err(|e| self.expr_error(group, rule, item, e))
    }

    /// Inspect one rule without parsing its siblings. Missing positions return
    /// an error. Invalid query text returns a report for the selected rule.
    pub fn diagnose(&self, group: usize, rule: usize) -> Result<RuleDiagnostics<'_>> {
        let item = self.rule(group, rule)?;
        Ok(RuleDiagnostics {
            path: self.path,
            group,
            rule,
            group_name: &self.groups[group].name,
            name: &item.name,
            kind: item.kind,
            diagnostics: diagnose_query(&item.expr, self.mode, self.options),
        })
    }

    /// Preview a single AST replacement. Preserve every byte outside the
    /// selected scalar, including any block header and trailing YAML comment.
    /// An equivalent canonical query borrows the original text unchanged.
    pub fn replace_expr(
        &self,
        group: usize,
        rule: usize,
        replacement: &Expr,
    ) -> Result<Cow<'a, str>> {
        Ok(self
            .replace_many(&[RuleEdit {
                group,
                rule,
                replacement,
            }])?
            .source)
    }
}
