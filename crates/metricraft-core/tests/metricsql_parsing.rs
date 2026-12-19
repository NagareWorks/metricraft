use metricraft_core::expression::{BuildOptions, Expr, Mode, ParseErrorKind, ParseOptions};

fn parse(source: &str) -> Expr {
    Expr::parse(source, Mode::MetricsQl).unwrap()
}

#[test]
fn saved_vm_alert_edits_share_the_query_and_keep_literal_windows_as_metadata() {
    let original = parse(r#"sum by(job)(rate(requests_total{status=~"5.."}[2.5m])) > 100"#);
    let text = original.build(Mode::MetricsQl).unwrap();
    let edited = original
        .replace_at(
            &[1],
            &parse("200"),
            Mode::MetricsQl,
            BuildOptions::default(),
        )
        .unwrap();
    assert!(original
        .at_path(&[0])
        .unwrap()
        .shares_node(&edited.at_path(&[0]).unwrap()));
    assert_eq!(original.build(Mode::MetricsQl).unwrap(), text);
    assert!(edited.build(Mode::MetricsQl).unwrap().ends_with(" > 200)"));
    assert_eq!(parse("up[2i]").children().len(), 1);
    assert_eq!(parse("up[2i]").children()[0].node_kind(), "selector");
}

#[test]
fn nested_forwarding_reuses_call_frames_across_substitutions() {
    let source = format!(
        "WITH (id(x)=x,f(y)=id(y)) {}up{} + sum by(x)(up)",
        "f(".repeat(48),
        ")".repeat(48)
    );
    let expr = parse(&source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);

    let capture = "WITH (id(x)=x,f(job,y)=id(y)) f(zone,sum by(job)(up))";
    assert_eq!(
        Expr::parse(capture, Mode::MetricsQl).unwrap_err().kind,
        ParseErrorKind::Validation
    );
}

#[test]
fn nested_shadowing_keeps_repeated_arguments_shared_and_checks_bounded() {
    let source = format!(
        "WITH (abs(x)=abs(x)+x+x) {}up{}",
        "abs(".repeat(32),
        ")".repeat(32)
    );
    let expr = parse(&source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.matches("abs(").count(), 34);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = text.len();
    assert!(expr
        .build_with_options(Mode::MetricsQl, options)
        .unwrap_err()
        .contains("WITH capture"));
}

#[test]
fn ordinary_aggregates_in_large_with_scopes_fit_the_default_work_budget() {
    let bindings = (0..100)
        .map(|i| format!("v{i}=1"))
        .collect::<Vec<_>>()
        .join(",");
    let calls = vec!["sum()"; 900].join(",");
    let expr = parse(&format!("WITH ({bindings}) ({calls})"));
    assert_eq!(expr.at_path(&[100]).unwrap().children().len(), 900);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn shadowed_aggregates_preserve_modifier_metadata() {
    for source in [
        "WITH (sum(x)=x) sum by(job)(up)",
        "WITH (sum(x)=x) sum(up) without(job) limit 8",
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert!(text.contains(" by (job)") || text.contains(" without (job) limit 8"));
        assert_eq!(expr.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
    assert!(Expr::parse("WITH (sum(x)=x) sum(up) by(,)", Mode::MetricsQl).is_err());
}

#[test]
fn computed_matchers_restore_the_enclosing_selector_between_branches() {
    let expr = parse(r#"WITH (s="api", f={job=~s+".*"}) up{f,a=s or f,z=s+"1"}"#);
    let expected = r#"WITH (s = "api", f = {job=~s + ".*"}) ({__name__="up",f,a=s or __name__="up",f,z=s + "1"})"#;
    assert_eq!(expr.complexity().output_bytes, expected.len());
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = expected.len();
    assert_eq!(
        expr.build_with_options(Mode::MetricsQl, options).unwrap(),
        expected
    );
    assert_eq!(parse(expected).build(Mode::MetricsQl).unwrap(), expected);
}

#[test]
fn nested_string_bindings_limit_repeated_empty_bodies() {
    let mut bindings = r#"s0=WITH (x="") x"#.to_owned();
    for i in 0..10 {
        bindings.push_str(&format!(",s{}=WITH(x=s{i}) x+x", i + 1));
    }
    let source = format!("WITH ({bindings}) up{{job=~s10}}");
    let query = parse(&source);
    let mut options = ParseOptions::default();
    options.build.limits.max_output_bytes = 2048;
    assert!(query.complexity().output_bytes < options.build.limits.max_output_bytes);
    assert_eq!(
        Expr::parse_with_options(&source, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    assert!(query
        .build_with_options(Mode::MetricsQl, options.build)
        .unwrap_err()
        .contains("max_output_bytes"));
}

#[test]
fn empty_string_aliases_charge_each_lexical_lookup() {
    let mut bindings = r#"a0="""#.to_owned();
    for i in 0..64 {
        bindings.push_str(&format!(",a{}=a{i}", i + 1));
    }
    bindings.push_str(",s0=a64");
    for i in 0..9 {
        bindings.push_str(&format!(",s{}=s{i}+s{i}", i + 1));
    }
    let source = format!("WITH ({bindings}) up{{job=~s9}}");
    let expr = parse(&source);
    let options = ParseOptions {
        max_work: 65_536,
        ..Default::default()
    };
    // The same declaration list without the repeated lookups fits.
    Expr::parse_with_options(&source.replace("=~s9", "=~s0"), Mode::MetricsQl, options).unwrap();
    let error = Expr::parse_with_options(&source, Mode::MetricsQl, options).unwrap_err();
    assert_eq!(error.kind, ParseErrorKind::Limit);
    assert!(error.message.contains("work limit"));
    let mut build = BuildOptions::default();
    build.limits.max_output_bytes = 32_768;
    assert!(expr
        .build_with_options(Mode::MetricsQl, build)
        .unwrap_err()
        .contains("lookup"));
}

#[test]
fn a_grouped_string_is_checked_at_its_substitution_site() {
    let source = r#"WITH (s="api", t=("unused"), a=s) up{job=a}"#;
    let expr = parse(source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(
        expr.complexity_for(Mode::MetricsQl).output_bytes,
        text.len()
    );
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    let grouped = expr.at_path(&[1]).unwrap();
    assert!(expr
        .replace_at(&[0], &grouped, Mode::MetricsQl, BuildOptions::default())
        .unwrap_err()
        .contains("grouped strings"));
    assert_eq!(expr.build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn regex_template_calls_charge_each_forwarded_empty_argument() {
    let source = r#"WITH (dup(x)=x+x,s=dup(dup(dup(dup(dup(dup(""))))))) up{job=~s}"#;
    let expr = parse(source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert_eq!(text.matches("dup(").count(), 7);

    let mut options = ParseOptions::default();
    options.build.limits.max_output_bytes = 256;
    assert!(text.len() < 256);
    assert_eq!(
        Expr::parse_with_options(source, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    assert!(expr
        .build_with_options(Mode::MetricsQl, options.build)
        .unwrap_err()
        .contains("max_output_bytes"));
}

#[test]
fn computed_string_aliases_charge_repeated_and_empty_fragments() {
    for first in ["", "abc"] {
        let mut bindings = format!(r#"s0="{first}""#);
        for i in 0..12 {
            bindings.push_str(&format!(",s{}=s{i}+s{i}", i + 1));
        }
        let source = format!("WITH ({bindings}) up{{job=~s12}}");
        let expr = parse(&source);
        let mut options = ParseOptions::default();
        options.build.limits.max_output_bytes = 512;
        assert!(expr.complexity().output_bytes < 512);
        assert_eq!(
            Expr::parse_with_options(&source, Mode::MetricsQl, options)
                .unwrap_err()
                .kind,
            ParseErrorKind::Limit
        );
        assert!(expr
            .build_with_options(Mode::MetricsQl, options.build)
            .unwrap_err()
            .contains("max_output_bytes"));
    }
}

#[test]
fn repeated_metric_name_arguments_consume_the_substitution_budget() {
    let source = format!(r#"WITH(f(s)={{__name__=s+s+s}}) f("{}")"#, "a".repeat(96));
    let expr = parse(&source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    let mut options = ParseOptions::default();
    options.build.limits.max_output_bytes = text.len();
    let err = Expr::parse_with_options(&source, Mode::MetricsQl, options).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::Limit);
    assert!(expr
        .build_with_options(Mode::MetricsQl, options.build)
        .unwrap_err()
        .contains("max_output_bytes"));
}

#[test]
fn computed_names_are_charged_before_concatenating() {
    let source = format!(r#"WITH (s="{}") {{__name__=s+s+s}}"#, "a".repeat(96));
    let expr = parse(&source);
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = expr.complexity().output_bytes;
    assert!(expr
        .build_with_options(Mode::MetricsQl, options)
        .unwrap_err()
        .contains("computed metric name"));
    let opts = ParseOptions {
        build: options,
        ..Default::default()
    };
    assert_eq!(
        Expr::parse_with_options(&source, Mode::MetricsQl, opts)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn forwarding_patterns_consumes_the_build_budget() {
    let source = format!(
        r#"WITH (f(s)=up{{job=~s+s+s}},g(t)=f(t)+f(t)) g("{}")"#,
        "a".repeat(96)
    );
    let expr = parse(&source);
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = expr.complexity().output_bytes;
    assert!(expr
        .build_with_options(Mode::MetricsQl, options)
        .unwrap_err()
        .contains("regex"));
    for opts in [
        ParseOptions {
            build: options,
            ..Default::default()
        },
        ParseOptions {
            max_work: 5000,
            ..Default::default()
        },
    ] {
        assert_eq!(
            Expr::parse_with_options(&source, Mode::MetricsQl, opts)
                .unwrap_err()
                .kind,
            ParseErrorKind::Limit
        );
    }
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn regex_aliases_preserve_offsets_and_work_limits() {
    let invalid = r#"WITH (first="[", next=first) up{job=~next}"#;
    let error = Expr::parse(invalid, Mode::MetricsQl).unwrap_err();
    assert_eq!(&invalid[error.start..error.end], "next");
    let source = format!(r#"WITH (a="{}", b=a) up{{job=~b+b+b}}"#, "a".repeat(64));
    let options = ParseOptions {
        max_work: 5000,
        ..Default::default()
    };
    assert_eq!(
        Expr::parse_with_options(&source, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
}

#[test]
fn forwarded_uses_share_the_alias_instead_of_copying_the_definition() {
    let query = parse(r#"WITH (a=up, b=a) b+b{job="api"}"#);
    assert!(query
        .at_path(&[2, 0])
        .unwrap()
        .shares_node(&query.at_path(&[2, 1, 0]).unwrap()));
    assert!(!query
        .at_path(&[1])
        .unwrap()
        .shares_node(&query.at_path(&[0]).unwrap()));
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.len(), query.complexity().output_bytes);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn unknown_calls_must_remain_in_unused_declarations() {
    let query = parse("WITH (a=custom(up), b=a) down");
    assert!(query.at_path(&[0]).unwrap().build(Mode::MetricsQl).is_err());
    for source in [
        "custom(up)",
        "WITH (a=custom(up), b=a) b",
        "WITH (a=abs()) down",
    ] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err());
    }
    assert!(Expr::parse("custom(up)", Mode::PromQl).is_err());
    assert!(Expr::apply("call", "custom", "", &[parse("up")]).is_err());
}

#[test]
fn numeric_calls_keep_a_single_definition() {
    let q = parse("WITH (f(x)=x^2) f(up)+f(2)");
    let text = q.build(Mode::MetricsQl).unwrap();
    assert_eq!(q.children().len(), 2);
    assert_eq!(text.matches("f(x) =").count(), 1);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn unused_parameter_defaults_respect_call_types_and_shadowing() {
    parse(r#"WITH (sum=1, f(SUM)=(up @ SUM()) + SUM{job="a"}) down"#);
    parse(r#"WITH (f(t)=up @ \t) down"#);
    parse("WITH (f(t)=up @ ((t,),)) down");
    parse("WITH (f(t)=up @ (t + 1)) f(2)");
    parse("WITH (f(t)=up @ (1 + t)) f(2)");
    // Numeric series are legal timestamps. VM checks cardinality at execution.
    for text in [
        "WITH (f(t)=up @ t) f(down)",
        "WITH (f(t)=up @ (t, 2)) down",
        "WITH (f(t)=up @ ((t+2,),)) down",
        "WITH (f(t)=up @ (t + 1)) down",
        "WITH (f(t)=up @ (1 + t)) down",
    ] {
        let rendered = parse(text).build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&rendered).build(Mode::MetricsQl).unwrap(), rendered);
    }
    let query = parse(r#"WITH (f(s)=up{job=s}, g(s)=up[s]) down"#);
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    for source in [
        "WITH (f(s)=up{job=s}) f(1)",
        r#"WITH (f(w)=up[w]) f("5m")"#,
        "WITH (f(x)=up{job=x} + up offset x) down",
        r#"WITH (f(t)=up @ t) f("now")"#,
    ] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err(), "{source}");
    }
}

#[test]
fn unused_templates_are_checked_after_explicit_calls() {
    let expr = parse("WITH (f(x)=x,g(a)=f(2)) f");
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert!(text.contains("g(a) = f(2)"));
    assert_eq!(text.len(), expr.complexity().output_bytes);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(Expr::parse("WITH (f(x)=x+) up", Mode::MetricsQl).is_err());
}

#[test]
fn string_operators_keep_parser_only_coercions_and_byte_counts() {
    for (source, op) in [
        (r#""a" == bool "b""#, "=="),
        (r#"up * "s""#, "*"),
        (r#"-"a""#, "negate"),
        (r#""a" or "b""#, "or"),
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            expr.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(Expr::apply(op, "", "", &expr.children()).is_err());
        assert!(expr.build(Mode::PromQl).is_err());
    }
}

#[test]
fn mixed_addition_stays_out_of_promql_and_builder_math() {
    for source in [r#"1+"api""#, r#""api"+(up[1m])"#, r#"up[1m]+"api""#] {
        let expr = parse(source);
        assert!(Expr::parse(source, Mode::PromQl).is_err());
        assert!(expr.build(Mode::PromQl).is_err());
        assert!(Expr::apply("+", "", "", &expr.children()).is_err());
    }
    let source = r#"up + ("a" + "b")"#;
    let query = parse(source);
    assert!(Expr::parse(source, Mode::PromQl).is_err());
    assert!(query.build(Mode::PromQl).is_err());
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(Expr::apply("+", "", "", &[parse("up"), parse(r#""a""#)]).is_err());
}

#[test]
fn builtins_remain_visible_during_template_definition() {
    for source in [
        "WITH (now(a)=now()+a) now(1)",
        "WITH (f1(x)=ceil(x), ceil(x)=f1(x)^2) ceil(foobar)",
    ] {
        let text = parse(source).build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn parameter_budget_errors_point_into_the_body() {
    for name in ["longparam", "持续时间"] {
        for call in ["up", "f(up)"] {
            let source = format!("WITH (f({name}) = {name}) {call}");
            let mut options = ParseOptions::default();
            options.build.limits.max_output_bytes = 8;
            let error = Expr::parse_with_options(&source, Mode::MetricsQl, options).unwrap_err();
            assert_eq!(error.kind, ParseErrorKind::Limit);
            assert_eq!(source.get(error.start..error.end), Some(name));
            assert_eq!(error.start, source.rfind(name).unwrap());
        }
    }
}

#[test]
fn bound_subqueries_keep_only_symbolic_intervals_as_children() {
    assert_eq!(parse("up[5m:1m]").children().len(), 1);
    for (source, n) in [
        ("WITH (w=5m) up[:w]", 2),
        ("WITH (w=5m) up[w:]", 2),
        ("WITH (w=5m) up[w:w]", 3),
        ("WITH (w=5m) up[w: 1e-3]", 2),
        ("WITH (w=5m) up[w: 1E+3]", 2),
    ] {
        let query = parse(source);
        assert_eq!(query.at_path(&[1]).unwrap().children().len(), n);
        let text = query.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            query.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn shared_exponent_steps_count_only_the_vm_separator() {
    let expr = Expr::apply("subquery", "5m", "1e-3", &[parse("up")]).unwrap();
    for (mode, expected) in [
        (Mode::PromQl, "(up)[5m:1e-3]"),
        (Mode::MetricsQl, "(up)[5m: 1e-3]"),
    ] {
        let mut budget = BuildOptions::default();
        budget.limits.max_output_bytes = expected.len();
        assert_eq!(expr.complexity_for(mode).output_bytes, expected.len());
        assert_eq!(expr.build_with_options(mode, budget).unwrap(), expected);
        budget.limits.max_output_bytes -= 1;
        assert!(expr.build_with_options(mode, budget).is_err());
    }
}

#[test]
fn bound_duration_windows_are_shared_children() {
    let query = parse("WITH (w=5m) m[w] offset w");
    let body = query.at_path(&[1]).unwrap();
    assert!(body
        .at_path(&[1])
        .unwrap()
        .shares_node(&body.at_path(&[0, 1]).unwrap()));
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(
        query.complexity_for(Mode::MetricsQl).output_bytes,
        text.len()
    );
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(query.build(Mode::PromQl).is_err());
}

#[test]
fn vm_duration_scalar_is_a_unit_preserving_leaf() {
    let duration = parse("1m30.5s2i");
    assert_eq!(duration.node_kind(), "duration");
    assert!(duration.children().is_empty());
    assert_eq!(duration.build(Mode::MetricsQl).unwrap(), "1m30.5s2i");
    assert!(duration.build(Mode::PromQl).is_err());
    assert_eq!(
        Expr::parse("1m", Mode::PromQl)
            .unwrap()
            .build(Mode::PromQl)
            .unwrap(),
        "60"
    );
}

#[test]
fn parsed_string_series_do_not_relax_aggregate_builders() {
    let label = parse(r#""s""#);
    let k = parse("1");
    for (name, args) in [
        ("sum", vec![label.clone()]),
        ("topk", vec![label.clone(), parse("up")]),
        ("quantiles", vec![label.clone(), k, label]),
    ] {
        assert!(Expr::apply(name, "", "", &args).is_err());
    }
    for source in [
        r#"sum("s")"#,
        r#"topk("k", up)"#,
        r#"quantiles("q", 1, "s")"#,
    ] {
        let query = parse(source);
        assert!(query.build(Mode::PromQl).is_err());
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
}

#[test]
fn vm_empty_aggregates_are_syntax_only_and_do_not_change_the_builder() {
    let query = parse("sum() by(job)");
    assert!(query.children().is_empty());
    assert_eq!(query.node_kind(), "aggregate");
    assert!(Expr::apply("sum", "", "", &[]).is_err());
    assert!(Expr::parse("sum()", Mode::PromQl).is_err());
    assert!(query.build(Mode::PromQl).is_err());
    assert!(Expr::parse("limit_ratio()", Mode::MetricsQl).is_err());
}

#[test]
fn limit_ends_before_adjacent_word_operators() {
    for suffix in [
        "or down",
        "AND down",
        "unless down",
        "atan2 down",
        "offset 1m",
    ] {
        let tight = format!("sum(up) limit 3{suffix}");
        let spaced = format!("sum(up) limit 3 {suffix}");
        assert_eq!(
            parse(&tight).build(Mode::MetricsQl).unwrap(),
            parse(&spaced).build(Mode::MetricsQl).unwrap()
        );
        assert!(Expr::parse(&tight, Mode::PromQl).is_err());
    }
}

#[test]
fn aggregate_limits_retain_integer_precision_and_output_budgets() {
    let text = "sum by (job) (up) limit 9223372036854775807";
    let query = parse(text);
    assert_eq!(query.node_kind(), "aggregate_limit");
    assert_eq!(query.complexity().output_bytes, text.len());
    assert_eq!(query.build(Mode::MetricsQl).unwrap(), text);
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = text.len() - 1;
    assert!(query.build_with_options(Mode::MetricsQl, options).is_err());
    assert!(Expr::parse("sum(up) limit 2", Mode::PromQl).is_err());
    assert!(query.build(Mode::PromQl).is_err());
}

#[test]
fn common_vm_queries_roundtrip_without_a_second_ast() {
    for source in [
        "rate(up)",
        "sum by(job)(rate(up))",
        "avg_over_time((a + b)[5m])",
        "a default b if c or d",
        "a ifnot b and c",
        "abs(a,)",
        "histogram_quantiles(\"phi\", .5, .9, rate(bucket[5m]))",
        "a + on(job) group_left(zone) b",
        "up[5m:2i] offset -1h @ end()",
        "up[:1m]",
        "up[:]",
        "up @ start() offset 1h",
        "(up) offset 1h",
        "sum by(NaN,without)(up)",
        "1 > 2",
        "0_7 + 08",
        "{}",
        "{job=~\".*\"}",
        "up{__name__=~\"u.*\"}",
        "up{job=`a\rb`}",
        "-2*3",
        "2^-2*3",
        "2^-2^2",
        "-2*-3%2",
        "--2*3",
        "(-2)*3",
        "+-2*3",
        "(up @ 100) offset 1h",
        "(up offset 1h) offset 2h",
        "+p offset 0[5m]",
        "-p offset 0[5m]",
        "(-p)[5m]",
        "-p offset 1h offset 2h",
        "-p offset 1h @ 100 @ 200",
        "(p @ 100)[5m]",
        "rate(up[0.5m])",
        "up offset .5",
    ] {
        let text = parse(source).build(Mode::MetricsQl).unwrap();
        assert_eq!(
            parse(&text).build(Mode::MetricsQl).unwrap(),
            text,
            "{source}"
        );
    }
    assert_eq!(
        parse("up # comment\r + ignored")
            .build(Mode::MetricsQl)
            .unwrap(),
        "up"
    );
    assert_eq!(
        parse("up{job=`a\rb`}").build(Mode::MetricsQl).unwrap(),
        "up{job=\"ab\"}"
    );
    assert!(Expr::parse("rate(up)", Mode::PromQl).is_err());
    assert!(Expr::parse("abs(up,)", Mode::PromQl).is_err());
}

#[test]
fn selector_alternatives_are_flat_and_keep_each_groups_matchers() {
    let source = r#"up{job="api",zone=~"eu.+" OR job="worker" or or="or",}"#;
    let expr = parse(source);
    assert_eq!(expr.node_kind(), "selector_alternatives");
    let groups = expr.children();
    assert_eq!(groups.len(), 3);
    for (group, expected) in groups.iter().zip([
        r#"up{job="api",zone=~"eu.+"}"#,
        r#"up{job="worker"}"#,
        r#"up{or="or"}"#,
    ]) {
        assert_eq!(group.node_kind(), "selector");
        assert_eq!(group.build(Mode::MetricsQl).unwrap(), expected);
    }
    assert!(Expr::parse(source, Mode::PromQl).is_err());
    assert!(expr.build(Mode::PromQl).is_err());
    for query in [
        source,
        r#"{"up" or "down"}"#,
        r#"{__name__="up" or job!="worker"}"#,
        r#"rate(up{job="api" or job="worker"}[5m] offset 1h) or other"#,
    ] {
        let text = parse(query).build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn vm_inherits_an_unambiguous_name_only_when_a_branch_has_no_name_filter() {
    let expr =
        parse(r#"{job="api" or "up" or __name__=~"foo.*" or __name__!="down" or __name__=""}"#);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(
        text,
        r#"{job="api",__name__="up" or __name__="up" or __name__=~"foo.*" or __name__!="down" or __name__=""}"#
    );
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    let mixed = parse(r#"{"up" or "down" or job="worker"}"#);
    assert_eq!(
        mixed.children()[2].build(Mode::MetricsQl).unwrap(),
        r#"{job="worker"}"#
    );
    for name in ["ru", "ttf", "range_median", "alias"] {
        let quoted = format!(r#"{{"up" or "{name}"}}"#);
        assert!(Expr::parse(&quoted, Mode::MetricsQl).is_err());
        parse(&format!(r#"{{"up" or __name__="{name}"}}"#));
        assert!(Expr::parse(&format!(r#"{{"{name}"}}"#), Mode::PromQl).is_ok());
    }
}

#[test]
fn selector_alternatives_require_complete_groups_and_budget_repeated_names() {
    for source in [
        r#"up{or job="x"}"#,
        r#"up{job="x" or }"#,
        r#"up{job="x" or or job="y"}"#,
        r#"up{job="x", or job="y"}"#,
        r#"up{job="x" or ,job="y"}"#,
        r#"up{job="x" or __name__="down"}"#,
        r#"{"up" or "down",__name__="other"}"#,
    ] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err(), "{source}");
    }
    let name = "m".repeat(64);
    for query in [
        format!(r#"{name}{{a="x" or b="y"}}"#),
        format!(r#"{{__name__="{name}" or b="y"}}"#),
    ] {
        let options = ParseOptions {
            max_work: 100,
            ..Default::default()
        };
        assert_eq!(
            Expr::parse_with_options(&query, Mode::MetricsQl, options)
                .unwrap_err()
                .kind,
            ParseErrorKind::Limit
        );
    }
}

#[test]
fn builder_signed_operands_keep_their_own_multiplicative_scope_in_vm() {
    let left = Expr::apply("number", "-2", "", &[]).unwrap();
    let expr = Expr::apply("*", "", "", &[left, parse("3")]).unwrap();
    assert_eq!(expr.build(Mode::MetricsQl).unwrap(), "((-2) * 3)");
    assert_eq!(
        parse("(-2)*3").build(Mode::MetricsQl).unwrap(),
        "((-(2)) * 3)"
    );
    assert_eq!(parse("+-2*3").build(Mode::MetricsQl).unwrap(), "-((2 * 3))");
}

#[test]
fn with_bindings_resolve_in_order_and_share_references_without_expansion() {
    let expr = parse("WiTh (x = y, y = 1, z = x + x,) z + y");
    let children = expr.children();
    assert_eq!(children[0].node_kind(), "selector"); // y is still a metric here.
    assert_eq!(children[3].children()[1].value_type(), "scalar");
    let uses = children[2].children();
    assert!(uses[0].shares_node(&uses[1]));
    assert!(!uses[0].shares_node(&children[0]));
    assert_eq!(
        expr.build(Mode::MetricsQl).unwrap(),
        "WITH (x = y, y = 1, z = (x + x)) ((z + y))"
    );
    assert!(expr.build(Mode::PromQl).is_err());
    let nested = parse("WITH (x = up) (WITH (x = x + 1) x) + x");
    let outer = nested.at_path(&[1, 1]).unwrap();
    assert!(nested.at_path(&[1, 0, 0, 0]).unwrap().shares_node(&outer));
    assert!(!nested.at_path(&[1, 0, 1]).unwrap().shares_node(&outer));
}

#[test]
fn with_scope_ends_before_an_outer_operator_or_range() {
    for (source, expected) in [
        (
            "WITH (sum = up) (sum) or down",
            "WITH (sum = up) (((sum) or down))",
        ),
        (
            "WITH (fill = up) down or (fill)",
            "WITH (fill = up) ((down or (fill)))",
        ),
        (
            "WITH (fill = up) down or (fill offset 1h)",
            "WITH (fill = up) ((down or (fill offset 1h)))",
        ),
        (
            "WITH (fill = up) down or (fill @ 100)",
            "WITH (fill = up) ((down or (fill @ 100)))",
        ),
        (
            r#"WITH (s = "outer") ("a" + (WITH (s = "inner") s)) + s"#,
            r#"WITH (s = "outer") ("a" + (WITH (s = "inner") s)) + s"#,
        ),
        (
            r#"WITH (s = "outer") "a" + (WITH (s = "inner") s) + s"#,
            r#"WITH (s = "outer") "a" + (WITH (s = "inner") s) + s"#,
        ),
        ("(WITH (x = up) x) + x", "((WITH (x = up) (x)) + x)"),
        ("(WITH (x = up) x)[5m]", "(WITH (x = up) (x))[5m]"),
        ("WITH (x = up[5m]) rate(x)", "WITH (x = up[5m]) (rate(x))"),
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(text, expected);
        assert_eq!(expr.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn with_errors_and_budgets_are_explicit() {
    let duplicate = Expr::parse("WITH (x=1,x=2) x", Mode::MetricsQl).unwrap_err();
    assert_eq!(
        (duplicate.kind, duplicate.start, duplicate.end),
        (ParseErrorKind::Validation, 10, 11)
    );
    for source in [
        "WITH (x = ) x",
        "WITH (x=up)",
        "WITH (x up) x",
        "WITH (sum=up) sum or x",
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Syntax
        );
    }
    for options in [
        ParseOptions {
            max_depth: 2,
            ..Default::default()
        },
        ParseOptions {
            max_work: 20,
            ..Default::default()
        },
    ] {
        let err =
            Expr::parse_with_options("WITH (x=up) WITH (y=x) y + y", Mode::MetricsQl, options)
                .unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::Limit);
    }
}

#[test]
fn with_function_calls_retain_typed_definitions_and_lexical_scope() {
    let query = parse("WITH (x = up, f(x) = x + x, g(y) = f(y) + 1) g(2) + g(3)");
    let parts = query.children();
    assert_eq!(parts[0].value_type(), "instant");
    assert_eq!(parts[1].value_type(), "scalar");
    assert_eq!(query.value_type(), "scalar");
    let params = parts[1].children()[0].children();
    assert!(params[0].shares_node(&params[1]));
    assert!(!params[0].shares_node(&parts[0]));
    assert_eq!(parts[3].children()[1].children().len(), 1);
    assert!(query.build(Mode::PromQl).is_err());
    for source in [
        "WITH (f(x) = x) f(f(up))",
        "WITH (f(x) = x + 1) (WITH (f(x) = f(x) * 2) f(up))",
        "WITH (f(x) = x, a = f(up)) a + a",
        "WITH (fill(x) = x) up or (fill(down))",
        r#"WITH (fill(s) = s, f(s) = "a" + s) f(fill("b") + "c")"#,
        r#"WITH (fill(s) = s) "a" + (fill("b") + "c")"#,
        r#"WITH (prefix(s) = s, f(s) = "a" + s) f("b" + prefix("c"))"#,
        "WITH (prefix(x) = x) up + on(job) group_right(zone) (prefix(down))",
        "WITH (f(x) = rate(x[5m])) f(up)",
        r#"WITH (f(s) = s + "bar") f("foo")"#,
        r#"WITH (f(s) = "a" + s) f(WITH (v = "b") v)"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(expr.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn with_function_errors_keep_their_kind_and_respect_budgets() {
    for source in [
        "WITH (f(x,x) = x) f(1)",
        "WITH (f(x)=x) f()",
        "WITH (f(x)=x) f(up,down)",
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Validation
        );
    }
    for source in [
        "WITH (f(x) = ) f(1)",
        "WITH (f(x)=x[5m)) f(up)",
        "WITH (f(x)=x + ) f(up)",
        "WITH (f(x)=x",
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Syntax
        );
    }
    for options in [
        ParseOptions {
            max_depth: 3,
            ..Default::default()
        },
        ParseOptions {
            max_work: 25,
            ..Default::default()
        },
    ] {
        let err =
            Expr::parse_with_options("WITH (f(x)=x, g(x)=f(x)) g(up)", Mode::MetricsQl, options)
                .unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::Limit);
    }
}

#[test]
fn selector_parameters_constrain_every_call_without_expanding_the_function() {
    let expr = parse(r#"WITH (pick(m)=m{job="api"}) pick(up) + pick(down offset 1m)"#);
    let body = expr.at_path(&[0, 0]).unwrap();
    assert_eq!(body.node_kind(), "bound_selector");
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.matches("job=").count(), 1);
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    for arg in ["abs(up)", "(up)", "{}", "sum(up)"] {
        let source = format!(r#"WITH (pick(m)=m{{job="api"}}) pick(up) + pick({arg})"#);
        assert_eq!(
            Expr::parse(&source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Validation
        );
    }
    assert!(expr.build(Mode::PromQl).is_err());
}

#[test]
fn direct_subqueries_keep_modifier_named_rhs_unambiguous() {
    for query in [
        "WITH (fill=up) down or (fill[5m:])",
        r#"WITH (prefix=up) down + on() group_left() (prefix{job="db"}[5m:1m])"#,
        "WITH (fill_right=up) down or (fill_right[5m:] offset 1m)",
    ] {
        let text = parse(query).build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn replacement_characters_distinguish_identifier_and_string_escapes() {
    for source in [
        r#"{"a温度�na&e"="a\"<<<<<<<\""}"#,
        r#"WITH (s="a") up{"a�b"=s}"#,
        r#"WITH (f("a�b")=a\ud800b) f(up)"#,
        r#"up{"a�b"="x" or job="api"}"#,
        r#"up{a\ud800="x"}"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            text.len(),
            expr.complexity_for(Mode::MetricsQl).output_bytes
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
    let value = parse(r#"up{job="a�b"}"#).build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&value).build(Mode::MetricsQl).unwrap(), value);
    let prom = r#"up{"a\ufffdb"="x"}"#;
    let expr = Expr::parse(prom, Mode::PromQl).unwrap();
    assert_eq!(expr.build(Mode::PromQl).unwrap(), prom);
    let vm = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(vm, r#"up{"a�b"="x"}"#);
    assert_eq!(parse(&vm).build(Mode::PromQl).unwrap(), prom);
    let metric = Expr::apply("metric", "\u{fffd}", "", &[]).unwrap();
    let built = Expr::apply("=", "\u{fffd}", "\u{fffd}", &[metric]).unwrap();
    let rendered = built.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&rendered).build(Mode::MetricsQl).unwrap(), rendered);
}

#[test]
fn quoted_parameters_share_decoded_identifiers_with_the_body() {
    let source = r#"WITH (f("a\x2db")=a\-b) f(up)+f(down)"#;
    let text = parse(source).build(Mode::MetricsQl).unwrap();
    assert_eq!(text, r#"WITH (f(a\-b) = a\-b) ((f(up) + f(down)))"#);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    for source in [
        r#"WITH (f("a\x2db",a\-b)=up) f(up,down)"#,
        r#"WITH (f("a\x2db")=a\-b) f(up)+f(up,down)"#,
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Validation
        );
    }
}

#[test]
fn modifier_identifiers_obey_vm_escape_width_and_prefix_rules() {
    for source in [
        r#"sum by ("a�b", "a\ufffd", "\ud800", "\😀") (up)"#,
        r#"up + on ("a\x0ab") group_left ("\x00") down"#,
        r#"WITH (sum(x)=x) sum by ("a�b") (up)"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            expr.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
    assert!(Expr::parse(r#"sum by ("\ufffd")(up)"#, Mode::MetricsQl).is_err());
    assert_eq!(
        parse(r#"sum by ("\U0001F600")(up)"#)
            .build(Mode::MetricsQl)
            .unwrap(),
        r#"sum by ("\u0001F600") (up)"#
    );
}

#[test]
fn grouping_label_escape_budgets_are_dialect_specific() {
    let prom = r#"sum by ("Ⅰ") (up)"#;
    let vm = r#"sum by ("\u2160") (up)"#;
    let mut options = ParseOptions::default();
    options.build.limits.max_output_bytes = prom.len();
    let expr = Expr::parse_with_options(prom, Mode::PromQl, options).unwrap();
    assert_eq!(expr.build(Mode::PromQl).unwrap(), prom);
    assert_eq!(expr.complexity().output_bytes, prom.len());
    assert_eq!(expr.build(Mode::MetricsQl).unwrap(), vm);
    // U+10940 is a letter in the pinned Unicode 17 tables. Older Rust
    // versions still escape it in PromQL, making the VM spelling shorter.
    let sidetic = Expr::parse("sum by (\"\u{10940}\") (up)", Mode::PromQl).unwrap();
    let text = sidetic.build(Mode::MetricsQl).unwrap();
    let mut exact = BuildOptions::default();
    exact.limits.max_output_bytes = text.len();
    assert_eq!(text, "sum by (\"\u{10940}\") (up)");
    assert_eq!(
        sidetic.build_with_options(Mode::MetricsQl, exact).unwrap(),
        text
    );
    assert_eq!(
        sidetic.complexity_for(Mode::MetricsQl).output_bytes,
        text.len()
    );
    let shared = Expr::apply("+", "", "", &[expr.clone(), expr]).unwrap();
    for mode in [Mode::PromQl, Mode::MetricsQl] {
        let text = shared.build(mode).unwrap();
        assert_eq!(shared.complexity_for(mode).output_bytes, text.len());
        let mut budget = BuildOptions::default();
        budget.limits.max_output_bytes = text.len() - 1;
        assert!(shared.build_with_options(mode, budget).is_err());
    }
}

#[test]
fn bound_alternatives_include_repeated_names_in_render_limits() {
    let expr =
        parse(r#"WITH (指标=up{zone="us"}) {__name__="指标" or job="api" or __name__="指标"}"#);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.matches("__name__=").count(), 2);
    assert_eq!(text.len(), expr.complexity().output_bytes);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn repeated_calls_reuse_one_immutable_modifier_list() {
    let keys = vec!["job"; 256].join(",");
    let calls = vec!["f(keys)"; 256].join(",");
    let query = parse(&format!(
        "WITH (keys=({keys}), f(x)=sum by(x)(up)) ({calls})"
    ));
    let body = query.at_path(&[2]).unwrap();
    assert!(body
        .at_path(&[0, 0])
        .unwrap()
        .shares_node(&body.at_path(&[255, 0]).unwrap()));
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.len(), query.complexity().output_bytes);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn modifier_parameters_preserve_the_lexical_label_and_expansion_cost() {
    for source in [
        "WITH (f(x)=sum by(x)(up)) f((job,zone,job))",
        "WITH (f(x,y)=a + on(x,y) group_left(y,bar) b) f((foo,xx),())",
        "WITH (f(x)=sum without(x)(up)) f((job))",
    ] {
        let root = parse(source);
        let text = root.build(Mode::MetricsQl).unwrap();
        assert_eq!(text.len(), root.complexity().output_bytes);
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        let mut options = BuildOptions::default();
        options.limits.max_expanded_nodes = root.complexity().expanded_nodes - 1;
        assert!(root.build_with_options(Mode::MetricsQl, options).is_err());
    }
}

#[test]
fn string_unions_are_vm_series_only_during_parsing() {
    let args = [parse(r#""s""#), parse("up")];
    for op in ["series_tuple", "union"] {
        assert!(Expr::apply(op, "", "", &args).is_err());
    }
    assert!(Expr::apply("rate", "", "", &args[..1]).is_err());
    let names = parse(r#"("s", "t")"#);
    assert!(Expr::apply("sum", "", "", &[names]).is_err());
    for source in [
        r#"("s",up)"#,
        r#"-("s","t")"#,
        r#"("s","t") + 1"#,
        r#"rate("s")"#,
    ] {
        let query = parse(source);
        assert!(query.build(Mode::PromQl).is_err());
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
}

#[test]
fn metricsql_series_lists_remain_distinct_from_grouping() {
    for source in ["()", "(a,b)", "(a,b,)", "(up,down) or other"] {
        let query = parse(source);
        let text = query.build(Mode::MetricsQl).unwrap();
        assert_eq!(query.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
    assert_eq!(parse("(up,)").build(Mode::MetricsQl).unwrap(), "up");
    assert_eq!(parse("()").node_kind(), "tuple");
    for source in ["aggr_over_time((),up[5m])", "aggr_over_time((a,b),up[5m])"] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err());
    }
    let names = parse(r#"aggr_over_time(("avg_over_time","max_over_time"),up[5m])"#);
    assert_eq!(names.children()[0].node_kind(), "tuple");
}

#[test]
fn an_exact_metric_name_resolves_to_the_shared_symbol() {
    let expr = parse(r#"WITH (m=up) m + {__name__="m",job="api"}"#);
    let body = expr.at_path(&[1]).unwrap();
    assert!(body
        .at_path(&[0])
        .unwrap()
        .shares_node(&body.at_path(&[1, 0]).unwrap()));
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.len(), expr.complexity().output_bytes);
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn decoded_names_have_stable_escapes_and_exact_output_sizes() {
    for mode in [Mode::MetricsQl, Mode::PromQl] {
        let expr = Expr::parse("foo.bar", mode).unwrap();
        let text = expr.build(mode).unwrap();
        assert_eq!(expr.complexity_for(mode).output_bytes, text.len());
        assert_eq!(Expr::parse(&text, mode).unwrap().build(mode).unwrap(), text);
    }

    // The VM identifier decoder maps E9 to U+00E9. PromQL keeps one byte.
    let source = r#"up{"caf\xe9"="x"}"#;
    for (mode, expected) in [
        (Mode::MetricsQl, r#"up{"café"="x"}"#),
        (Mode::PromQl, r#"up{"\x63\x61\x66\xe9"="x"}"#),
    ] {
        let expr = Expr::parse(source, mode).unwrap();
        assert_eq!(expr.build(mode).unwrap(), expected);
        assert_eq!(expr.complexity_for(mode).output_bytes, expected.len());
        assert_eq!(
            Expr::parse(expected, mode).unwrap().build(mode).unwrap(),
            expected
        );
    }

    for source in [
        r#"WITH (a\x2db(m\ name)=m\ name) a\-b(up)"#,
        r#"WITH (f\,x={job="api"}) up{f\,x}"#,
        r#"WITH (标签={job="api"}) 温度{标签}"#,
        r#"WITH (on=up) down + (on[5m:])"#,
        r#"WITH (sum(x)=x) \sum(up)"#,
        r#"WITH (a\u200bb=up) a\u200bb"#,
        r#"WITH (s="a",x\-y="b") "p"+(s+x\-y)"#,
        r#"sum by(foo\-bar)(up)"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(expr.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
}

#[test]
fn zero_argument_functions_keep_typed_bodies_and_accept_bare_references() {
    for query in [
        "WITH () up",
        "WITH (x()=2) x + x()",
        "WITH (x=up, f(y)=y()) f(x())",
        r#"WITH (s()="api") up{job=s}"#,
        r#"WITH (m()=up[1m]) rate(m{job="api"})"#,
    ] {
        let root = parse(query);
        let text = root.build(Mode::MetricsQl).unwrap();
        assert_eq!(root.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(root.build(Mode::PromQl).is_err());
    }
}

#[test]
fn join_prefix_is_a_typed_child_in_the_vm_tree() {
    let query = parse(r#"WITH (s="src") a + on(job) group_right(zone) prefix s+"_" b"#);
    let join = query.at_path(&[1]).unwrap();
    assert_eq!(join.children().len(), 3);
    assert_eq!(join.at_path(&[2]).unwrap().value_type(), "string");
    let text = query.build(Mode::MetricsQl).unwrap();
    assert_eq!(query.complexity().output_bytes, text.len());
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = text.len() - 1;
    assert!(query.build_with_options(Mode::MetricsQl, options).is_err());
    assert!(query.build(Mode::PromQl).is_err());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn filtering_a_rollup_keeps_its_range_type_and_symbol() {
    let query = parse(r#"WITH (m=up[10m] offset 30s) m{job="api"}"#);
    let body = query.at_path(&[1]).unwrap();
    assert_eq!(body.node_kind(), "bound_selector");
    assert_eq!(body.value_type(), "range");
    let edited = query
        .replace_at(
            &[0],
            &parse("down[5m]"),
            Mode::MetricsQl,
            BuildOptions::default(),
        )
        .unwrap();
    assert!(edited.at_path(&[1]).unwrap().shares_node(&body));
    let text = edited.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(edited.build(Mode::PromQl).is_err());
}

#[test]
fn bound_selectors_keep_the_reference_and_filter_graph_separate() {
    let expr = parse(r#"WITH (m=up) m + m{job="api" or job="db"}"#);
    let uses = expr.at_path(&[1]).unwrap().children();
    assert_eq!(uses[1].node_kind(), "bound_selector");
    let children = uses[1].children();
    assert!(uses[0].shares_node(&children[0]));
    assert_eq!(children[1].node_kind(), "selector_alternatives");
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(expr.build(Mode::PromQl).is_err());
    let mut options = BuildOptions::default();
    options.limits.max_expanded_nodes = expr.complexity().expanded_nodes - 1;
    assert!(expr.build_with_options(Mode::MetricsQl, options).is_err());
    options = BuildOptions::default();
    options.limits.max_output_bytes = text.len() - 1;
    assert!(expr.build_with_options(Mode::MetricsQl, options).is_err());

    let both = r#"WITH (m=up{a="b" or a="c"}) m{x="y" or x="z"}"#;
    assert_eq!(
        Expr::parse(both, Mode::MetricsQl).unwrap_err().kind,
        ParseErrorKind::Validation
    );
}

#[test]
fn filter_lists_share_references_and_account_for_every_branch() {
    let source = r#"WITH (f={job="api"}) up{f or zone="eu",f}"#;
    let expr = parse(source);
    let groups = expr.at_path(&[1]).unwrap().children();
    assert_eq!(groups[0].node_kind(), "filter_reference");
    assert!(groups[0].children()[1].shares_node(&groups[1].children()[1]));
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(expr.build(Mode::PromQl).is_err());
    assert!(Expr::parse("up{f}", Mode::PromQl).is_err());

    // Replacing a source by alternatives emits one reference per branch.
    let branches = parse(r#"{zone="east" or zone="west"}"#);
    let edited = expr
        .replace_at(
            &[1, 0, 0],
            &branches,
            Mode::MetricsQl,
            BuildOptions::default(),
        )
        .unwrap();
    let text = edited.build(Mode::MetricsQl).unwrap();
    assert_eq!(text.matches(",f").count(), 3);
    assert_eq!(edited.complexity().output_bytes, text.len());
    let mut options = BuildOptions::default();
    options.limits.max_expanded_nodes = edited.complexity().expanded_nodes - 1;
    assert!(edited.build_with_options(Mode::MetricsQl, options).is_err());
}

#[test]
fn matcher_bindings_keep_one_reference_and_validate_at_the_value() {
    let source = r#"WITH (s="api") up{job=s,service!=s}"#;
    let expr = parse(source);
    assert!(expr
        .at_path(&[1, 1])
        .unwrap()
        .shares_node(&expr.at_path(&[1, 0, 1]).unwrap()));
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(Expr::parse("up{job=s}", Mode::PromQl).is_err());
    for invalid in [
        r#"WITH (s=1) up{job=s}"#,
        r#"WITH (s="[") up{job=~s}"#,
        "up{job=s}",
    ] {
        let error = Expr::parse(invalid, Mode::MetricsQl).unwrap_err();
        assert_eq!(&invalid[error.start..error.end], "s");
    }
    let pattern = format!(r#"WITH (s="{}") up{{job=~s}}"#, "a".repeat(256));
    let options = ParseOptions {
        max_work: 4096,
        ..Default::default()
    };
    assert_eq!(
        Expr::parse_with_options(&pattern, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
}

#[test]
fn matcher_concatenation_preserves_terms_and_checks_the_complete_regex() {
    let source = r#"WITH (s="ab") up{job=~"[" + s + "]",owner!=s + "-test"}"#;
    let expr = parse(source);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(expr
        .at_path(&[1, 1, 0])
        .unwrap()
        .shares_node(&expr.at_path(&[1, 0, 1, 0, 1]).unwrap()));
    assert!(Expr::parse(r#"up{job="a"+"b"}"#, Mode::PromQl).is_err());

    let invalid = r#"WITH (s="ab") up{job=~"[" + s}"#;
    let err = Expr::parse(invalid, Mode::MetricsQl).unwrap_err();
    assert_eq!(err.kind, ParseErrorKind::Unsupported);
    assert_eq!(&invalid[err.start..err.end], r#""[" + s"#);
}

#[test]
fn regex_budget_includes_each_use_of_a_binding() {
    let source = format!(r#"WITH (s="{}") up{{job=~s+s+s}}"#, "a".repeat(64));
    let options = ParseOptions {
        max_work: 5000,
        ..Default::default()
    };
    assert_eq!(
        Expr::parse_with_options(&source, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    let mut build = BuildOptions::default();
    build.limits.max_output_bytes = 128;
    let expr = parse(&source);
    assert!(expr.complexity().output_bytes < 128);
    let options = ParseOptions {
        build,
        ..Default::default()
    };
    assert_eq!(
        Expr::parse_with_options(&source, Mode::MetricsQl, options)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    assert!(expr
        .build_with_options(Mode::MetricsQl, build)
        .unwrap_err()
        .contains("concatenated regex"));
}

#[test]
fn metricsql_string_sources_keep_rollups_on_the_whole_operation() {
    let value = parse(r#""s""#);
    for (op, arg) in [
        ("range", "5m"),
        ("subquery", "1m"),
        ("offset", "1h"),
        ("at", "1"),
    ] {
        assert!(Expr::apply(op, arg, "", std::slice::from_ref(&value)).is_err());
    }
    let query = parse(r#""s" offset 1h"#);
    let replacement = parse(r#"("a" + ("b")) keep_metric_names"#);
    let edited = query
        .replace_at(&[0], &replacement, Mode::MetricsQl, BuildOptions::default())
        .unwrap();
    let text = edited.build(Mode::MetricsQl).unwrap();
    assert_eq!(text, r#"(("a" + ("b")) keep_metric_names) offset 1h"#);
    assert_eq!(
        edited.complexity_for(Mode::MetricsQl).output_bytes,
        text.len()
    );
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(edited.build(Mode::PromQl).is_err());
}

#[test]
fn timestamp_operands_obey_depth_and_numeric_limits() {
    let options = ParseOptions {
        max_depth: 3,
        ..Default::default()
    };
    let error =
        Expr::parse_with_options("WITH (t=1) up @ (((t)))", Mode::MetricsQl, options).unwrap_err();
    assert_eq!(error.kind, ParseErrorKind::Limit);
    let signed =
        Expr::parse_with_options("up @ +1 @ +2 @ +3[5m]", Mode::MetricsQl, options).unwrap_err();
    assert_eq!(signed.kind, ParseErrorKind::Limit);
    for text in [r#"up @ "now""#, r#"WITH (t="now") up @ t"#] {
        assert_eq!(
            Expr::parse(text, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Validation
        );
    }
    assert!(Expr::parse("up @ (end()-1)", Mode::PromQl).is_err());
    assert!(Expr::apply("offset", "1m", "", &[parse("1")]).is_err());
    assert!(Expr::apply("at_expr", "", "", &[parse("up"), parse("down")]).is_err());
    for text in [
        "up @ +1700000000 offset 1h",
        "up @ -1 offset 1h",
        "up @ +1[5m]",
    ] {
        let tree = parse(text);
        assert_eq!(tree.children().len(), 2);
        assert!(tree.build(Mode::PromQl).is_err());
    }
}

#[test]
fn keep_names_binds_before_operator_balancing_and_respects_parentheses() {
    for (source, expected) in [
        ("abs(up) KEEP_METRIC_NAMES", "abs(up) keep_metric_names"),
        (
            "a + (-b) keep_metric_names",
            "(a + (-(b)) keep_metric_names)",
        ),
        ("a + -b keep_metric_names", "(a + -(b)) keep_metric_names"),
        ("(1 + 2) keep_metric_names", "(1 + 2) keep_metric_names"),
        ("start() keep_metric_names", "start() keep_metric_names"),
        ("end() keep_metric_names", "end() keep_metric_names"),
        (
            "a + b @ end() keep_metric_names",
            "(a + b @ (end() keep_metric_names))",
        ),
        (
            "a + b keep_metric_names * c",
            "(a + (b * c)) keep_metric_names",
        ),
        (
            "a + b * c keep_metric_names",
            "(a + (b * c) keep_metric_names)",
        ),
        (
            "a + (abs(b)) keep_metric_names",
            "(a + abs(b)) keep_metric_names",
        ),
        (
            "a + ((b+c)) keep_metric_names",
            "(a + (b + c)) keep_metric_names",
        ),
        (
            "a + (b+c) keep_metric_names",
            "(a + (b + c) keep_metric_names)",
        ),
    ] {
        let tree = parse(source);
        assert_eq!(tree.build(Mode::MetricsQl).unwrap(), expected);
        assert_eq!(parse(expected).build(Mode::MetricsQl).unwrap(), expected);
        assert!(tree.build(Mode::PromQl).is_err());
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
}

#[test]
fn vm_duration_components_survive_edits_and_keep_their_dialect() {
    for source in ["up offset 1h-5m", "up[1H-5m30s]", "up[0s]", "up[5m: 2i-1s]"] {
        let tree = parse(source);
        let edited = tree
            .replace_at(
                &[0],
                &parse("other"),
                Mode::MetricsQl,
                BuildOptions::default(),
            )
            .unwrap();
        let before = tree.build(Mode::MetricsQl).unwrap();
        let after = edited.build(Mode::MetricsQl).unwrap();
        assert_eq!(before.replace("up", "other"), after);
        assert!(edited.build(Mode::PromQl).is_err());
        assert_eq!(parse(&after).build(Mode::MetricsQl).unwrap(), after);
    }
    assert_eq!(parse("1s-2m").build(Mode::MetricsQl).unwrap(), "1s-2m");
}

#[test]
fn vm_interval_placeholders_keep_automatic_windows_distinct_from_steps() {
    for (source, expected) in [
        ("rate(up[$__rate_interval])", "rate(up[$__rate_interval])"),
        ("up[$__interval:$__rate_interval]", "(up)[:1i]"),
        ("up offset -$__interval", "up offset -1i"),
        ("up @ $__interval", "up @ (1i)"),
        ("1m$__interval", "1m1i"),
    ] {
        let expr = parse(source);
        assert_eq!(expr.build(Mode::MetricsQl).unwrap(), expected);
        assert_eq!(parse(expected).build(Mode::MetricsQl).unwrap(), expected);
        assert!(expr.build(Mode::PromQl).is_err());
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
    assert!(Expr::apply("range", "$__interval", "", &[parse("up")]).is_err());
}

#[test]
fn vm_integers_and_multipliers_are_numeric_leaves() {
    for (text, decimal) in [
        ("0x1E", "30"),
        ("0Xff", "255"),
        ("0b1_010", "10"),
        ("0o_77", "63"),
        ("1KiB", "1024"),
        ("1mi", "1048576"),
        ("1gi", "1073741824"),
        ("1ti", "1099511627776"),
        ("1.5MB", "1500000"),
        ("0_10K", "10000"),
        (".5m", "500000"),
        ("1_000m", "1000000000"),
    ] {
        let tree = parse(text);
        assert!(tree.children().is_empty());
        assert_eq!(tree.build(Mode::MetricsQl).unwrap(), decimal);
    }
    assert_eq!(parse("0x1E+2").build(Mode::MetricsQl).unwrap(), "(30 + 2)");
    assert!(Expr::parse("0x1E+2", Mode::PromQl).is_err());
    assert!(Expr::parse("1MiB", Mode::PromQl).is_err());
}

#[test]
fn exact_name_bytes_are_preserved_in_every_alternative() {
    let expr = parse(r#"{__name__="\xff" or job="api"}"#);
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(text, r#"{__name__="\xff" or job="api",__name__="\xff"}"#);
    assert_eq!(expr.complexity().output_bytes, text.len());
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    assert!(Expr::parse(r#"{__name__="\xfe",__name__="\xff"}"#, Mode::MetricsQl).is_err());
}

#[test]
fn mixed_additions_share_one_string_body_across_many_calls() {
    let pairs = vec![r#"f(up),f("s")"#; 128].join(",");
    let tree = parse(&format!("WITH(f(x)=x+x) sum({pairs})"));
    assert_eq!(tree.children().len(), 2);
    assert_eq!(tree.at_path(&[0, 0]).unwrap().value_type(), "string");
    let text = tree.build(Mode::MetricsQl).unwrap();
    assert_eq!(
        tree.complexity_for(Mode::MetricsQl).output_bytes,
        text.len()
    );
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn mixed_signatures_preserve_string_label_requirements() {
    for body in [
        "count_values(k,x)",
        r#"count_values(k+"s",x)"#,
        "topk_avg(1,x,k)",
        "quantiles(k,0.5,x)",
        "x + on(job) group_left(*) prefix k up",
    ] {
        let source = format!(r#"WITH(f(x,k)={body}) f(up,"a")+f(2,"b")"#);
        let text = parse(&source).build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        for invalid in [r#"f(up,"a")+f(2,1)"#, r#"f(up,1)+f(2,"a")"#] {
            let source = format!("WITH(f(x,k)={body}) {invalid}");
            assert!(Expr::parse(&source, Mode::MetricsQl).is_err(), "{source}");
        }
    }
}

#[test]
fn repeated_timestamp_calls_fit_a_linear_work_budget() {
    let stamps = vec!["up @ x"; 1024].join(",");
    let calls = vec!["f(1)"; 1024].join(",");
    let source = format!("WITH(f(x)=sum({stamps})) sum(f(up),{calls})");
    let options = ParseOptions {
        max_work: 25_000,
        ..ParseOptions::default()
    };
    let expr = Expr::parse_with_options(&source, Mode::MetricsQl, options).unwrap();
    let body = expr.at_path(&[0, 0]).unwrap();
    let stamps = body.children();
    assert!(stamps[0]
        .at_path(&[1])
        .unwrap()
        .shares_node(&stamps[1023].at_path(&[1]).unwrap()));
    let text = expr.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn mixed_calls_cannot_supply_strings_as_timestamps() {
    for timestamp in ["x", "(x+x)", r#"(x+"s")"#] {
        for calls in [r#"f(up)+f("s")"#, r#"f("s")+f(up)"#] {
            let source = format!("WITH(f(x)=up @ {timestamp}) {calls}");
            assert_eq!(
                Expr::parse(&source, Mode::MetricsQl).unwrap_err().kind,
                ParseErrorKind::Validation,
                "{source}"
            );
        }
    }
}

#[test]
fn forwarded_signatures_cache_repeated_nested_calls() {
    let calls = vec!["g(2)"; 512].join(",");
    let source = format!("WITH(f(x)=x+1,g(y)=f(y)+y) sum(g(up),{calls})");
    let options = ParseOptions {
        max_work: 12_000,
        ..ParseOptions::default()
    };
    let tree = Expr::parse_with_options(&source, Mode::MetricsQl, options).unwrap();
    assert_eq!(tree.children().len(), 3);
    assert_eq!(tree.at_path(&[2, 0]).unwrap().value_type(), "instant");
    assert_eq!(tree.at_path(&[2, 512]).unwrap().value_type(), "scalar");
    let text = tree.build(Mode::MetricsQl).unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}

#[test]
fn mixed_arithmetic_uses_the_actual_argument_types() {
    for (source, expected) in [
        (
            r#"WITH(f(x,y)=(x==x)+(y==y)) f("s",2)+f(up,2)"#,
            ["scalar", "instant"],
        ),
        (
            r#"WITH(f(x,y)=(x==y)+(y=="s")) f(2,"s")+f("s","s")"#,
            ["instant", "scalar"],
        ),
        (
            r#"WITH(f(x,y,z)=(x==y)+(y==z)) f(1,1,"a")+f("a","b","c")"#,
            ["instant", "scalar"],
        ),
        (r#"WITH(f(x)=x+1) f(2)+f(up[5m])"#, ["scalar", "instant"]),
        (r#"WITH(f(x)=x+x) f("a")+f(2)"#, ["string", "scalar"]),
        (r#"WITH(f(x)=sum(x)) f(up)+f(2)"#, ["instant", "instant"]),
    ] {
        let tree = parse(source);
        let calls = tree.at_path(&[1]).unwrap().children();
        assert_eq!([calls[0].value_type(), calls[1].value_type()], expected);
        let text = tree.build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(tree.build(Mode::PromQl).is_err());
    }
}

#[test]
fn vm_unary_transforms_retain_mixed_argument_types() {
    for source in [
        r#"abs("s")"#,
        r#"WITH (f(x)=abs(x)) f(up)+f("s")"#,
        r#"WITH (f(x)=scalar(x)) f("1.25")+f(up)"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(expr.build(Mode::PromQl).is_err());
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
}

#[test]
fn string_suffixes_require_an_operation_and_preserve_byte_counts() {
    for source in [
        r#"("a" + ("b")) keep_metric_names"#,
        r#"("a" + ("b") keep_metric_names) * 2"#,
        r#"WITH (s="a",b=s+"pi" keep_metric_names) up{job=~b}"#,
    ] {
        let query = parse(source);
        let text = query.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            text.len(),
            query.complexity_for(Mode::MetricsQl).output_bytes
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(query.build(Mode::PromQl).is_err());
    }
    assert!(Expr::apply("keep_metric_names", "", "", &[parse(r#""a"+"b""#)]).is_err());
}

#[test]
fn keep_names_preserves_template_calls_in_their_original_scope() {
    for source in [
        "WITH (f(x)=abs(x)) a + f(up) keep_metric_names",
        "WITH (m=up) m() keep_metric_names",
        "WITH (f(x)=x() keep_metric_names) f(up)",
        "ru(free, total) keep_metric_names",
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert!(text.contains("keep_metric_names"));
        assert_eq!(expr.complexity().output_bytes, text.len());
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert!(expr.build(Mode::PromQl).is_err());
    }
}

#[test]
fn numeric_binding_escapes_count_only_in_expression_positions() {
    for source in [
        r#"WITH (Inf=up) \Inf{job="a" or zone="b"}"#,
        "WITH (NaN=1m) up[NaN:NaN] offset NaN",
        r#"WITH (Inf="x") a + on() group_left(*) prefix Inf+Inf+"x" b"#,
        r#"WITH (Inf="x") up{job=Inf+Inf+"z" or zone="y"+Inf}"#,
        r#"WITH (Inf="x") \Inf + "z" + Inf"#,
        r#"WITH (with(x)=x) \with(up)"#,
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert_eq!(
            expr.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        let mut options = BuildOptions::default();
        options.limits.max_output_bytes = text.len() - 1;
        assert!(expr.build_with_options(Mode::MetricsQl, options).is_err());
    }
}

#[test]
fn quoted_only_parameter_names_survive_each_reference_position() {
    let name = "a\u{f0000}";
    for (body, argument) in [
        ("up".to_owned(), "up"),
        (format!("sum by (\"{name}\")(up)"), "job"),
        (format!("up{{\"{name}\"}}"), r#"{job="api"}"#),
        (
            format!("{{__name__=\"{name}\",job=\"api\" or zone=\"eu\"}}"),
            "up",
        ),
    ] {
        let expr = parse(&format!("WITH (f(\"{name}\")={body}) f({argument})"));
        let text = expr.build(Mode::MetricsQl).unwrap();
        assert!(text.contains(name));
        assert_eq!(
            expr.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
    }
}

#[test]
fn execution_errors_are_validation_failures_after_a_valid_go_parse() {
    for source in [
        "topk(3,up,down)",
        r#"up @ "1""#,
        r#"up @ ("1")"#,
        "count_values(1,mc_temperature)",
        "quantiles(1,0.5,mc_temperature)",
        "topk_avg(2,mc_temperature,1)",
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Validation,
            "{source}"
        );
    }
}

#[test]
fn filter_loss_and_invalid_aliases_preserve_the_unsupported_diagnostic() {
    for source in [
        r#"WITH (x = {}) x{job="api"}"#,
        "WITH (x = job) sum by(x) (up)",
        "WITH (x = (job,instance)) sum by(x) (up)",
        "WITH (x = job) sum without(x) (up)",
        "WITH (x = job) a + on(x) b",
        "WITH (x = (job,instance)) a + on(x) b",
    ] {
        assert_eq!(
            Expr::parse(source, Mode::MetricsQl).unwrap_err().kind,
            ParseErrorKind::Unsupported,
            "{source}"
        );
    }
}

#[test]
fn invalid_syntax_is_not_reinterpreted() {
    for source in [
        "a + bool b",
        "up @ 1 @ 2",
        "up offset 1h[5m]",
        "up[5m][1m]",
        "up + @",
        "1e1_0",
        "-a*b[5m][1m]",
        "+a*b[5m][1m]",
        "-a*b offset 1h offset 2h",
        "rate(up[.5m])",
        "up offset .5m",
        "up[1h.5m]",
    ] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err(), "{source}");
    }
    for options in [
        ParseOptions {
            max_tokens: 2,
            ..Default::default()
        },
        ParseOptions {
            max_depth: 1,
            ..Default::default()
        },
        ParseOptions {
            max_work: 2,
            ..Default::default()
        },
    ] {
        assert_eq!(
            Expr::parse_with_options("sum(rate(up))", Mode::MetricsQl, options)
                .unwrap_err()
                .kind,
            ParseErrorKind::Limit
        );
    }
}

#[test]
fn modifier_named_metrics_remain_data_in_every_rhs_position() {
    for word in [
        "bool",
        "on",
        "ignoring",
        "group_left",
        "group_right",
        "prefix",
        "fill",
        "fill_left",
        "fill_right",
    ] {
        for name in [word.to_owned(), word.to_ascii_uppercase()] {
            for source in [
                format!("a + ({name})"),
                format!("a + ({name}{{job=\"api\"}} offset 1m)"),
                format!("a + on(job) group_left(zone) ({name})"),
            ] {
                let text = parse(&source).build(Mode::MetricsQl).unwrap();
                assert!(text.contains(&format!("__name__=\"{name}\"")), "{text}");
                assert_eq!(
                    parse(&text).build(Mode::MetricsQl).unwrap(),
                    text,
                    "{source}"
                );
            }
            // The builder shares the same emitter; no parse-only wrapper or
            // extra AST node is needed to keep the RHS unambiguous.
            let metric = Expr::apply("metric", &name, "", &[]).unwrap();
            let sum = Expr::apply("+", "", "", &[parse("a"), metric.clone()]).unwrap();
            assert!(sum.at_path(&[1]).unwrap().shares_node(&metric));
            for mode in [Mode::PromQl, Mode::MetricsQl] {
                let text = sum.build(mode).unwrap();
                assert_eq!(Expr::parse(&text, mode).unwrap().build(mode).unwrap(), text);
            }
        }
    }
}

#[test]
fn aggregate_metric_names_and_exact_name_constraints_follow_vm() {
    for source in [
        "(sum) or up",
        "(SUM) or up",
        "sum{job=\"api\"} or up",
        "sum offset 1h or up",
        "(topk_avg) and (COUNT_VALUES)",
        "up{\"up\"}",
        "{\"up\",\"up\"}",
        "up{__name__=\"up\"}",
        "{__name__=\"\",__name__=\"up\"}",
        "up{__name__=~\"down\",__name__!=\"up\"}",
    ] {
        let text = parse(source).build(Mode::MetricsQl).unwrap();
        assert_eq!(
            parse(&text).build(Mode::MetricsQl).unwrap(),
            text,
            "{source}"
        );
    }
    for source in [
        "sum or up",
        "SUM and up",
        "topk_avg if up",
        "up{__name__=\"down\"}",
        "{__name__=\"up\",__name__=\"down\"}",
        "{\"up\",__name__=\"down\"}",
        "{__name__=\"up\",\"down\"}",
        "up{\"down\"}",
        "{__name__=\"up\",__name__=\"\"}",
    ] {
        assert!(Expr::parse(source, Mode::MetricsQl).is_err(), "{source}");
    }
    // PromQL permits contradictory unnamed exact-name filters (an empty match).
    let source = "{__name__=\"up\",__name__=\"down\"}";
    assert!(Expr::parse(source, Mode::PromQl).is_ok());
}

#[test]
fn scoped_builtins_keep_their_spelling_but_aggregates_normalize() {
    for source in [
        "WITH (abs=up) ABS(other)",
        r"WITH (abs=up) \ABS(other)",
        "WITH (SUM=up) SUM(other)",
    ] {
        let expr = parse(source);
        let text = expr.build(Mode::MetricsQl).unwrap();
        let expected = if source.contains("SUM") {
            "sum (other)"
        } else {
            "ABS(other)"
        };
        assert!(text.contains(expected));
        assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
        assert_eq!(
            expr.complexity_for(Mode::MetricsQl).output_bytes,
            text.len()
        );
        assert!(expr.build(Mode::PromQl).is_err());
    }
}

#[test]
fn function_case_and_contextual_keywords_follow_the_selected_dialect() {
    for (source, expected) in [
        ("RATE(UP[5m])", "rate(UP[5m])"),
        (
            "LaBeL_SeT(UP,\"label\",\"MiXeD\")",
            "label_set(UP, \"label\", \"MiXeD\")",
        ),
    ] {
        assert_eq!(parse(source).build(Mode::MetricsQl).unwrap(), expected);
        assert!(Expr::parse(source, Mode::PromQl).is_err());
    }
    for op in ["and", "or", "unless", "default", "if", "ifnot"] {
        for name in [
            "fill",
            "fill_left",
            "fill_right",
            "FILL",
            "FILL_LEFT",
            "FILL_RIGHT",
        ] {
            for matching in ["", "on(job)"] {
                assert!(
                    Expr::parse(&format!("up {op} {matching} {name}"), Mode::MetricsQl).is_err()
                );
                let text = parse(&format!("up {op} {matching} ({name})"))
                    .build(Mode::MetricsQl)
                    .unwrap();
                assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
            }
        }
    }
    let source = "a + on(job) group_left() prefix";
    assert!(Expr::parse(source, Mode::MetricsQl).is_err());
    assert!(Expr::parse(source, Mode::PromQl).is_ok());
    let text = parse("a + on(job) group_left() (prefix)")
        .build(Mode::MetricsQl)
        .unwrap();
    assert_eq!(parse(&text).build(Mode::MetricsQl).unwrap(), text);
}
