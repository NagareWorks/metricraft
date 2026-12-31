use metricraft_core::{
    expression::{diagnose_query, BuildOptions, Diagnostic, Location, ParseOptions, Severity},
    rules::{RuleFile, RuleKind},
    Expr,
    Mode::{self, MetricsQl, PromQl},
};

fn check(source: &str, mode: Mode) -> Vec<Diagnostic> {
    diagnose_query(source, mode, Default::default())
}

fn metric() -> Expr {
    Expr::apply("metric", "requests_total", "", &[]).unwrap()
}

#[test]
fn saved_and_constructed_queries_identify_the_same_counter_operation() {
    let sum = Expr::apply("sum", "", "", &[metric()]).unwrap();
    let window = Expr::apply("subquery", "5m", "1m", &[sum]).unwrap();
    for op in ["rate", "irate", "increase"] {
        let rate = Expr::apply("call", op, "", &[window.clone()]).unwrap();
        let query = Expr::apply("call", "abs", "", &[rate]).unwrap();
        for mode in [PromQl, MetricsQl] {
            let text = query.build(mode).unwrap();
            let found = query.diagnose(mode, BuildOptions::default());
            assert_eq!(found, check(&text, mode), "{text}");
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].code, "counter.aggregate_before_rate");
            assert_eq!(found[0].severity, Severity::Warning);
            assert_eq!(found[0].location, Location::Path(vec![0]));
            assert_eq!(query.at_path(&[0]).unwrap().node_name(), Some(op));
            assert_eq!(query.build(mode).unwrap(), text);
        }
    }
    assert_eq!(
        check("rate(sum(requests_total))", MetricsQl)[0].code,
        "counter.aggregate_before_rate"
    );
}

