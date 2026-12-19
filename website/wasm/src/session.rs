//! One dialect and one handle namespace per SDK session. Handles never alias
//! a later allocation, even after release. Only indices cross the ABI.
mod inspection;
use crate::query::{NativeEdits, NativeQuery};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct NativeSession {
    vm: bool,
    options: String,
    last: u32,
    queries: BTreeMap<u32, NativeQuery>,
}

impl NativeSession {
    fn get(&self, id: u32) -> Result<&NativeQuery, JsError> {
        self.queries
            .get(&id)
            .ok_or_else(|| JsError::new("Invalid query handle"))
    }

    fn keep(&mut self, query: NativeQuery) -> Result<u32, JsError> {
        self.last = self
            .last
            .checked_add(1)
            .ok_or_else(|| JsError::new("Session handle limit exceeded"))?;
        self.queries.insert(self.last, query);
        Ok(self.last)
    }
}

#[wasm_bindgen]
impl NativeSession {
    #[wasm_bindgen(constructor)]
    pub fn new(vm: bool, options: String) -> Self {
        Self {
            vm,
            options,
            last: 0,
            queries: BTreeMap::new(),
        }
    }

    pub fn parse(&mut self, text: &str, source: bool) -> Result<u32, JsValue> {
        let query = NativeQuery::parse(text, self.vm, source, &self.options)?;
        Ok(self.keep(query)?)
    }

    /// Strict rendering validates the finished graph. Return the text with
    /// its handle so the first request needs no second render or FFI call.
    pub fn compile(&mut self, plan: &str) -> Result<Vec<JsValue>, JsError> {
        let query = NativeQuery::from_plan(plan, self.vm).map_err(|e| JsError::new(&e))?;
        let text = query.build(self.vm, &self.options)?;
        let id = self.keep(query)?;
        Ok(vec![id.into(), text.into()])
    }

    pub fn build(&self, id: u32) -> Result<String, JsError> {
        self.get(id)?.build(self.vm, &self.options)
    }

    pub fn at_path(&mut self, id: u32, path: &[u32]) -> Result<u32, JsError> {
        self.keep(self.get(id)?.at_path(path)?)
    }

    pub fn shares_node(&self, a: u32, b: u32) -> Result<bool, JsError> {
        Ok(self.get(a)?.shares_node(self.get(b)?))
    }

    /// Each record is [replacement handle, path length, ...child indices].
    /// Borrow all inputs and allocate an output handle only after validation.
    pub fn replace_many(
        &mut self,
        root: u32,
        mut words: &[u32],
        source: bool,
    ) -> Result<u32, JsError> {
        let mut edits = NativeEdits::create(&self.options)?;
        while !words.is_empty() {
            let [id, depth, rest @ ..] = words else {
                return Err(JsError::new("Missing edit header"));
            };
            let (path, tail) = rest
                .split_at_checked(*depth as usize)
                .ok_or_else(|| JsError::new("Truncated edit path"))?;
            edits.add(path, self.get(*id)?)?;
            words = tail;
        }
        let query = edits.apply(self.get(root)?, self.vm, source)?;
        self.keep(query)
    }

    pub fn release(&mut self, id: u32) {
        self.queries.remove(&id);
    }
}
