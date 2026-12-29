use metricraft_ffi::expression::{mc_expr_build, mc_expr_build_with_options, mc_expr_free};
use metricraft_ffi::parsing::{mc_expr_parse, McParseErrorInfo, McParseOptions};
use metricraft_ffi::{mc_abi_version, mc_error_free, mc_last_error, mc_string_free};
use std::{ffi::CStr, ptr};

unsafe fn message() -> String {
    let error = mc_last_error();
    assert!(!error.is_null());
    let text = CStr::from_ptr((*error).message)
        .to_str()
        .unwrap()
        .to_owned();
    mc_error_free(error);
    text
}

#[test]
fn computed_durations_reuse_the_existing_abi_and_feature_bit() {
    unsafe {
        let source = b"up[range():step()] offset (1h*2)";
        let mut info = McParseErrorInfo::default();
        let default_expr = mc_expr_parse(source.as_ptr(), source.len(), 0, ptr::null(), &mut info);
        assert!(!default_expr.is_null(), "{}", message());
        assert_eq!(info.kind, 0);
        let default_output = mc_expr_build(default_expr, 0);
        assert!(!default_output.is_null(), "{}", message());
        let options = McParseOptions {
            flags: 2,
            ..McParseOptions::default()
        };
        let expr = mc_expr_parse(source.as_ptr(), source.len(), 0, &options, &mut info);
        assert!(!expr.is_null(), "{}", message());
        assert_eq!(info.kind, 0);
        let output = mc_expr_build_with_options(expr, 0, 0, 0, 2);
        assert!(!output.is_null(), "{}", message());
        assert_eq!(CStr::from_ptr(default_output), CStr::from_ptr(output));
        mc_string_free(default_output);
        mc_expr_free(default_expr);
        assert_eq!(
            CStr::from_ptr(output).to_str().unwrap(),
            "(up)[range():step()] offset ((3600 * 2))"
        );
        mc_string_free(output);
        mc_expr_free(expr);
    }
}

#[test]
fn counted_source_is_owned_after_parse_and_nul_is_not_a_terminator() {
    unsafe {
        assert_eq!(mc_abi_version(), 4);
        let mut source = b"sum(up)".to_vec();
        let expr = mc_expr_parse(
            source.as_ptr(),
            source.len(),
            0,
            ptr::null(),
            ptr::null_mut(),
        );
        assert!(!expr.is_null(), "{}", message());
        source.fill(0);
        drop(source);
        let output = mc_expr_build(expr, 0);
        assert_eq!(CStr::from_ptr(output).to_str().unwrap(), "sum (up)");
        mc_string_free(output);
        mc_expr_free(expr);

        let text = b"up\0 + other";
        let mut info = McParseErrorInfo::default();
        assert!(mc_expr_parse(text.as_ptr(), text.len(), 0, ptr::null(), &mut info).is_null());
        assert_eq!((info.kind, info.start, info.end), (1, 2, 3));
        assert!(message().contains("unexpected character"));

        let text = b"up{job=\"a\0b\"}";
        let expr = mc_expr_parse(text.as_ptr(), text.len(), 0, ptr::null(), &mut info);
        assert!(!expr.is_null(), "{}", message());
        assert_eq!((info.kind, info.start, info.end), (0, 0, 0));
        assert!(mc_last_error().is_null());
        let output = mc_expr_build(expr, 0);
        assert_eq!(
            CStr::from_ptr(output).to_str().unwrap(),
            r#"up{job="a\u0000b"}"#
        );
        mc_string_free(output);
        mc_expr_free(expr);
    }
}

#[test]
fn parse_errors_have_byte_spans_and_owned_legacy_messages() {
    unsafe {
        let source = "{\"温度\"} + @";
        let mut info = McParseErrorInfo::default();
        assert!(mc_expr_parse(source.as_ptr(), source.len(), 0, ptr::null(), &mut info).is_null());
        assert_eq!(info.kind, 1);
        assert_eq!((info.start, info.end), (source.len() - 1, source.len()));
        let snapshot = mc_last_error();
        assert!(!snapshot.is_null());
        let expr = mc_expr_parse(b"up".as_ptr(), 2, 0, ptr::null(), &mut info);
        assert!(!expr.is_null());
        assert!(mc_last_error().is_null());
        assert_eq!(info.kind, 0);
        assert!(CStr::from_ptr((*snapshot).message)
            .to_str()
            .unwrap()
            .contains("bytes"));
        mc_error_free(snapshot);
        mc_expr_free(expr);
    }
}

#[test]
fn mixed_argument_types_share_a_definition_through_the_existing_abi() {
    for body in ["x", "abs(x)"] {
        for rhs in ["2", r#""text""#, "up[1m]"] {
            unsafe {
                let source = format!("WITH (f(x) = {body}) f(up) + f({rhs})");
                let mut info = McParseErrorInfo::default();
                let expr = mc_expr_parse(source.as_ptr(), source.len(), 1, ptr::null(), &mut info);
                assert!(!expr.is_null(), "{}", message());
                assert_eq!(info.kind, 0);
                let output = mc_expr_build(expr, 1);
                assert!(!output.is_null(), "{}", message());
                assert_eq!(
                    CStr::from_ptr(output).to_str().unwrap(),
                    format!("WITH (f(x) = {body}) ((f(up) + f({rhs})))")
                );
                mc_string_free(output);
                mc_expr_free(expr);
            }
        }
    }
}

