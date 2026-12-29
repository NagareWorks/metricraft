use metricraft_core::{
    expression::ParseOptions,
    rules::{RuleFile, RuleKind},
    Expr,
    Mode::{MetricsQl, PromQl},
};
use std::borrow::Cow;

#[test]
fn edit_one_occurrence_without_rewriting_the_file() {
    let source = r#"---
# 监控
groups:
  - name: "生产 🚦"
    interval: 30s
    rules:
      - alert: Down
        expr: 'up==0'   # first
        annotations:
          summary: '{{ $labels.instance }}'
          expr: up==0
      - expr: "up==0"  # second "quoted" 注释
        alert: Down
        labels: {team: "值班"}
  - rules:
      - record: job:up:sum
        expr: sum by (job) (up)
    name: counts
...
"#
    .replace('\n', "\r\n");
    let file = RuleFile::parse("alerts.yml", &source, PromQl).unwrap();
    assert_eq!(file.path(), "alerts.yml");
    assert_eq!(file.groups()[0].name, "生产 🚦");
    assert_eq!(file.groups()[0].rules[1].kind, RuleKind::Alert);
    assert_eq!(file.groups()[1].rules[0].kind, RuleKind::Record);
    assert_eq!(file.groups()[1].rules[0].name, "job:up:sum");
    let old = file.expression(0, 1).unwrap();
    let unchanged = file.replace_expr(0, 1, &old).unwrap();
    assert!(matches!(unchanged, Cow::Borrowed(_)));
    assert_eq!(unchanged, source);

    let threshold = Expr::parse("1", PromQl).unwrap();
    let new = old
        .replace_at(&[1], &threshold, PromQl, Default::default())
        .unwrap();
    assert!(old
        .at_path(&[0])
        .unwrap()
        .shares_node(&new.at_path(&[0]).unwrap()));
    let edited = file.replace_expr(0, 1, &new).unwrap();
    assert_eq!(edited, source.replace("\"up==0\"", "\"(up == 1)\""));
    assert_eq!(file.groups()[0].rules[1].expr, "up==0");
    assert_eq!(
        file.expression(0, 1).unwrap().build(PromQl).unwrap(),
        "(up == 0)"
    );
    assert!(file.expression(1, 0).is_ok());
}

fn document(scalar: &str) -> String {
    format!("groups:\n- name: api\n  rules:\n  - alert: Slow\n    expr: {scalar}")
}

#[test]
fn block_headers_indentation_and_trailing_comments_survive() {
    for style in ["|", "|-", ">-", ">+", ">2-"] {
        for newline in ["\n", "\r\n", "\r"] {
            let body = "sum(up)\n      > 1";
            let source = document(&format!(
                "{style} # keep\n      {body}\n\n    # untouched\n    for: 5m\n"
            ));
            let file_text = source.replace('\n', newline);
            let file = RuleFile::parse("test", &file_text, PromQl).unwrap();
            file.expression(0, 0).unwrap();
            let edited = file
                .replace_expr(0, 0, &Expr::parse("up", PromQl).unwrap())
                .unwrap();
            assert_eq!(edited, source.replace(body, "up").replace('\n', newline));
        }
    }
}

