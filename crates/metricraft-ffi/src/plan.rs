//! Bounded SDK operations. Each request enters Rust once for the whole graph.
use crate::editing::{build_options, McBuildOptions};
use crate::errors::boundary;
use metricraft_core::expression::{BuildLimits, Expr, Filter, Mode, ParseOptions, Search};
use std::ffi::{c_char, CStr, CString};
use std::{fmt::Write, ptr, slice};

const MAX_PLAN: usize = 4 * 1024 * 1024;

#[repr(C)]
pub struct McStep {
    pub op_len: usize,
    pub a_len: usize,
    pub b_len: usize,
    pub children: usize,
}

// Callers check count and byte budgets before creating a slice.
unsafe fn borrowed<'a, T>(p: *const T, count: usize) -> Result<&'a [T], String> {
    if count == 0 {
        Ok(&[])
    } else if p.is_null() {
        Err("missing input buffer".into())
    } else {
        Ok(slice::from_raw_parts(p, count))
    }
}

fn take<'a, T>(input: &mut &'a [T], n: usize) -> Result<&'a [T], String> {
    let (part, rest) = input.split_at_checked(n).ok_or("truncated builder plan")?;
    *input = rest;
    Ok(part)
}

/// Compile and render the final root. A successful handle owns shared children.
/// # Safety
/// Inputs must be aligned, valid and readable for the stated lengths. A non-null
/// output slot must be writable and must not overlap any input.
#[no_mangle]
pub unsafe extern "C" fn mc_expr_compile(
    steps: *const McStep,
    count: usize,
    data: *const u8,
    data_len: usize,
    edges: *const usize,
    edge_count: usize,
    mode: u32,
    options: *const McBuildOptions,
    text: *mut *mut c_char,
) -> *mut Expr {
    if !text.is_null() {
        text.write(ptr::null_mut());
    }
    boundary(|| {
        if count > 100_000
            || data_len > MAX_PLAN
            || edge_count > (MAX_PLAN - data_len) / size_of::<usize>()
        {
            return Err("builder plan exceeds size limit".into());
        }
        let mode = match mode {
            0 => Mode::PromQl,
            1 => Mode::MetricsQl,
            _ => return Err("invalid query mode".into()),
        };
        let options = build_options(options.as_ref().copied().unwrap_or_default())?;
        let mut bytes = borrowed(data, data_len)?;
        let mut refs = borrowed(edges, edge_count)?;
        let mut plan = Vec::with_capacity(count);
        for step in borrowed(steps, count)? {
            let mut operand = |n| {
                std::str::from_utf8(take(&mut bytes, n)?)
                    .map(str::to_owned)
                    .map_err(|_| String::from("invalid UTF-8 builder operand"))
            };
            plan.push((
                operand(step.op_len)?,
                operand(step.a_len)?,
                operand(step.b_len)?,
                take(&mut refs, step.children)?.to_vec(),
            ));
        }
        if !bytes.is_empty() || !refs.is_empty() {
            return Err("trailing builder data".into());
        }
        let expr = Expr::from_steps(plan, mode)?;
        let result = expr.build_with_options(mode, options)?;
        if !text.is_null() {
            let value = CString::new(result).map_err(|_| "interior NUL in output")?;
            text.write(value.into_raw());
        }
        Ok(Box::into_raw(Box::new(expr)))
    })
    .unwrap_or(ptr::null_mut())
}

unsafe fn criterion<'a>(p: *const c_char) -> Result<Option<&'a str>, String> {
    if p.is_null() {
        return Ok(None);
    }
    CStr::from_ptr(p)
        .to_str()
        .map(Some)
        .map_err(|_| "invalid UTF-8 search filter".into())
}

/// Find occurrences without allocating an owner for each visited node.
/// # Safety
/// The expression and any non-null UTF-8 C strings must remain live. A nonempty
/// scope must point to depth aligned, readable indexes. Free output with mc_string_free.
#[no_mangle]
pub unsafe extern "C" fn mc_expr_find(
    expr: *const Expr,
    kind: *const c_char,
    value_type: *const c_char,
    name: *const c_char,
    within: *const usize,
    depth: usize,
    search: u32,
    max_work: usize,
    max_matches: usize,
) -> *mut c_char {
    boundary(|| {
        let expr = expr.as_ref().ok_or("null expression")?;
        if depth > 1024 {
            return Err("search path exceeds 1024 steps".into());
        }
        let op = match search {
            0 => Search::Find,
            1 => Search::First,
            2 => Search::Outermost,
            _ => return Err("unknown search operation".into()),
        };
        let filter = Filter {
            kind: criterion(kind)?,
            value_type: criterion(value_type)?,
            name: criterion(name)?,
        };
        let budget = if max_work == 0 {
            ParseOptions::default().max_work
        } else {
            max_work
        };
        let limit = if max_matches == 0 {
            BuildLimits::default().max_expanded_nodes
        } else {
            max_matches
        };
        let paths = expr.search(filter, borrowed(within, depth)?, op, budget, limit)?;
        let mut output = String::from("[");
        for (i, path) in paths.iter().enumerate() {
            if i > 0 {
                output.push(',');
            }
            output.push('[');
            for (j, index) in path.iter().enumerate() {
                if j > 0 {
                    output.push(',');
                }
                write!(output, "{index}").unwrap();
            }
            output.push(']');
        }
        output.push(']');
        Ok(CString::new(output).unwrap().into_raw())
    })
    .unwrap_or(ptr::null_mut())
}