#[test]
fn shared_occurrences_keep_distinct_editable_paths() {
    let selector = Expr::parse(r#"{job=~".+"}"#, PromQl).unwrap();
    let query = Expr::apply("+", "", "", &[selector.clone(), selector.clone()]).unwrap();
    let found = query.diagnose(PromQl, Default::default());
    assert_eq!(found.len(), 2);
    for (slot, issue) in found.iter().enumerate() {
        assert_eq!(issue.code, "cost.broad_selector");
        assert_eq!(issue.severity, Severity::Warning);
        assert_eq!(issue.location, Location::Path(vec![slot]));
        assert!(query.at_path(&[slot]).unwrap().shares_node(&selector));
    }
}

#[test]
fn only_warn_when_the_risky_shape_is_present() {
    for mode in [PromQl, MetricsQl] {
        for source in [
            "sum(rate(requests_total[5m]))",
            "sum(up) + rate(requests_total[5m])",
            r#"up{job=~".+"}"#,
            r#"{job=~"api|web"}"#,
            r#"{job=~".+",region="east"}"#,
            "max_over_time(up[1d:])",
            "max_over_time(up[9999s:1s])",
        ] {
            assert!(check(source, mode).is_empty(), "{mode:?} {source}");
        }
        assert!(check("max_over_time(up[89999ms:9ms])", mode).is_empty());
        assert_eq!(
            check("max_over_time(up[90s:9ms])", mode)[0].code,
            "cost.dense_subquery"
        );
        let dense = check("max_over_time(up[10000s:1s])", mode);
        assert_eq!(dense.len(), 1);
        assert_eq!(dense[0].code, "cost.dense_subquery");
        assert_eq!(dense[0].severity, Severity::Warning);
        assert_eq!(dense[0].location, Location::Path(vec![0]));
    }
    assert!(check("up[(step())]", PromQl).is_empty());
    assert!(check("up[1d:1i]", MetricsQl).is_empty());
}

#[test]
fn computed_subqueries_only_warn_for_known_positive_intervals() {
    let expected = check("up[10000s:1s]", PromQl);
    for source in [
        "up[(10000s):1s]",
        "up[100s:(100s - 99990ms)]",
        "up[(10s):(3ms / 2)]",
        "up[10s:(1ms / 2 + 1ms / 2)]",
        "up[(6h + 4h) / 2:min_of(2s, 1s)]",
        "up[max_of(1h, 3h):(1s)]",
        "up[10000s:(2s - 1s)]",
    ] {
        assert_eq!(check(source, PromQl), expected, "{source}");
    }
    for source in [
        "up[(1d * 2):]",
        "up[1d:(100ms + 200ms - 300ms)]",
        "up[99999ms:(100s - 99990ms)]",
        "up[(10000s):1001ms]",
        "up[10s:(1ms / 2)]",
        "up[(1e6 * 1e6):1s]",
        "up[(1d + range()):1s]",
        "up[1d:max_of(step(), 1s)]",
        "up[1d:(1s - 1s)]",
        "up[1d:(1s - 2s)]",
        "up[1d:(1s / (3 - 3))]",
    ] {
        assert!(check(source, PromQl).is_empty(), "{source}");
    }
    assert_eq!(
        check("up[(1s / 0s):1s]", PromQl)[0].code,
        "query.validation"
    );
}

#[test]
fn distinguish_selector_fragments_from_independent_queries() {
    let mut options = ParseOptions::default();
    options.build.experimental_functions = true;
    assert!(diagnose_query(r#"info(up, {job=~".+"})"#, PromQl, options).is_empty());
    assert_eq!(
        diagnose_query(r#"info({job=~".+"})"#, PromQl, options)[0].code,
        "cost.broad_selector"
    );
    for source in [
        r#"WITH (s="east") {job=~".+",region=s}"#,
        r#"WITH (f={job=~".+"}) up{f}"#,
        r#"up{job=~".+" or env="qa"}"#,
    ] {
        assert!(check(source, MetricsQl).is_empty(), "{source}");
    }
    assert_eq!(
        check(r#"WITH (s="east") {job=~".+"}"#, MetricsQl)[0].code,
        "cost.broad_selector"
    );
    assert_eq!(
        check("rate(sum(up) limit 1)", MetricsQl)[0].code,
        "counter.aggregate_before_rate"
    );
}

#[test]
fn check_with_selectors_at_vector_uses_only() {
    for source in [
        r#"WITH (f={job=~".+"}) f"#,
        r#"WITH (f={job=~".+"}, other=f) other"#,
        r#"WITH (f={job=~".+"}) up{f} or f"#,
        r#"WITH (f={job=~".+"}, other=(f)) other"#,
        r#"WITH (f=WITH (x=up) {job=~".+"}) f"#,
        r#"WITH (f(x)={job=~".+"}) f(up)"#,
        r#"WITH (f={job=~".+"}, g(x)=f) g(up)"#,
        r#"WITH (f(x)=x, a={job=~".+"}) f(a)"#,
        r#"WITH (f(x)=x, g(x)=f(x)) g({job=~".+"})"#,
        r#"WITH (f(x)=x{}) f({job=~".+"})"#,
        r#"WITH (f(x)=x{}, g(y)=f(y)) g({job=~".+"})"#,
        r#"WITH (a={job=~".+"}) a{}"#,
        r#"WITH (f(x)=sum(x)) f({job=~".+"})"#,
        r#"WITH (f(x)=up + x) f({job=~".+"})"#,
        r#"WITH (f(x)=x, g(x)=sum(f(x))) g({job=~".+"})"#,
    ] {
        let found = check(source, MetricsQl);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(found[0].code, "cost.broad_selector", "{source}");
        let query = Expr::parse(source, MetricsQl).unwrap();
        let Location::Path(path) = &found[0].location else {
            panic!("expected a reference path")
        };
        let reference = query.at_path(path).unwrap();
        assert!(matches!(reference.template_role(), "value" | "call"));
        assert_eq!(path[0], query.child_refs().len() - 1, "{source}");
    }
    for source in [
        r#"WITH (f={job=~".+"}) WITH (f=up) f"#,
        r#"WITH (f=up, g=(f)) WITH (f={job=~".+"}) g"#,
        r#"WITH (f(x)=up{x}) f({job=~".+"})"#,
        r#"WITH (f(x)=x{region="east"}) f({job=~".+"})"#,
        r#"WITH (a={job=~".+"}) a{region="east"}"#,
        r#"WITH (f(x)=up) f({job=~".+"})"#,
        r#"WITH (f(x)=up) f(sum({job=~".+"}))"#,
        r#"WITH (f=sum({job=~".+"})) up"#,
    ] {
        assert!(check(source, MetricsQl).is_empty(), "{source}");
    }
}

#[test]
fn counter_advice_follows_lexical_bindings_at_their_use_sites() {
    for (source, path) in [
        ("WITH (a=sum(up), b=a) increase(b)", vec![2, 0]),
        ("rate((WITH (v=sum(up)) v))", vec![0, 1]),
        ("rate((WITH (v=up) sum(v)))", vec![]),
        ("WITH (id(x)=x) irate(id(sum(up)))", vec![1, 0]),
        ("WITH (f(x)=rate(x[5m])) f(sum(up))", vec![1]),
        ("WITH (f(x)=rate(x{})) f(sum(up))", vec![1]),
        ("WITH (f(x)=x{}) rate(f(sum(up)))", vec![1, 0]),
        (
            "WITH (v=sum(up), f(x)=rate(v)) WITH (v=up) f(v)",
            vec![2, 1],
        ),
    ] {
        let found = check(source, MetricsQl);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(found[0].code, "counter.aggregate_before_rate");
        assert_eq!(found[0].location, Location::Path(path));
    }
    for source in [
        "WITH (v=rate(sum(up))) up",
        "WITH (f(x)=up) f(rate(sum(up)))",
        "WITH (f(x)=rate(abs(x))) f(sum(up))",
        "WITH (f(x)=rate(x{})) f(abs(sum(up)))",
        "WITH (x=sum(up), y=up) x + rate(y)",
        "WITH (v=sum(up)) WITH (v=up) rate(v)",
    ] {
        assert!(check(source, MetricsQl).is_empty(), "{source}");
    }
    let filtered = check(r#"WITH (f(x)=rate(x{job="api"})) f(sum(up))"#, MetricsQl);
    assert_eq!(filtered[0].code, "query.validation");
    let both = check(r#"WITH (v=rate(sum({job=~".+"}))) v"#, MetricsQl);
    assert_eq!(both.len(), 2);
    assert_eq!(both[0].code, "counter.aggregate_before_rate");
    assert_eq!(both[1].code, "cost.broad_selector");
    assert!(both.iter().all(|d| d.location == Location::Path(vec![1])));
}

#[test]
fn reference_work_tracks_bindings_not_expanded_occurrences() {
    let mut bindings = vec!["a0=up".to_owned()];
    for i in 1..=19 {
        let prev = i - 1;
        bindings.push(format!("a{i}=a{prev}+a{prev}"));
    }
    let chain = format!("WITH ({}) a19", bindings.join(","));
    assert!(check(&format!("{chain} + sum(rate(foo))"), MetricsQl).is_empty());
    let found = check(&format!("{chain} + rate(sum(foo))"), MetricsQl);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, "counter.aggregate_before_rate");
    assert_eq!(found[0].location, Location::Path(vec![20, 1]));

    // The same value may be used normally and as a counter input. Calls at
    // the same nesting depth can also bind different arguments.
    for query in [
        "WITH (x=sum(foo), y=x + rate(x)) y",
        "WITH (a=sum(foo), f(x)=WITH (y=x) rate(y), v=f(up)+f(a)) v",
    ] {
        assert_eq!(
            check(query, MetricsQl)[0].code,
            "counter.aggregate_before_rate"
        );
    }
}

#[test]
fn repeated_calls_reuse_parameter_uses_not_argument_values() {
    let mut bindings = vec!["a0(x)=x".to_owned()];
    for i in 1..=19 {
        let prev = i - 1;
        bindings.push(format!("a{i}(x)=a{prev}(x)+a{prev}(x)"));
    }
    let chain = format!("WITH ({}) a19(up)", bindings.join(","));
    for suffix in ["sum(rate(foo))", "avg_over_time(foo[5m:1m])"] {
        assert!(check(&format!("{chain} + {suffix}"), MetricsQl).is_empty());
    }
    let found = check(&format!("{chain} + rate(sum(foo))"), MetricsQl);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].location, Location::Path(vec![20, 1]));

    for source in [
        "WITH (f(x)=x+rate(x), v=f(up)+f(sum(foo))) v",
        "WITH (f(x)=WITH (g(y)=rate(x)+y) g(up), v=f(up)+f(sum(foo))) v",
        "WITH (f(x)=rate(x), g(x)=f(x), v=g(up)+g(sum(foo))) v",
        "WITH (f(x)=rate(x), v=f(up)+f(f(sum(foo)))) v",
    ] {
        let found = check(source, MetricsQl);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(found[0].code, "counter.aggregate_before_rate", "{source}");
    }
    assert!(check("WITH (f(x,y)=rate(x), v=f(up,sum(foo))) v", MetricsQl).is_empty());
}

#[test]
fn nested_arguments_are_checked_once_per_input_context() {
    let nest = |value| {
        format!(
            "WITH (f(x)=x+rate(x)) {}{value}{}",
            "f(".repeat(21),
            ")".repeat(21)
        )
    };
    for suffix in ["sum(rate(foo))", "avg_over_time(foo[5m:1m])"] {
        let safe = format!("{} + {suffix}", nest("up"));
        assert!(check(&safe, MetricsQl).is_empty());
        let risky = format!("{} + {suffix}", nest("sum(up)"));
        let found = check(&risky, MetricsQl);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, "counter.aggregate_before_rate");
        assert_eq!(found[0].location, Location::Path(vec![1, 0]));
    }
}

#[test]
fn filtered_selector_alternatives_are_order_independent() {
    for filters in [r#"job="api" or job=~".+""#, r#"job=~".+" or job="api""#] {
        let base = format!("WITH (v={{{filters}}})");
        let filtered = check(&format!(r#"{base} v{{region="east"}}"#), MetricsQl);
        assert!(filtered.is_empty(), "{filters}: {filtered:?}");
        let sibling = check(
            &format!(r#"{base} (v{{region="east"}}, {{pod=~".+"}})"#),
            MetricsQl,
        );
        assert_eq!(sibling.len(), 1, "{filters}: {sibling:?}");
        assert_eq!(sibling[0].location, Location::Path(vec![1, 1]));
        let unfiltered = check(&format!("{base} v"), MetricsQl);
        assert_eq!(unfiltered.len(), 1);
        assert_eq!(unfiltered[0].code, "cost.broad_selector");
    }
}

#[test]
fn narrow_alternatives_do_not_trigger_expansion_at_each_use() {
    let selectors = vec![r#"{job="api" or job="web"}"#; 750].join(",");
    let uses = vec!["v"; 750].join(",");
    let query = format!("WITH (v=({selectors})) ({uses})");
    let found = check(&query, MetricsQl);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn repeated_subquery_uses_keep_independent_warning_paths() {
    let query = "WITH (v=max_over_time(up[2h47m:1s]), w=max_over_time(up[1h:1s])) (v, w, v, w)";
    let found = check(query, MetricsQl);
    assert_eq!(found.len(), 2, "{found:?}");
    for (warning, slot) in found.iter().zip([0, 2]) {
        assert_eq!(warning.code, "cost.dense_subquery");
        assert_eq!(warning.location, Location::Path(vec![2, slot]));
    }
}

#[test]
fn filtered_references_still_evaluate_their_timestamps() {
    for (query, code) in [
        (
            r#"WITH (v={job=~".+"} @ scalar(rate(sum(foo)))) v{job="api"}"#,
            "counter.aggregate_before_rate",
        ),
        (
            r#"WITH (v=up @ scalar({job=~".+"})) v{job="api"}"#,
            "cost.broad_selector",
        ),
    ] {
        let found = check(query, MetricsQl);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, code);
        assert_eq!(found[0].location, Location::Path(vec![1, 0]));
    }
}

#[test]
fn target_errors_use_the_existing_validation_rules_and_suppress_advice() {
    let mut options = ParseOptions::default();
    options.build.experimental_functions = true;
    options.build.syntax_features = 8;
    for (source, code) in [
        ("abs(limitk(2, up))", "promql.experimental_functions"),
        ("abs(a + fill(0) b)", "promql.fill"),
    ] {
        let parsed = Expr::parse_with_options(source, PromQl, options).unwrap();
        let strict = parsed.diagnose(PromQl, Default::default());
        assert_eq!(strict, check(source, PromQl));
        assert_eq!(strict.len(), 1);
        assert_eq!(strict[0].severity, Severity::Error);
        assert_eq!(strict[0].code, code);
        assert_eq!(strict[0].location, Location::Path(vec![0]));
        assert_eq!(strict[0].reason, parsed.build(PromQl).unwrap_err());
        assert!(parsed.diagnose(PromQl, options.build).is_empty());
        assert!(diagnose_query(source, PromQl, options).is_empty());
    }
    assert_eq!(check("1 == 2", PromQl)[0].code, "query.validation");
    let vm = Expr::parse("abs(median(up))", MetricsQl).unwrap();
    let issue = vm.diagnose(PromQl, Default::default());
    assert_eq!(issue[0].code, "query.dialect");
    assert_eq!(issue[0].location, Location::Path(vec![0]));
    assert_eq!(check("abs(median(up))", PromQl)[0].code, "query.dialect");
    assert!(vm.diagnose(MetricsQl, Default::default()).is_empty());
}

#[test]
fn rule_errors_use_decoded_utf8_bytes_and_do_not_block_siblings() {
    let yaml = r#"groups:
- name: 网关
  rules:
  - alert: Down
    expr: 'up{job="服务"} + )'
  - alert: Down
    expr: 'up'
  - record: aggregate
    expr: rate(sum(requests_total)[1h:1m])
"#;
    let file = RuleFile::parse("rules.yml", yaml, PromQl).unwrap();
    let report = file.diagnose(0, 0).unwrap();
    assert_eq!(
        (report.path, report.group_name, report.name),
        ("rules.yml", "网关", "Down")
    );
    assert_eq!(
        (report.group, report.rule, report.kind),
        (0, 0, RuleKind::Alert)
    );
    let issue = &report.diagnostics[0];
    assert_eq!(issue.severity, Severity::Error);
    assert_eq!(issue.code, "query.syntax");
    let Location::Source(bytes) = &issue.location else {
        panic!("expected source bytes")
    };
    assert_eq!(&file.groups()[0].rules[0].expr[bytes.clone()], ")");
    assert!(file.diagnose(0, 1).unwrap().diagnostics.is_empty());
    let record = file.diagnose(0, 2).unwrap();
    assert_eq!(record.kind, RuleKind::Record);
    assert_eq!(record.diagnostics[0].code, "counter.aggregate_before_rate");
    assert!(file.diagnose(1, 0).is_err());
}

#[test]
fn respect_input_and_expansion_limits_before_walking_occurrences() {
    let options = ParseOptions {
        max_input_bytes: 1,
        ..Default::default()
    };
    assert_eq!(diagnose_query("up", PromQl, options)[0].code, "query.limit");
    let mut query = metric();
    for _ in 0..55 {
        query = Expr::apply("+", "", "", &[query.clone(), query]).unwrap();
    }
    assert_eq!(
        query.diagnose(PromQl, Default::default())[0].code,
        "query.limit"
    );
}

#[test]
fn bound_the_total_size_of_paths_in_a_shared_graph() {
    let mut query = Expr::parse(r#"{job=~".+"}"#, PromQl).unwrap();
    for _ in 0..13 {
        query = Expr::apply("+", "", "", &[query.clone(), query]).unwrap();
    }
    let issues = query.diagnose(PromQl, Default::default());
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code, "analysis.limit");
    assert_eq!(issues[0].severity, Severity::Error);
}
