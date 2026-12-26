//! Owned handles over the shared immutable Rust graph. The browser entry
//! point in query.js checks JS values before wasm-bindgen converts them.
mod plan;

use metricraft_core::expression::{
    BuildOptions, Expr, Mode, ParseError, ParseErrorKind, ParseOptions,
};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Options {
    max_input_bytes: Option<usize>,
    max_tokens: Option<usize>,
    max_depth: Option<usize>,
    max_work: Option<usize>,
    max_expanded_nodes: Option<usize>,
    max_output_bytes: Option<usize>,
    flags: u32,
}

impl Options {
    pub(crate) fn read(json: &str) -> Result<Self, JsError> {
        let opts: Self = serde_json::from_str(json)?;
        if opts.flags & !31 != 0 {
            return Err(JsError::new("unknown feature flags"));
        }
        Ok(opts)
    }

    pub(crate) fn build(&self) -> BuildOptions {
        let mut out = BuildOptions::default();
        let limits = &mut out.limits;
        limits.max_expanded_nodes = self.max_expanded_nodes.unwrap_or(limits.max_expanded_nodes);
        limits.max_output_bytes = self.max_output_bytes.unwrap_or(limits.max_output_bytes);
        out.experimental_functions = self.flags & 1 != 0;
        out.syntax_features = self.flags & 30;
        out
    }

    pub(crate) fn parse(&self) -> ParseOptions {
        let defaults = ParseOptions::default();
        ParseOptions {
            max_input_bytes: self.max_input_bytes.unwrap_or(defaults.max_input_bytes),
            max_tokens: self.max_tokens.unwrap_or(defaults.max_tokens),
            max_depth: self.max_depth.unwrap_or(defaults.max_depth),
            max_work: self.max_work.unwrap_or(defaults.max_work),
            build: self.build(),
        }
    }
}

pub(crate) fn mode(vm: bool) -> Mode {
    if vm {
        Mode::MetricsQl
    } else {
        Mode::PromQl
    }
}

fn parse_error(error: ParseError) -> JsValue {
    let kind = match error.kind {
        ParseErrorKind::Syntax => "syntax",
        ParseErrorKind::Validation => "validation",
        ParseErrorKind::Dialect => "dialect",
        ParseErrorKind::Unsupported => "unsupported",
        ParseErrorKind::Limit => "limit",
        _ => "other",
    };
    JsValue::from_str(
        &serde_json::json!({
            "kind": kind, "start": error.start, "end": error.end, "message": error.to_string(),
        })
        .to_string(),
    )
}

#[wasm_bindgen]
pub struct NativeQuery(pub(crate) Expr);

#[wasm_bindgen]
impl NativeQuery {
    pub fn parse(text: &str, vm: bool, source: bool, json: &str) -> Result<NativeQuery, JsValue> {
        let options = Options::read(json)?.parse();
        let expr = match (vm, source) {
            (false, true) => {
                return Err(JsError::new("source validation requires MetricsQL").into())
            }
            (true, true) => Expr::parse_metricsql_source(text, options),
            (_, false) => Expr::parse_with_options(text, mode(vm), options),
        };
        expr.map(Self).map_err(parse_error)
    }

    pub fn build(&self, vm: bool, json: &str) -> Result<String, JsError> {
        self.0
            .build_with_options(mode(vm), Options::read(json)?.build())
            .map_err(|e| JsError::new(&e))
    }

    pub fn render_source(&self, json: &str) -> Result<String, JsError> {
        self.0
            .render_metricsql_source(Options::read(json)?.build())
            .map_err(|e| JsError::new(&e))
    }

    pub fn resolve(&self, json: &str) -> Result<NativeQuery, JsError> {
        let opts = Options::read(json)?;
        self.0
            .resolve_metricsql(opts.build(), opts.parse().max_work)
            .map(Self)
            .map_err(|e| JsError::new(&e))
    }

