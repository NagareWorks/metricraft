//! Bounded occurrence search. Only paths or one new root cross the boundary.
use super::{NativeEdits, NativeSession};
use crate::query::{mode, Options};
use metricraft_core::Expr;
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

impl Filter {
    fn matches(&self, node: &Expr) -> bool {
        self.kind.as_deref().is_none_or(|s| s == node.node_kind())
            && self
                .value_type
                .as_deref()
                .is_none_or(|s| s == node.value_type())
            && self
                .name
                .as_deref()
                .is_none_or(|s| node.node_name() == Some(s))
    }
}

enum Operation {
    Find,
    First,
    All,
}

impl NativeSession {
    fn search(&self, id: u32, json: &str, op: Operation) -> Result<Vec<Vec<u32>>, JsError> {
        let opts = Options::read(&self.options)?.parse();
        let filter: Filter = serde_json::from_str(json)?;
        let mut remaining = opts.max_work;
        let mut charge = |n| {
            remaining = remaining
                .checked_sub(n)
                .ok_or_else(|| JsError::new("Search exceeds maxWork"))?;
            Ok::<_, JsError>(())
        };
        let mut path = filter.within.clone();
        charge(path.len() + 1)?;
        let root = self.get(id)?.at_path(&path)?;
        let mut matches = Vec::new();
        // Only copy paths on a hit. Pending siblings borrow from the root.
        let mut stack = vec![(&root.0, path.len(), 0)];
        while let Some((node, depth, slot)) = stack.pop() {
            if depth > 1024 {
                return Err(JsError::new("Search path exceeds 1024 steps"));
            }
            if depth > filter.within.len() {
                path.truncate(depth - 1);
                path.push(slot);
            }
            if filter.matches(node) {
                charge(1 + path.len())?;
                if matches.len() >= opts.build.limits.max_expanded_nodes {
                    return Err(JsError::new("Too many matches"));
                }
                matches.push(path.clone());
                match op {
                    Operation::First => break,
                    Operation::All => continue, // Do not overlap a matched ancestor.
                    Operation::Find => {}
                }
            }
            let children = node.child_refs();
            charge(children.len())?;
            stack.extend(
                children
                    .enumerate()
                    .rev()
                    .map(|(i, c)| (c, depth + 1, i as u32)),
            );
        }
        Ok(matches)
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
        for path in self.search(id, json, Operation::Find)? {
            out.push(path.len() as u32);
            out.extend(path);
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
                Operation::All
            } else {
                Operation::First
            },
        )? {
            edits.add(&path, replacement)?;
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
