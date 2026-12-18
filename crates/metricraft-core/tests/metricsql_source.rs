use metricraft_core::expression::{BuildOptions, Expr, Mode, ParseErrorKind, ParseOptions};

fn source(text: &str) -> Expr {
    Expr::parse_metricsql_source(text, ParseOptions::default()).unwrap()
}

fn render(expr: &Expr) -> String {
    expr.render_metricsql_source(BuildOptions::default())
        .unwrap()
}

#[test]
fn vm_source_round_trips_without_weakening_build_or_strict_parse() {
    for text in [
        r#"WITH (f(l)=sum by(l)(up),g(job,a)=a) g(zone,f(job))"#,
        r#"WITH (f(job,x)=x) f(zone,sum by(job)(up))"#,
        r#"WITH (a=up @ start(),f(start)=WITH(g(x)=x) g(a)) f(1)"#,
        r#"WITH (a=sum by(job)(up),f(job)=WITH(g(x)=x) g(a)) f(zone)"#,
        r#"WITH(f(x,s)={__name__=s}) f(1,"x")"#,
        r#"WITH(f(s)={__name__=s}) f("s")"#,
        r#"WITH (f(x)=abs(x),abs(y)=f(y)+1,g(t)=t) g(abs(up))"#,
        r#"WITH (f1(x)=ceil(x),ceil(x)=x,a=f1(foo),g(x)=x) g(a)+ceil(foo)"#,
        r#"WITH (a=ABS(up), ABS(x)=down, f(y)=y) f(a) + ABS(up)"#,
        r#"WITH (f(start,x)=x) f(1, up @ start())"#,
        r#"WITH (f(end,x)=x) f(1, up @ end())"#,
        r#"WITH (a=up @ START(), START()=1, f(y)=y) f(a) + START()"#,
        r#"WITH (f(START,x)=x) f(1, up @ START())"#,
        r#"WITH (m={}) m{job="api"}"#,
        r#"topk(3,up,down)"#,
        r#"sum(bottomk(3,up,down))"#,
    ] {
        let tree = Expr::parse_metricsql_source(text, ParseOptions::default())
            .unwrap_or_else(|e| panic!("{text}: {e}"));
        let printed = render(&tree);
        assert_eq!(render(&source(&printed)), printed, "{text}");
        assert!(Expr::parse(text, Mode::MetricsQl).is_err(), "{text}");
        assert!(tree.build(Mode::MetricsQl).is_err(), "{text}");
        assert!(tree.build(Mode::PromQl).is_err(), "{text}");
    }
}