    pub fn node_kind(&self) -> String {
        self.0.node_kind().into()
    }
    pub fn value_type(&self) -> String {
        self.0.value_type().into()
    }
    pub fn template_role(&self) -> String {
        self.0.template_role().into()
    }
    pub fn reference_name_json(&self) -> Result<String, JsError> {
        self.0.reference_name_json().map_err(|e| JsError::new(&e))
    }

    pub fn fields_json(&self, bytes: usize, items: usize) -> Result<String, JsError> {
        self.0
            .node_fields(bytes, items)
            .map_err(|e| JsError::new(&e))
    }

    pub fn children(&self) -> Vec<NativeQuery> {
        self.0.children().into_iter().map(Self).collect()
    }

    pub fn at_path(&self, path: &[u32]) -> Result<NativeQuery, JsError> {
        self.0
            .at_path(&indexes(path)?)
            .map(Self)
            .map_err(|e| JsError::new(&e))
    }

    pub fn replace_at(
        &self,
        path: &[u32],
        replacement: &NativeQuery,
        vm: bool,
        source: bool,
        json: &str,
    ) -> Result<NativeQuery, JsError> {
        let path = indexes(path)?;
        let options = Options::read(json)?.build();
        match (vm, source) {
            (false, true) => return Err(JsError::new("source validation requires MetricsQL")),
            (true, true) => self
                .0
                .replace_metricsql_source_at(&path, &replacement.0, options),
            (_, false) => self.0.replace_at(&path, &replacement.0, mode(vm), options),
        }
        .map(Self)
        .map_err(|e| JsError::new(&e))
    }

    pub fn shares_node(&self, other: &NativeQuery) -> bool {
        self.0.shares_node(&other.0)
    }
}

pub(crate) fn indexes(path: &[u32]) -> Result<Vec<usize>, JsError> {
    if path.len() > 1024 {
        return Err(JsError::new("AST path exceeds 1024 steps"));
    }
    Ok(path.iter().map(|&i| i as usize).collect())
}

/// Short-lived staging area. JS never receives pointers or transfers ownership
/// of caller handles. The core validates the original paths and commits once.
#[wasm_bindgen]
pub struct NativeEdits {
    entries: Vec<(Vec<usize>, Expr)>,
    remaining: usize,
    options: BuildOptions,
}

#[wasm_bindgen]
impl NativeEdits {
    pub fn create(json: &str) -> Result<NativeEdits, JsError> {
        let opts = Options::read(json)?;
        Ok(Self {
            entries: Vec::new(),
            remaining: opts.parse().max_work,
            options: opts.build(),
        })
    }

    pub fn add(&mut self, path: &[u32], replacement: &NativeQuery) -> Result<(), JsError> {
        self.add_path(indexes(path)?, replacement)
    }
}

impl NativeEdits {
    pub(crate) fn add_path(
        &mut self,
        path: Vec<usize>,
        replacement: &NativeQuery,
    ) -> Result<(), JsError> {
        if self.entries.len() >= self.options.limits.max_expanded_nodes {
            return Err(JsError::new("edit count exceeds max_expanded_nodes"));
        }
        self.remaining = self
            .remaining
            .checked_sub(1 + path.len())
            .ok_or_else(|| JsError::new("edit paths exceed max_work"))?;
        self.entries.push((path, replacement.0.clone()));
        Ok(())
    }
}

#[wasm_bindgen]
impl NativeEdits {
    pub fn apply(
        &self,
        root: &NativeQuery,
        vm: bool,
        source: bool,
    ) -> Result<NativeQuery, JsError> {
        let edits: Vec<_> = self
            .entries
            .iter()
            .map(|(p, e)| (p.as_slice(), e))
            .collect();
        match (vm, source) {
            (false, true) => return Err(JsError::new("source validation requires MetricsQL")),
            (true, true) => root.0.replace_metricsql_source_many(&edits, self.options),
            (_, false) => root.0.replace_many(&edits, mode(vm), self.options),
        }
        .map(NativeQuery)
        .map_err(|e| JsError::new(&e))
    }
}