#[test]
fn escape_yaml_delimiters_and_preserve_comments() {
    let replacement = Expr::parse(r#"up{job="Bob's #1: \"api\""}"#, PromQl).unwrap();
    for scalar in [
        "up",
        "'up{job=\"it''s\"}'",
        r#""up{job=\"web\"}""#,
        "sum(\n      up\n      )",
    ] {
        let source = document(&format!("{scalar}   # 'untouched' \"\n"));
        let file = RuleFile::parse("test", &source, PromQl).unwrap();
        file.expression(0, 0).unwrap();
        let edited = file.replace_expr(0, 0, &replacement).unwrap();
        assert!(edited.ends_with("   # 'untouched' \"\n"));
        let check = RuleFile::parse("test", &edited, PromQl).unwrap();
        assert_eq!(
            check.groups()[0].rules[0].expr,
            replacement.build(PromQl).unwrap()
        );
    }
}

#[test]
fn flow_sequences_and_metricsql_use_the_same_expression_parser() {
    let src = "groups: [{name: api, type: prometheus, rules: [{record: r, expr: 'up default 0'}, {alert: A, expr: up}]}]";
    let file = RuleFile::parse("vm.yml", src, MetricsQl).unwrap();
    let vm = file.expression(0, 0).unwrap();
    let out = file.replace_expr(0, 1, &vm).unwrap();
    assert_eq!(out, src.replace("expr: up", "expr: '(up default 0)'"));
    let prom = RuleFile::parse("prom.yml", src, PromQl).unwrap();
    let error = prom.expression(0, 0).unwrap_err();
    assert!(error.contains("prom.yml") && error.contains("api / r"));
    assert!(prom.replace_expr(0, 1, &vm).is_err());
    assert!(prom.expression(0, 1).is_ok());
    assert!(file.replace_expr(0, 2, &vm).is_err());
    assert!(file.expression(1, 0).is_err());
}

#[test]
fn invalid_queries_are_local_and_replacements_obey_parse_budgets() {
    let src = document("up +");
    let file = RuleFile::parse("alerts", &src, PromQl).unwrap();
    assert!(file.expression(0, 0).is_err());
    let valid = Expr::parse("up", PromQl).unwrap();
    assert_eq!(file.replace_expr(0, 0, &valid).unwrap(), document("'up'"));
    let limited = ParseOptions {
        max_input_bytes: 1,
        ..Default::default()
    };
    let file = RuleFile::parse_with_options("alerts", &src, PromQl, limited).unwrap();
    assert!(file.replace_expr(0, 0, &valid).is_err());
}

#[test]
fn reject_ambiguous_or_unsupported_yaml_without_dropping_data() {
    for bad in [
        "",
        "groups: {}",
        "groups: [1]",
        "groups: [{rules: []}]",
        "groups: [{name: g}]",
        "groups: [{name: g, type: vlogs, rules: []}]",
        "groups: [{name: g, rules: [{expr: up}]}]",
        "groups: []\ngroups: []",
        "groups: []\n---\ngroups: []",
        "groups: []\0more",
        "groups: [{name: g, rules: [{record: a, alert: b, expr: up}]}]",
    ] {
        assert!(RuleFile::parse("bad", bad, PromQl).is_err(), "{bad:?}");
    }
    for bad in [
        "",
        "null",
        "[]",
        "{a: b}",
        "''",
        "&ref up",
        "*ref",
        "!!str up",
        "up\n    'expr': down",
        "up\n    <<: {}",
        "up\n    labels: [",
    ] {
        assert!(
            RuleFile::parse("bad", &document(bad), PromQl).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn eof_and_non_ascii_prefixes_do_not_shift_the_edit() {
    for (raw, updated) in [
        ("up", "'down'"),
        ("'up' # 保留", "'down' # 保留"),
        ("|-\n      up", "|-\n      down"),
        (">- # 一\n      up", ">- # 一\n      down"),
    ] {
        let prefix = "# 标签\ngroups:\n- name: '中文' # 组\n  rules:\n  - alert: A\n    expr: 'up' # 备注\n  - alert: B\n    expr: ";
        let source = format!("{prefix}{raw}");
        let file = RuleFile::parse("utf8", &source, PromQl).unwrap();
        let new = Expr::parse("down", PromQl).unwrap();
        assert_eq!(
            file.replace_expr(0, 1, &new).unwrap(),
            format!("{prefix}{updated}")
        );
    }
}

#[test]
fn bound_input_size_and_work_even_for_unrelated_metadata() {
    let large = " ".repeat(8 * 1024 * 1024 + 1);
    assert!(RuleFile::parse("bytes", &large, PromQl)
        .unwrap_err()
        .contains("8 MiB"));
    let many = format!("groups: []\nmetadata: [{}]", "a,".repeat(100_000));
    assert!(RuleFile::parse("events", &many, PromQl)
        .unwrap_err()
        .contains("event limit"));
}

#[test]
fn opaque_metadata_can_share_anchors_but_expressions_cannot() {
    let source = "groups:
- name: api
  rules:
  - alert: A
    labels: &common {team: !!str api}
    expr: up
  - alert: B
    labels: *common
    expr: 'up'
";
    let file = RuleFile::parse("alerts", source, PromQl).unwrap();
    let new = Expr::parse("down", PromQl).unwrap();
    assert_eq!(
        file.replace_expr(0, 1, &new).unwrap(),
        source.replace("'up'", "'down'")
    );

    let alias = source.replace("'up'", "*common");
    assert!(RuleFile::parse("bad", &alias, PromQl).is_err());
}