#[test]
fn source_edits_keep_template_structure_and_preserve_siblings() {
    let original = source("WITH (f(start,x)=x) f(1, up @ start())");
    let edited = original
        .replace_metricsql_source_at(&[1, 0], &source("2"), BuildOptions::default())
        .unwrap();
    assert!(original
        .at_path(&[0])
        .unwrap()
        .shares_node(&edited.at_path(&[0]).unwrap()));
    assert!(render(&original).contains("f(1, up @ start())"));
    assert!(render(&edited).contains("f(2, up @ start())"));
    assert!(edited.build(Mode::MetricsQl).is_err());
    let filtered = source(r#"WITH (m={}) m{job="api"}"#);
    let fixed = filtered
        .replace_metricsql_source_at(&[0], &source("up"), BuildOptions::default())
        .unwrap();
    assert!(fixed
        .build(Mode::MetricsQl)
        .unwrap()
        .contains(r#"m{job="api"}"#));
    assert!(render(&filtered).contains(r#"m{job="api"}"#));
    let invalid = source("topk by(job)(3,up,down)");
    let edited = invalid
        .replace_metricsql_source_at(&[0], &source("7"), BuildOptions::default())
        .unwrap();
    assert!(render(&edited).contains("7, up, down"));
    assert!(edited.build(Mode::MetricsQl).is_err());
}

#[test]
fn source_still_enforces_dialect_grammar_and_budgets() {
    for bad in [
        "WITH (f(abs,x)=x) f(1,abs(up))",
        "WITH (f(job,x)=x) f(1,sum by(job)(up))",
        "topk(3,,up)",
        "up{job=~\"[\"}",
        "WITH (m=1) m{job=\"a\"}",
        "up anchored",
    ] {
        assert!(
            Expr::parse_metricsql_source(bad, ParseOptions::default()).is_err(),
            "{bad}"
        );
    }
    let mut limits = ParseOptions::default();
    limits.build.limits.max_expanded_nodes = 2;
    assert_eq!(
        Expr::parse_metricsql_source("topk(3,up,down)", limits)
            .unwrap_err()
            .kind,
        ParseErrorKind::Limit
    );
    assert!(source("topk(3,up,down)")
        .render_metricsql_source(limits.build)
        .is_err());
}

#[test]
fn source_keeps_filter_constraints_at_every_substitution() {
    for bad in [
        r#"WITH (m={}) m{x="y" or x="z"}"#,
        r#"WITH (f(m)=m{x="y" or x="z"}) f({})"#,
        r#"WITH (f(a)={__name__=a,job="api"}) f("a")"#,
        r#"WITH (m=up{job="a" or job="b"},f(s)=WITH(n={__name__=s}) n{zone="a" or zone="b"}) f("m")"#,
    ] {
        assert!(
            Expr::parse_metricsql_source(bad, ParseOptions::default()).is_err(),
            "{bad}"
        );
    }
    let template = source(
        r#"WITH (m=up{job="a" or job="b"},f(s)=WITH(n={__name__=s}) n{zone="a" or zone="b"}) f("up")"#,
    );
    assert!(template
        .replace_metricsql_source_at(&[2, 0], &source(r#""m""#), BuildOptions::default())
        .is_err());
    let selection = source(r#"WITH (m=up) m{x="y" or x="z"}"#);
    assert!(selection
        .replace_metricsql_source_at(&[0], &source("{}"), BuildOptions::default())
        .is_err());
}

#[test]
fn rebound_modifiers_check_the_expanded_argument_in_its_caller() {
    for arg in ["a", "id(a)", "(zone,a)"] {
        let query = format!("WITH (a=1,id(v)=v,f(job,x)=x) f({arg},sum by(job)(up))");
        assert!(Expr::parse_metricsql_source(&query, ParseOptions::default()).is_err());
        let valid = source(&query.replace("a=1", "a=service"));
        assert!(valid
            .replace_metricsql_source_at(&[0], &source("up+down"), BuildOptions::default())
            .is_err());
    }
    let metrics = (0..256)
        .map(|n| format!("m{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let uses = vec!["sum by(job)(up)"; 256].join("+");
    let text = format!("WITH(f(job,x)=x) f(({metrics}),{uses})");
    assert!(render(&source(&text)).contains("m255"));
}

#[test]
fn rebound_labels_follow_unfiltered_aliases_and_reuse_constant_bodies() {
    let rule = "WITH (m=service,a=m{},f(job,x)=x) f(a,sum by(job)(up))";
    let repeated =
        r#"WITH (m=service,a={__name__="m" or __name__="m"},f(job,x)=x) f(a,sum by(job)(up))"#;
    assert_eq!(
        render(&source(&render(&source(repeated)))),
        render(&source(repeated))
    );
    let constrained = repeated.replace("m=service", r#"m=service{env="prod"}"#);
    assert!(Expr::parse_metricsql_source(&constrained, ParseOptions::default()).is_err());
    let tree = source(rule);
    assert_eq!(render(&source(&render(&tree))), render(&tree));
    let filtered = source(r#"{env="prod"}"#);
    assert!(tree
        .replace_metricsql_source_at(&[1, 1], &filtered, BuildOptions::default())
        .is_err());
    assert!(Expr::parse_metricsql_source(
        &rule.replace("m{}", r#"m{env="prod"}"#),
        ParseOptions::default()
    )
    .is_err());
    let labels = vec![r#"__name__="up""#; 128].join(",");
    let calls = (0..128)
        .map(|i| format!("g(m{i})"))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!("WITH (g(x)={{{labels}}},f(job,x)=x) f(({calls}),sum by(job)(u))");
    assert!(render(&source(&text)).contains("g(m127)"));
}

fn resolve(expr: &Expr) -> Expr {
    expr.resolve_metricsql(BuildOptions::default(), ParseOptions::default().max_work)
        .unwrap()
}

#[test]
fn expansion_shares_inputs_and_keeps_occurrence_edits_independent() {
    let root = source("WITH (x=up) x+x");
    let resolved = resolve(&root);
    let original = root.at_path(&[0]).unwrap();
    assert!(resolved.at_path(&[0]).unwrap().shares_node(&original));
    assert!(resolved.at_path(&[1]).unwrap().shares_node(&original));
    assert!(resolve(&resolved).shares_node(&resolved));
    let edited = resolved
        .replace_at(
            &[0],
            &source("down"),
            Mode::MetricsQl,
            BuildOptions::default(),
        )
        .unwrap();
    assert!(edited.at_path(&[1]).unwrap().shares_node(&original));
    assert_eq!(render(&edited), "(down + up)");
    assert_eq!(render(&resolved), "(up + up)");
    assert!(render(&root).starts_with("WITH"));
}

#[test]
fn arguments_expand_again_in_the_declaration_prefix() {
    for (text, expected) in [
        (
            "WITH (f(job,x)=x) f(zone,sum by(job)(up))",
            "sum by (zone) (up)",
        ),
        ("WITH (f(start,x)=x) f(2,up @ start())", "up @ (2)"),
        (
            "WITH (a=ABS(up), ABS(x)=down, f(y)=y) f(a) + ABS(up)",
            "(down + down)",
        ),
        ("WITH(f(x)=x+y,y=up) f(down)", "(down + y)"),
        ("WITH(x=up[5m]) x offset 1h", "(up[5m]) offset 1h"),
        ("WITH (x=10m) rate(up[x])", "rate(up[10m])"),
    ] {
        let root = source(text);
        let expanded = resolve(&root);
        assert_eq!(expanded.build(Mode::MetricsQl).unwrap(), expected, "{text}");
        assert_eq!(render(&source(expected)), expected);
        assert!(render(&root).contains("WITH"));
    }
}

#[test]
fn modifier_names_must_agree_across_all_alternatives() {
    for text in [
        r#"WITH (f(job,x)=x) f({__name__="service" or __name__="service"},sum by(job)(up))"#,
        r#"WITH (f(x)=sum by(x)(up)) f({__name__="service" or __name__="service"})"#,
    ] {
        assert_eq!(render(&resolve(&source(text))), "sum by (service) (up)");
    }
    for branch in [r#"__name__="another""#, r#"__name__="service",job="x""#] {
        let query =
            format!(r#"WITH(f(job,x)=x) f({{__name__="service" or {branch}}},sum by(job)(up))"#);
        assert!(Expr::parse_metricsql_source(&query, ParseOptions::default()).is_err());
    }
}

#[test]
fn resolution_limits_expanded_occurrences_and_rechecks_execution() {
    assert!(source("topk(3,up,down)")
        .resolve_metricsql(BuildOptions::default(), 1000)
        .is_err());
    let root = source("WITH(f(x)=x+x) f(f(f(f(f(f(up))))))");
    let opts = BuildOptions::default();
    assert!(root.resolve_metricsql(opts, 1).is_err());
    let mut small = opts;
    small.limits.max_expanded_nodes = 32;
    assert!(root
        .resolve_metricsql(small, 10000)
        .unwrap_err()
        .contains("max_expanded_nodes"));
    small = opts;
    small.limits.max_output_bytes = 128;
    assert!(root
        .resolve_metricsql(small, 10000)
        .unwrap_err()
        .contains("max_output_bytes"));
    assert!(render(&resolve(&root)).len() > 128);
}

#[test]
fn rebinding_a_modifier_distinguishes_arguments_from_declarations() {
    for binding in ["job=up", "job()=up", "job=(up,down)"] {
        let text = format!("WITH(a=sum by(job)(up),{binding},f(x)=x) f(a)");
        assert!(Expr::parse_metricsql_source(&text, ParseOptions::default()).is_err());
    }
    for (text, expected) in [
        (
            "WITH(a=sum by(job)(up),job=(),f(x)=x) f(a)",
            "sum by () (up)",
        ),
        (
            "WITH(a=sum by(job)(up),job(x)=up,f(x)=x) f(a)",
            "sum by (job) (up)",
        ),
        (
            "WITH(a=sum by(job)(up),job=up,f(job,x)=x) f(down,a)",
            "sum by (down) (up)",
        ),
    ] {
        assert_eq!(render(&resolve(&source(text))), expected);
    }
}

#[test]
fn rebinding_replaces_the_aggregate_including_its_limit() {
    for (text, expected) in [
        ("WITH (a=sum(up) limit 1,sum(x)=x,f(y)=y) f(a)", "up"),
        (
            "WITH (a=sum(up) limit 1,sum(x)=max(x) limit 2,f(y)=y) f(a)",
            "max (up) limit 2",
        ),
        (
            "WITH (a=sum(up) by(foo) limit 3,sum(x)=max(x),f(y)=y) f(a)",
            "max (up)",
        ),
        ("WITH (a=sum(up) limit 1,f(y)=y) f(a)", "sum (up) limit 1"),
    ] {
        assert_eq!(render(&resolve(&source(text))), expected);
    }
}

#[test]
fn work_includes_validation_walks_and_discarded_duration_copies() {
    let options = BuildOptions::default();
    let plain = source("up+down");
    assert!(plain
        .resolve_metricsql(options, 1)
        .unwrap_err()
        .contains("max_work"));
    let body = (0..32)
        .map(|i| format!("ignore(f(m{i}))"))
        .collect::<Vec<_>>()
        .join(",");
    for value in ["x[d]", "x[d:d]", "x offset d"] {
        let long = "1s".repeat(512);
        let text = format!("WITH(d={long}, f(x)={value}, ignore(x)=up) ({body})");
        let expr = source(&text);
        let err = expr.resolve_metricsql(options, 12_000).unwrap_err();
        assert!(err.contains("max_work"), "{err}");
        assert_eq!(resolve(&expr).children().len(), 32);
    }
}
