//! Bounded occurrence search. Only paths or one new root cross the boundary.
use super::{NativeEdits, NativeSession};
use crate::query::{mode, Options};
use metricraft_core::expression::{diagnose_query, diagnostics_json, Filter as Predicate, Search};
use metricraft_core::rules::{RuleEdit, RuleFile};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    kind: Option<String>,
    value_type: Option<String>,
    name: Option<String>,
    within: Vec<u32>,
}

impl NativeSession {
    fn search(&self, id: u32, json: &str, op: Search) -> Result<Vec<Vec<usize>>, JsError> {
        let opts = Options::read(&self.options)?.parse();
        let filter: Filter = serde_json::from_str(json)?;
        let within = crate::query::indexes(&filter.within)?;
        let predicate = Predicate {
            kind: filter.kind.as_deref(),
            value_type: filter.value_type.as_deref(),
            name: filter.name.as_deref(),
        };
        self.get(id)?
            .0
            .search(
                predicate,
                &within,
                op,
                opts.max_work,
                opts.build.limits.max_expanded_nodes,
            )
            .map_err(|e| JsError::new(&e))
    }
}

#[wasm_bindgen]
impl NativeSession {
    pub fn children(&mut self, id: u32) -> Result<Vec<u32>, JsError> {
        let nodes = self.get(id)?.children();
        self.last
            .checked_add(nodes.len() as u32)
            .ok_or_else(|| JsError::new("Session handle limit exceeded"))?;
        nodes.into_iter().map(|c| self.keep(c)).collect()
    }

    pub fn node_kind(&self, id: u32) -> Result<String, JsError> {
        Ok(self.get(id)?.node_kind())
    }
    pub fn value_type(&self, id: u32) -> Result<String, JsError> {
        Ok(self.get(id)?.value_type())
    }

    pub fn fields(&self, id: u32) -> Result<String, JsError> {
        let limits = Options::read(&self.options)?.build().limits;
        self.get(id)?
            .fields_json(limits.max_output_bytes, limits.max_expanded_nodes)
    }

    /// Packed triples of original group, rule and borrowed session ID.
    pub fn preview_rules(
        &self,
        path: &str,
        source: &str,
        words: &[u32],
    ) -> Result<String, JsError> {
        let (chunks, remainder) = words.as_chunks::<3>();
        if !remainder.is_empty() || chunks.len() > 100_000 {
            return Err(JsError::new("invalid rule edit batch"));
        }
        let mut edits = Vec::with_capacity(chunks.len());
        for &[group, rule, id] in chunks {
            edits.push(RuleEdit {
                group: group as usize,
                rule: rule as usize,
                replacement: &self.get(id)?.0,
            });
        }
        let options = Options::read(&self.options)?.parse();
        RuleFile::parse_with_options(path, source, mode(self.vm), options)
            .and_then(|file| file.preview_json(&edits))
            .map_err(|e| JsError::new(&e))
    }

    pub fn inspect_rules(&self, path: &str, source: &str) -> Result<String, JsError> {
        let options = Options::read(&self.options)?.parse();
        RuleFile::parse_with_options(path, source, mode(self.vm), options)
            .and_then(|file| file.inspect_json())
            .map_err(|e| JsError::new(&e))
    }

    pub fn diagnose_text(&self, text: &str) -> Result<String, JsError> {
        let options = Options::read(&self.options)?.parse();
        Ok(diagnostics_json(&diagnose_query(
            text,
            mode(self.vm),
            options,
        )))
    }

    pub fn diagnose(&self, id: u32) -> Result<String, JsError> {
        let options = Options::read(&self.options)?.build();
        Ok(diagnostics_json(
            &self.get(id)?.0.diagnose(mode(self.vm), options),
        ))
    }

    pub fn inspect(&self, id: u32, analysis: bool) -> Result<String, JsError> {
        let limits = Options::read(&self.options)?.build().limits;
        self.get(id)?
            .0
            .inspect(analysis, limits.max_output_bytes, limits.max_expanded_nodes)
            .map_err(|e| JsError::new(&e))
    }

    pub fn validate(&self, id: u32) -> Result<String, JsError> {
        let options = Options::read(&self.options)?.build();
        Ok(self
            .get(id)?
            .0
            .build_with_options(mode(self.vm), options)
            .err()
            .unwrap_or_default())
    }

    pub fn positions(&self, id: u32) -> Result<String, JsError> {
        self.get(id)?
            .0
            .positions(mode(self.vm), Options::read(&self.options)?.build())
            .map_err(|e| JsError::new(&e))
    }

    pub fn find(&self, id: u32, json: &str) -> Result<Vec<u32>, JsError> {
        let mut out = Vec::new();
        for path in self.search(id, json, Search::Find)? {
            out.push(path.len() as u32);
            out.extend(path.into_iter().map(|i| i as u32));
        }
        Ok(out)
    }

    pub fn rewrite(
        &mut self,
        id: u32,
        json: &str,
        replacement: u32,
        all: bool,
        source: bool,
    ) -> Result<u32, JsError> {
        let replacement = self.get(replacement)?;
        let mut edits = NativeEdits::create(&self.options)?;
        for path in self.search(
            id,
            json,
            if all {
                Search::Outermost
            } else {
                Search::First
            },
        )? {
            edits.add_path(path, replacement)?;
        }
        self.keep(edits.apply(self.get(id)?, self.vm, source)?)
    }

    pub fn render_source(&self, id: u32) -> Result<String, JsError> {
        if !self.vm {
            return Err(JsError::new("Source rendering requires MetricsQL"));
        }
        self.get(id)?.render_source(&self.options)
    }

    pub fn resolve(&mut self, id: u32) -> Result<u32, JsError> {
        if !self.vm {
            return Err(JsError::new("Template resolution requires MetricsQL"));
        }
        self.keep(self.get(id)?.resolve(&self.options)?)
    }
}
