//! Additive ABI-4 parsing entry point. Existing expression/error ownership is reused.
use crate::{
    editing::{build_options, McBuildOptions},
    errors::boundary,
};
use metricraft_core::expression::{Expr, Mode, ParseError, ParseErrorKind, ParseOptions};
use std::ptr;

/// Fixed-layout parsing options. Null options or zero fields select native defaults.
/// Flags match mc_expr_build_with_options; no experimental features are implicit.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct McParseOptions {
    pub max_input_bytes: usize,
    pub max_tokens: usize,
    pub max_depth: usize,
    pub max_work: usize,
    pub max_output_bytes: usize,
    pub max_expanded_nodes: usize,
    pub flags: u32,
}

/// Optional caller-owned output; no allocation and no free function is required.
/// kind: 0 = no parser error, 1 syntax, 2 validation, 3 dialect, 4 unsupported,
/// 5 limit, 6 other. start..end are end-exclusive UTF-8 byte offsets.
/// The owned error message remains available through mc_last_error/mc_error_free.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct McParseErrorInfo {
    pub kind: u32,
    pub start: usize,
    pub end: usize,
}

/// Parse a counted UTF-8 buffer into an owning immutable expression handle.
/// Mode: 0 PromQL, 1 MetricsQL (supported subset). Return null on
/// failure. Release success with mc_expr_free. Input is borrowed only for this call.
/// Interior NUL bytes are parsed, never treated as a source terminator.
/// error_info is zeroed on entry; ABI argument/panic failures use mc_last_error
/// without a parser kind. Success clears the calling thread's last error.
///
/// # Safety
/// Non-null source must reference source_len readable bytes for this call; null
/// is allowed only for zero length. Non-null options/error_info must reference
/// aligned instances of their declared types. Output must not alias the inputs.
#[no_mangle]
pub unsafe extern "C" fn mc_expr_parse(
    source: *const u8,
    source_len: usize,
    mode: u32,
    options: *const McParseOptions,
    error_info: *mut McParseErrorInfo,
) -> *mut Expr {
    parse(source, source_len, Some(mode), options, error_info)
}

/// Parse editable MetricsQL before strict validation. See mc_expr_parse for ownership.
/// # Safety
/// The same input and error buffer requirements as mc_expr_parse apply.
#[no_mangle]
pub unsafe extern "C" fn mc_expr_parse_metricsql_source(
    source: *const u8,
    source_len: usize,
    options: *const McParseOptions,
    error_info: *mut McParseErrorInfo,
) -> *mut Expr {
    parse(source, source_len, None, options, error_info)
}

pub(crate) fn dialect(mode: u32) -> Result<Mode, String> {
    match mode {
        0 => Ok(Mode::PromQl),
        1 => Ok(Mode::MetricsQl),
        _ => Err("invalid query mode".into()),
    }
}

impl McParseOptions {
    pub(crate) fn decode(self) -> Result<ParseOptions, String> {
        let defaults = ParseOptions::default();
        let budget = |value, default| if value == 0 { default } else { value };
        Ok(ParseOptions {
            max_input_bytes: budget(self.max_input_bytes, defaults.max_input_bytes),
            max_tokens: budget(self.max_tokens, defaults.max_tokens),
            max_depth: budget(self.max_depth, defaults.max_depth),
            max_work: budget(self.max_work, defaults.max_work),
            build: build_options(McBuildOptions {
                max_output_bytes: self.max_output_bytes,
                max_expanded_nodes: self.max_expanded_nodes,
                flags: self.flags,
            })?,
        })
    }
}

// Invalid pointers and encodings are ABI errors. Over-budget text is a
// query error. Check its size before reading any bytes from the caller.
pub(crate) unsafe fn source_text<'a>(
    source: *const u8,
    len: usize,
    limit: usize,
) -> Result<Option<&'a str>, String> {
    if len > isize::MAX as usize || (source.is_null() && len != 0) {
        return Err("invalid source buffer".into());
    }
    if len > limit {
        return Ok(None);
    }
    let bytes = if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(source, len)
    };
    Ok(Some(
        std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8 source")?,
    ))
}

pub(crate) fn input_limit() -> ParseError {
    ParseError {
        kind: ParseErrorKind::Limit,
        start: 0,
        end: 0,
        message: "input byte limit exceeded".into(),
    }
}

unsafe fn parse(
    source: *const u8,
    source_len: usize,
    mode: Option<u32>,
    options: *const McParseOptions,
    error_info: *mut McParseErrorInfo,
) -> *mut Expr {
    if !error_info.is_null() {
        error_info.write(McParseErrorInfo::default());
    }
    boundary(|| {
        let mode = mode.map(dialect).transpose()?;
        let options = options.as_ref().copied().unwrap_or_default().decode()?;
        let parsed = source_text(source, source_len, options.max_input_bytes)?
            .ok_or_else(input_limit)
            .and_then(|text| match mode {
                Some(mode) => Expr::parse_with_options(text, mode, options),
                None => Expr::parse_metricsql_source(text, options),
            });
        let expr = parsed.map_err(|error| {
            if !error_info.is_null() {
                error_info.write(McParseErrorInfo {
                    kind: match error.kind {
                        ParseErrorKind::Syntax => 1,
                        ParseErrorKind::Validation => 2,
                        ParseErrorKind::Dialect => 3,
                        ParseErrorKind::Unsupported => 4,
                        ParseErrorKind::Limit => 5,
                        _ => 6,
                    },
                    start: error.start,
                    end: error.end,
                });
            }
            error.to_string()
        })?;
        Ok(Box::into_raw(Box::new(expr)))
    })
    .unwrap_or(ptr::null_mut())
}
