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