#[test]
fn parse_arguments_limits_and_dialect_fail_without_partial_handles() {
    unsafe {
        let mut info = McParseErrorInfo::default();
        assert!(mc_expr_parse(ptr::null(), 1, 0, ptr::null(), &mut info).is_null());
        assert!(message().contains("source buffer"));
        assert_eq!(info.kind, 0);
        assert!(mc_expr_parse(ptr::null(), 0, 0, ptr::null(), &mut info).is_null());
        assert_eq!(info.kind, 1);
        assert!(mc_expr_parse([255u8].as_ptr(), 1, 0, ptr::null(), &mut info).is_null());
        assert!(message().contains("UTF-8"));
        assert_eq!(info.kind, 0);
        assert!(mc_expr_parse(b"up".as_ptr(), 2, 99, ptr::null(), &mut info).is_null());
        assert!(message().contains("query mode"));
        let source = br#"WITH (m={}) m{job="api"}"#;
        assert!(mc_expr_parse(source.as_ptr(), source.len(), 1, ptr::null(), &mut info).is_null());
        assert_eq!(info.kind, 4);
        assert!(message().contains("nonempty selector binding"));
        for options in [
            McParseOptions {
                max_input_bytes: 1,
                ..Default::default()
            },
            McParseOptions {
                max_depth: 129,
                ..Default::default()
            },
        ] {
            assert!(mc_expr_parse(b"up".as_ptr(), 2, 0, &options, &mut info).is_null());
            assert_eq!(info.kind, 5);
        }
        let options = McParseOptions {
            flags: 32,
            ..Default::default()
        };
        assert!(mc_expr_parse(b"up".as_ptr(), 2, 0, &options, &mut info).is_null());
        assert_eq!(info.kind, 0);
        assert!(message().contains("option flags"));
    }
}

