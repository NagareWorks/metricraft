//! Additive ABI-4 diagnostics. Validation failures are data, not ABI errors.
use crate::{
    editing::{build_options, McBuildOptions},
    errors::boundary,
    parsing::{dialect, input_limit, source_text, McParseOptions},
};
use metricraft_core::expression::{diagnose_query, diagnostics_json, Diagnostic, Expr};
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
