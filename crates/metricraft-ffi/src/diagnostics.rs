//! Additive ABI-4 diagnostics. Validation failures are data, not ABI errors.
use crate::{
    editing::{build_options, McBuildOptions},
    errors::boundary,
    parsing::{dialect, input_limit, source_text, McParseOptions},
};
use metricraft_core::expression::{diagnose_query, diagnostics_json, Diagnostic, Expr};
use metricraft_core::rules::{RuleEdit, RuleFile};
use std::{ffi::CString, os::raw::c_char, ptr};

fn report(findings: Vec<Diagnostic>) -> Result<*mut c_char, String> {
    CString::new(diagnostics_json(&findings))
        .map(CString::into_raw)
        .map_err(|_| "interior NUL in diagnostic output".into())
}

/// Return an owned JSON array for counted UTF-8 text. Free with mc_string_free.
/// # Safety
/// Source and options have the same requirements as mc_expr_parse.
#[no_mangle]
pub unsafe extern "C" fn mc_query_diagnose(
    source: *const u8,
    source_len: usize,
    mode: u32,
    options: *const McParseOptions,
) -> *mut c_char {
    boundary(|| {
        let mode = dialect(mode)?;
        let options = options.as_ref().copied().unwrap_or_default().decode()?;
        options.validate_limits().map_err(|e| e.message)?;
        report(
            match source_text(source, source_len, options.max_input_bytes)? {
                Some(text) => diagnose_query(text, mode, options),
                None => vec![input_limit().into()],
            },
        )
    })
    .unwrap_or(ptr::null_mut())
}

#[repr(C)]
pub struct McRuleEdit {
    pub group: usize,
    pub rule: usize,
    pub replacement: *const Expr,
}

// Keep all input borrows inside this call. None means inspection, while
// Some(&[]) is an explicit preview that must retain the original bytes.
unsafe fn rule_json(
    path: *const u8,
    path_len: usize,
    source: *const u8,
    source_len: usize,
    mode: u32,
    options: *const McParseOptions,
    edits: Option<&[RuleEdit<'_>]>,
) -> Result<*mut c_char, String> {
    let path =
        source_text(path, path_len, RuleFile::MAX_BYTES)?.ok_or("rule path exceeds 8 MiB")?;
    let source =
        source_text(source, source_len, RuleFile::MAX_BYTES)?.ok_or("rule YAML exceeds 8 MiB")?;
    let options = options.as_ref().copied().unwrap_or_default().decode()?;
    let file = RuleFile::parse_with_options(path, source, dialect(mode)?, options)?;
    let json = match edits {
        Some(batch) => file.preview_json(batch)?,
        None => file.inspect_json()?,
    };
    CString::new(json)
        .map(CString::into_raw)
        .map_err(|_| "interior NUL in rule report".into())
}

/// Inspect a rule document in one call. Free the JSON snapshot with mc_string_free.
/// # Safety
/// Both counted UTF-8 buffers are borrowed, as for mc_expr_parse. Options may be null.
#[no_mangle]
pub unsafe extern "C" fn mc_rule_file_inspect(
    path: *const u8,
    path_len: usize,
    source: *const u8,
    source_len: usize,
    mode: u32,
    options: *const McParseOptions,
) -> *mut c_char {
    boundary(|| rule_json(path, path_len, source, source_len, mode, options, None))
        .unwrap_or(ptr::null_mut())
}

/// Preview all edits or return null. Free the result with mc_string_free.
/// # Safety
/// Buffers and options follow mc_rule_file_inspect. For 1..=100_000 edits,
/// a non-null pointer must reference count initialized entries. Non-null
/// replacements must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn mc_rule_file_preview(
    path: *const u8,
    path_len: usize,
    source: *const u8,
    source_len: usize,
    mode: u32,
    options: *const McParseOptions,
    edits: *const McRuleEdit,
    count: usize,
) -> *mut c_char {
    boundary(|| {
        if count > 100_000 || (count != 0 && edits.is_null()) {
            return Err("invalid rule edit batch".into());
        }
        let mut batch = Vec::with_capacity(count);
        for i in 0..count {
            let edit = &*edits.add(i);
            batch.push(RuleEdit {
                group: edit.group,
                rule: edit.rule,
                replacement: edit.replacement.as_ref().ok_or("null rule replacement")?,
            });
        }
        rule_json(
            path,
            path_len,
            source,
            source_len,
            mode,
            options,
            Some(&batch),
        )
    })
    .unwrap_or(ptr::null_mut())
}

/// Diagnose the original tree without reparsing. Free the result with mc_string_free.
/// # Safety
/// The expression and options must be null or point to live objects for this call.
#[no_mangle]
pub unsafe extern "C" fn mc_expr_diagnose(
    expr: *const Expr,
    mode: u32,
    options: *const McBuildOptions,
) -> *mut c_char {
    boundary(|| {
        let expr = expr.as_ref().ok_or("null expression")?;
        let options = build_options(options.as_ref().copied().unwrap_or_default())?;
        report(expr.diagnose(dialect(mode)?, options))
    })
    .unwrap_or(ptr::null_mut())
}
