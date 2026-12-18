use metricraft_core::expression::{BuildOptions, Expr, Mode};

fn metric(name: &str) -> Expr {
    Expr::apply("metric", name, "", &[]).unwrap()
}
fn number(value: &str) -> Expr {
    Expr::apply("number", value, "", &[]).unwrap()
}
fn string(value: &str) -> Expr {
    Expr::apply("string", value, "", &[]).unwrap()
}
fn rate(name: &str, window: &str) -> Expr {
    let range = Expr::apply("range", window, "", &[metric(name)]).unwrap();
    Expr::apply("call", "rate", "", &[range]).unwrap()
}

#[test]
fn threshold_edit_shares_query_and_preserves_original() {
    let query = rate("requests_total", "5m");
    let original = Expr::apply(">", "", "", &[query.clone(), number("100")]).unwrap();
    assert_eq!(original.node_kind(), "binary");
    assert_eq!(original.value_type(), "instant");
    assert_eq!(original.children().len(), 2);
    assert!(original.at_path(&[]).unwrap().shares_node(&original));
    let updated = original
        .replace_at(&[1], &number("200"), Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert!(updated.at_path(&[0]).unwrap().shares_node(&query));
    assert!(!updated.shares_node(&original));
    assert_eq!(
        original.build(Mode::PromQl).unwrap(),
        "(rate(requests_total[5m]) > 100)"
    );
    assert_eq!(
        updated.build(Mode::PromQl).unwrap(),
        "(rate(requests_total[5m]) > 200)"
    );
    let unchanged = original
        .replace_at(&[0], &query, Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert!(unchanged.shares_node(&original));
    let retained = updated.at_path(&[0]).unwrap();
    drop(updated);
    drop(original);
    drop(query);
    assert_eq!(
        retained.build(Mode::PromQl).unwrap(),
        "rate(requests_total[5m])"
    );
}

#[test]
fn editing_one_occurrence_preserves_shared_sibling() {
    let shared = rate("requests_total", "5m");
    let original = Expr::apply("+", "", "", &[shared.clone(), shared.clone()]).unwrap();
    let replacement = rate("requests_total", "10m");
    let updated = original
        .replace_at(&[0], &replacement, Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert!(updated.at_path(&[1]).unwrap().shares_node(&shared));
    assert!(updated.at_path(&[0]).unwrap().shares_node(&replacement));
    assert!(original.at_path(&[0]).unwrap().shares_node(&shared));
    assert_eq!(
        updated.build(Mode::PromQl).unwrap(),
        "(rate(requests_total[10m]) + rate(requests_total[5m]))"
    );
}

#[test]
fn changed_path_does_not_expand_a_shared_dag() {
    let mut original = number("1");
    for _ in 0..14 {
        original = Expr::apply("+", "", "", &[original.clone(), original.clone()]).unwrap();
    }
    let updated = original
        .replace_at(
            &[0; 14],
            &number("2"),
            Mode::PromQl,
            BuildOptions::default(),
        )
        .unwrap();
    assert!(updated
        .at_path(&[1])
        .unwrap()
        .shares_node(&original.at_path(&[1]).unwrap()));
    // A deep copy would exceed this unique-node diagnostic budget.
    assert!(!updated.inspect(true, 65536, 1000).unwrap().is_empty());
}

#[test]
fn edits_recheck_types_dialects_scopes_and_limits() {
    let original = rate("requests_total", "5m");
    let computed = Expr::apply("+", "", "", &[metric("a"), metric("b")]).unwrap();
    assert!(original
        .replace_at(&[0], &number("1"), Mode::PromQl, BuildOptions::default())
        .is_err());
    // A computed expression under a bare range is valid only in MetricsQL.
    assert!(original
        .replace_at(&[0, 0], &computed, Mode::PromQl, BuildOptions::default())
        .is_err());
    assert!(original
        .replace_at(&[0, 0], &computed, Mode::MetricsQl, BuildOptions::default())
        .is_ok());
    let reference = Expr::apply("reference", "missing", "instant", &[]).unwrap();
    assert!(original
        .replace_at(&[], &reference, Mode::MetricsQl, BuildOptions::default())
        .is_err());
    let mut options = BuildOptions::default();
    options.limits.max_output_bytes = 1;
    assert!(original
        .replace_at(&[], &original, Mode::PromQl, options)
        .is_err());
    assert!(original.at_path(&[99]).is_err());
    assert!(original.at_path(&[0; 1025]).is_err());
    assert!(original
        .replace_at(&[0; 1025], &original, Mode::PromQl, BuildOptions::default())
        .is_err());
    let scalar = original
        .replace_at(&[], &number("5"), Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert_eq!(scalar.value_type(), "scalar");
    assert_eq!(
        original.build(Mode::PromQl).unwrap(),
        "rate(requests_total[5m])"
    );
}

#[test]
fn ancestor_reconstruction_retains_grouping_matching_and_portable_calls() {
    let sum = Expr::apply("sum", "", "", &[metric("a")]).unwrap();
    let grouped = Expr::apply("by", "", "", &[sum, string("job")]).unwrap();
    let replaced = grouped
        .replace_at(&[0], &metric("b"), Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert_eq!(replaced.build(Mode::PromQl).unwrap(), "sum by (job) (b)");
    let binary = Expr::apply("+", "", "", &[metric("a"), metric("b")]).unwrap();
    let matched = Expr::apply("on", "", "", &[binary, string("job")]).unwrap();
    let matched = Expr::apply("group_left", "", "", &[matched, string("zone")]).unwrap();
    let replaced = matched
        .replace_at(&[1], &metric("c"), Mode::PromQl, BuildOptions::default())
        .unwrap();
    assert_eq!(
        replaced.build(Mode::PromQl).unwrap(),
        "(a + on (job) group_left (zone) c)"
    );
    let histogram = Expr::apply(
        "histogram_quantiles_auto",
        "",
        "",
        &[string("phi"), number("0.5"), metric("a")],
    )
    .unwrap();
    let options = BuildOptions {
        experimental_functions: true,
        ..BuildOptions::default()
    };
    let replaced = histogram
        .replace_at(&[2], &metric("b"), Mode::PromQl, options)
        .unwrap();
    assert_eq!(
        replaced.build_with_options(Mode::PromQl, options).unwrap(),
        "histogram_quantiles(b, \"phi\", 0.5)"
    );
}

#[test]
fn ordered_edits_rebuild_each_affected_branch_and_keep_untouched_handles() {
    let shared = Expr::parse("up > 10", Mode::PromQl).unwrap();
    let pair = Expr::apply("or", "", "", &[shared.clone(), shared.clone()]).unwrap();
    let root = Expr::apply("or", "", "", &[pair.clone(), pair.clone()]).unwrap();
    let threshold = number("20");
    let renamed = metric("healthy");
    let opts = BuildOptions::default();
    let revised = root
        .replace_many(
            &[
                (&[0, 0, 0], &renamed),
                (&[0, 0, 1], &threshold),
                (&[0, 1, 1], &threshold),
            ],
            Mode::PromQl,
            opts,
        )
        .unwrap();
    assert!(revised.at_path(&[1]).unwrap().shares_node(&pair));
    assert!(revised.at_path(&[0, 0, 0]).unwrap().shares_node(&renamed));
    for index in 0..2 {
        assert!(revised
            .at_path(&[0, index, 1])
            .unwrap()
            .shares_node(&threshold));
        assert!(root.at_path(&[0, index]).unwrap().shares_node(&shared));
    }
    let old = shared.at_path(&[1]).unwrap();
    let untouched = root
        .replace_many(&[(&[0, 0, 1], &old), (&[1], &pair)], Mode::PromQl, opts)
        .unwrap();
    assert!(untouched.shares_node(&root));
    let mixed = root
        .replace_many(
            &[(&[0, 0, 1], &old), (&[1, 0, 1], &threshold)],
            Mode::PromQl,
            opts,
        )
        .unwrap();
    assert!(mixed.at_path(&[0]).unwrap().shares_node(&pair));
    assert!(mixed.at_path(&[1, 0, 1]).unwrap().shares_node(&threshold));
}

#[test]
fn batches_reject_conflicting_paths_and_validate_even_when_empty() {
    let root = Expr::parse("up > 10", Mode::PromQl).unwrap();
    let validate = |edits: &[(&[usize], &Expr)]| {
        root.replace_many(edits, Mode::PromQl, BuildOptions::default())
    };
    let metric = metric("healthy");
    let value = number("20");
    assert!(validate(&[(&[], &value)]).unwrap().shares_node(&value));
    assert!(validate(&[(&[], &root), (&[0], &metric)]).is_err());
    assert!(validate(&[(&[1], &value), (&[0], &metric)]).is_err());
    assert!(validate(&[(&[0], &metric), (&[0], &metric)]).is_err());
    assert!(validate(&[(&[0], &metric), (&[0, 0], &metric)])
        .unwrap_err()
        .contains("disjoint"));
    assert!(validate(&[(&[0], &metric), (&[1], &metric)]).is_err());
    assert!(validate(&[(&[2], &metric)]).is_err());
    assert!(validate(&[(&[0; 1025], &value)]).is_err());
    assert!(validate(&[]).unwrap().shares_node(&root));
    let mut opts = BuildOptions::default();
    opts.limits.max_output_bytes = 1;
    assert!(root.replace_many(&[], Mode::PromQl, opts).is_err());
    assert_eq!(root.build(Mode::PromQl).unwrap(), "(up > 10)");
}

#[test]
fn literal_edits_cannot_become_references_on_reparse() {
    let vm = Mode::MetricsQl;
    let opts = BuildOptions::default();
    let root = Expr::parse("WITH(x=up) down", vm).unwrap();
    for literal in [metric("x"), Expr::parse(r#"{__name__="x"}"#, vm).unwrap()] {
        assert!(root
            .replace_many(&[(&[1], &literal)], vm, opts)
            .unwrap_err()
            .contains("capture"));
        assert!(root
            .replace_many(&[(&[0], &metric("healthy")), (&[1], &literal)], vm, opts)
            .is_err());
    }
    let explicit = Expr::parse("WITH(x=up) x", vm)
        .unwrap()
        .at_path(&[1])
        .unwrap();
    let edited = root.replace_many(&[(&[1], &explicit)], vm, opts).unwrap();
    assert_eq!(edited.build(vm).unwrap(), "WITH (x = up) (x)");
    let other = Expr::parse("WITH(x(a)=a) down", vm).unwrap();
    assert!(other
        .replace_many(&[(&[1], &metric("x"))], vm, opts)
        .is_ok());
}

#[test]
fn batch_budget_bounds_open_frames_but_allows_replacing_oversized_subtrees() {
    let vm = Mode::MetricsQl;
    let leaf = metric("up");
    let shared = Expr::apply("series_tuple", "", "", &vec![leaf.clone(); 1024]).unwrap();
    let root = Expr::apply("series_tuple", "", "", &vec![shared; 1024]).unwrap();
    let mut opts = BuildOptions::default();
    opts.limits.max_expanded_nodes = 1025;
    let paths: Vec<_> = (0..1024).map(|i| [i, 0]).collect();
    let edits: Vec<_> = paths.iter().map(|path| (path.as_slice(), &leaf)).collect();
    assert!(root
        .replace_many(&edits, vm, opts)
        .unwrap_err()
        .contains("batch reconstruction"));
    let shrink: Vec<_> = paths.iter().map(|path| (&path[..1], &leaf)).collect();
    let small = root.replace_many(&shrink, vm, opts).unwrap();
    assert_eq!(small.complexity().expanded_nodes, 1025);
    assert!(small.at_path(&[1023]).unwrap().shares_node(&leaf));
    let function = Expr::parse("WITH(f(x)=x+1) f(up)", vm).unwrap();
    opts.limits.max_expanded_nodes = function.complexity().expanded_nodes;
    assert!(function
        .replace_many(&[(&[0, 0, 1], &number("2"))], vm, opts)
        .is_ok());
}

#[test]
fn batch_rejects_unchecked_computed_names_in_value_only_scopes() {
    let vm = Mode::MetricsQl;
    let root = Expr::parse(r#"WITH(x=up,s="x") down"#, vm).unwrap();
    let selector = Expr::apply("selector", "", "", &[]).unwrap();
    let name = Expr::apply("reference", "s", "string", &[]).unwrap();
    let matcher = Expr::apply("match_expr", "__name__", "=", &[selector, name]).unwrap();
    let opts = BuildOptions::default();
    assert!(root
        .replace_many(&[(&[2], &matcher)], vm, opts)
        .unwrap_err()
        .contains("capture"));
    assert!(root
        .replace_metricsql_source_many(&[(&[2], &matcher)], opts)
        .is_err());
    assert!(root.replace_at(&[2], &matcher, vm, opts).is_ok());
}

#[test]
fn shared_metadata_is_charged_before_cloning_each_occurrence() {
    let vm = Mode::MetricsQl;
    let name = string(&"n".repeat(2048));
    let item = Expr::apply("with", "", "", &[metric("down"), name, metric("up")]).unwrap();
    let pair = Expr::apply("series_tuple", "", "", &[item.clone(), item]).unwrap();
    let mut opts = BuildOptions::default();
    opts.limits.max_output_bytes = 3072;
    let leaf = metric("healthy");
    let err = pair
        .replace_many(&[(&[0, 1], &leaf), (&[1, 1], &leaf)], vm, opts)
        .unwrap_err();
    assert!(err.contains("batch reconstruction exceeds max_output_bytes"));
    // Replacing the second occurrence removes its long name from the output.
    let smaller = pair
        .replace_many(&[(&[0, 1], &leaf), (&[1], &leaf)], vm, opts)
        .unwrap();
    assert!(smaller.at_path(&[1]).unwrap().shares_node(&leaf));
}

#[test]
fn shared_polymorphic_signatures_charge_parameters_before_reanalysis() {
    let vm = Mode::MetricsQl;
    let name = "y".repeat(256);
    let src = format!("WITH(f(x,{name})=x) f(up,1)+f(2,1)");
    let call = Expr::parse(&src, vm).unwrap();
    let param = call.at_path(&[0, 0]).unwrap();
    let body = Expr::apply("negate", "", "", &[param]).unwrap();
    let pair = Expr::apply("series_tuple", "", "", &[call.clone(), call]).unwrap();
    let edits: &[(&[usize], &Expr)] = &[(&[0, 0, 0], &body), (&[1, 0, 0], &body)];
    let mut opts = BuildOptions::default();
    assert!(pair.replace_many(edits, vm, opts).is_ok());
    opts.limits.max_output_bytes = 400;
    assert!(pair
        .replace_many(edits, vm, opts)
        .unwrap_err()
        .contains("batch reconstruction exceeds max_output_bytes"));
}