#[test]
fn parsing_errors_are_per_call_and_thread_local() {
    let workers: Vec<_> = (0..8)
        .map(|i| {
            std::thread::spawn(move || unsafe {
                let source = format!("up + {}@", " ".repeat(i));
                let mut info = McParseErrorInfo::default();
                assert!(
                    mc_expr_parse(source.as_ptr(), source.len(), 0, ptr::null(), &mut info)
                        .is_null()
                );
                assert_eq!(info.start, source.len() - 1);
                assert!(message().contains(&format!("bytes {}..", source.len() - 1)));
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
}

#[test]
fn metricsql_uses_the_existing_counted_entrypoint_and_owns_its_source() {
    unsafe {
        let mut source = b"WITH (m = up, f(x) = rate(x)) sum(f(m)) > 10".to_vec();
        let mut info = McParseErrorInfo::default();
        let expr = mc_expr_parse(source.as_ptr(), source.len(), 1, ptr::null(), &mut info);
        assert!(!expr.is_null(), "{}", message());
        assert_eq!(info.kind, 0);
        source.fill(0);
        drop(source);
        let output = mc_expr_build(expr, 1);
        assert!(!output.is_null(), "{}", message());
        assert_eq!(
            CStr::from_ptr(output).to_str().unwrap(),
            "WITH (m = up, f(x) = rate(x)) ((sum (f(m)) > 10))"
        );
        mc_string_free(output);
        assert!(mc_expr_build(expr, 0).is_null());
        assert!(message().contains("MetricsQL"));
        mc_expr_free(expr);
    }
}

#[test]
fn metricsql_source_exports_preserve_ownership_limits_and_strict_builds() {
    use metricraft_ffi::editing::{
        mc_expr_render_metricsql_source, mc_expr_replace_metricsql_source_at, McBuildOptions,
    };
    use metricraft_ffi::parsing::mc_expr_parse_metricsql_source;
    unsafe {
        let mut err = McParseErrorInfo::default();
        let parse = |s: &str, error: &mut McParseErrorInfo| {
            mc_expr_parse_metricsql_source(s.as_ptr(), s.len(), ptr::null(), error)
        };
        assert!(parse("up +", &mut err).is_null());
        assert_eq!(err.kind, 1);
        let root = parse("topk(3,up,down)", &mut err);
        assert!(!root.is_null());
        assert_eq!(err.kind, 0);
        let val = parse("7", &mut err);
        let edited = mc_expr_replace_metricsql_source_at(root, &0, 1, val, ptr::null());
        assert!(!edited.is_null());
        mc_expr_free(root);
        mc_expr_free(val);
        assert!(mc_expr_build(edited, 1).is_null());
        assert!(message().contains("argument count"));
        let limits = McBuildOptions {
            max_output_bytes: 2,
            ..Default::default()
        };
        assert!(mc_expr_render_metricsql_source(edited, &limits).is_null());
        let output = mc_expr_render_metricsql_source(edited, ptr::null());
        assert!(!output.is_null());
        mc_expr_free(edited);
        assert!(CStr::from_ptr(output)
            .to_str()
            .unwrap()
            .contains("7, up, down"));
        mc_string_free(output);
    }
}

#[test]
fn resolved_metricsql_graph_outlives_source_owner() {
    use metricraft_ffi::editing::mc_expr_resolve_metricsql;
    use metricraft_ffi::parsing::mc_expr_parse_metricsql_source;
    unsafe {
        let query = b"WITH (x=up) x+x";
        let root = mc_expr_parse_metricsql_source(
            query.as_ptr(),
            query.len(),
            ptr::null(),
            ptr::null_mut(),
        );
        assert!(!root.is_null());
        assert!(mc_expr_resolve_metricsql(root, ptr::null(), 1).is_null());
        let expanded = mc_expr_resolve_metricsql(root, ptr::null(), 0);
        assert!(!expanded.is_null());
        mc_expr_free(root);
        let text = mc_expr_build(expanded, 1);
        assert!(!text.is_null());
        mc_expr_free(expanded);
        assert_eq!(CStr::from_ptr(text).to_bytes(), b"(up + up)");
        mc_string_free(text);
    }
}

#[test]
fn rule_previews_reject_bad_batches_before_dereferencing_handles() {
    use metricraft_ffi::diagnostics::{mc_rule_file_preview, McRuleEdit};
    let source = b"groups: []";
    unsafe {
        let preview = |batch, n| {
            mc_rule_file_preview(
                ptr::null(),
                0,
                source.as_ptr(),
                source.len(),
                0,
                ptr::null(),
                batch,
                n,
            )
        };
        let empty = preview(ptr::null(), 0);
        assert!(!empty.is_null());
        assert_eq!(
            CStr::from_ptr(empty).to_bytes(),
            br#"{"source":"groups: []","changes":[]}"#
        );
        mc_string_free(empty);
        let bad = McRuleEdit {
            group: 0,
            rule: 0,
            replacement: ptr::null(),
        };
        assert!(preview(ptr::null(), 1).is_null());
        assert!(message().contains("batch"));
        assert!(preview(&bad, 100_001).is_null());
        assert!(message().contains("batch"));
        assert!(preview(&bad, 1).is_null());
        assert!(message().contains("replacement"));
    }
}

#[test]
fn rule_report_checks_buffers_and_owns_its_output() {
    use metricraft_ffi::diagnostics::mc_rule_file_inspect;
    unsafe {
        let none = ptr::null();
        let input = b"groups: []";
        let read = |p, len| mc_rule_file_inspect(p, len, input.as_ptr(), input.len(), 0, none);
        assert!(read(ptr::null(), 1).is_null());
        assert!(message().contains("buffer"));
        assert!(read([0xff].as_ptr(), 1).is_null());
        assert!(message().contains("UTF-8"));
        let bad = b"groups: [{}]";
        assert!(
            mc_rule_file_inspect(b"a\0b".as_ptr(), 3, bad.as_ptr(), bad.len(), 0, none).is_null()
        );
        assert!(message().starts_with(r"a\0b: groups: [0]: missing group name"));
        let result = read(b"x".as_ptr(), 1);
        assert!(!result.is_null());
        assert!(mc_last_error().is_null());
        assert_eq!(
            CStr::from_ptr(result).to_bytes(),
            br#"{"path":"x","groups":[]}"#
        );
        mc_string_free(result);
        assert!(mc_rule_file_inspect(ptr::null(), 0, ptr::null(), 1, 0, none).is_null());
        assert!(message().contains("buffer"));
    }
}

#[test]
fn reports_separate_invalid_arguments_from_query_errors() {
    use metricraft_ffi::diagnostics::{mc_expr_diagnose, mc_query_diagnose};
    unsafe {
        let none = ptr::null();
        assert!(mc_expr_diagnose(ptr::null(), 0, ptr::null()).is_null());
        assert!(message().contains("null expression"));
        assert!(mc_query_diagnose(ptr::null(), 1, 0, none).is_null());
        assert!(message().contains("buffer"));
        let bytes = [0xff; 2];
        assert!(mc_query_diagnose(bytes.as_ptr(), 2, 0, none).is_null());
        assert!(message().contains("UTF-8"));
        let options = McParseOptions {
            max_input_bytes: 1,
            ..Default::default()
        };
        let text = mc_query_diagnose(bytes.as_ptr(), 2, 0, &options);
        assert!(!text.is_null());
        assert!(mc_last_error().is_null());
        assert!(CStr::from_ptr(text)
            .to_str()
            .unwrap()
            .contains("query.limit"));
        mc_string_free(text);

        let input = b"up[90s:9ms]";
        let expr = mc_expr_parse(input.as_ptr(), input.len(), 0, none, ptr::null_mut());
        assert!(!expr.is_null());
        let saved = mc_query_diagnose(input.as_ptr(), input.len(), 0, none);
        let built = mc_expr_diagnose(expr, 0, ptr::null());
        mc_expr_free(expr);
        assert!(!saved.is_null() && !built.is_null());
        assert_eq!(CStr::from_ptr(saved), CStr::from_ptr(built));
        mc_string_free(saved);
        mc_string_free(built);
    }
}
