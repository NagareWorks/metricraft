use metricraft_core::{
    expression::ParseOptions,
    rules::{RuleEdit, RuleFile, RuleKind},
    Expr,
    Mode::{MetricsQl, PromQl},
};
use std::borrow::Cow;

fn edit(group: usize, rule: usize, replacement: &Expr) -> RuleEdit<'_> {
    RuleEdit {
        group,
        rule,
        replacement,
    }
}

const PAIR: &str = "groups: [{name: api, rules: [{record: r, expr: up}, {alert: A, expr: up}]}]";

#[test]
fn original_positions_and_decoded_diffs_survive_length_changes() {
    let source = r#"# 服务
groups:
- name: 生产
  rules:
  - alert: Down
    expr: up # first
    labels: &labels {team: api}
  - alert: Down
    expr: 'up' # same name and query
    labels: *labels
  - alert: Down
    expr: "up" # third
- name: totals
  rules:
  - record: job:requests
    expr: | # keep
      sum(
        requests
      )
"#
    .replace('\n', "\r\n");
    let file = RuleFile::parse("alerts.yml", &source, PromQl).unwrap();
    let longer = Expr::parse(r#"up{job="Bob's API"}"#, PromQl).unwrap();
    let shorter = Expr::parse("down", PromQl).unwrap();
    let change = file
        .replace_many(&[
            edit(1, 0, &shorter),
            edit(0, 2, &shorter),
            edit(0, 0, &longer),
        ])
        .unwrap();
    assert_eq!(
        change.source,
        source
            .replace("up # first", r#"'up{job="Bob''s API"}' # first"#)
            .replace("\"up\" # third", "\"down\" # third")
            .replace("sum(\r\n        requests\r\n      )", "down")
    );
    assert_eq!(change.changes.len(), 3);
    let first = &change.changes[0];
    assert_eq!(
        (
            first.group,
            first.rule,
            first.group_name,
            first.name,
            first.kind
        ),
        (0, 0, "生产", "Down", RuleKind::Alert)
    );
    assert_eq!(first.before, "up");
    assert_eq!(first.after, r#"up{job="Bob's API"}"#);
    let third = &change.changes[1];
    assert_eq!((third.group, third.rule, third.name), (0, 2, "Down"));
    let last = &change.changes[2];
    assert_eq!((last.group, last.rule, last.kind), (1, 0, RuleKind::Record));
    assert_eq!(last.before, "sum(\n  requests\n)\n");
    assert_eq!(last.after, "down\n");
    assert_eq!(file.groups()[0].rules[0].expr, "up");
}

#[test]
fn no_ops_borrow_the_source_and_never_hide_a_duplicate() {
    let input = PAIR.replace("expr: up", "expr: 'up==0'");
    let file = RuleFile::parse("alerts", &input, PromQl).unwrap();
    let same = Expr::parse("up == 0", PromQl).unwrap();
    let other = Expr::parse("down", PromQl).unwrap();
    for edits in [vec![], vec![edit(0, 0, &same), edit(0, 1, &same)]] {
        let result = file.replace_many(&edits).unwrap();
        assert!(matches!(result.source, Cow::Borrowed(_)));
        assert_eq!(result.source, input);
        assert!(result.changes.is_empty());
    }
    let mixed = file
        .replace_many(&[edit(0, 1, &other), edit(0, 0, &same)])
        .unwrap();
    assert_eq!(mixed.source, file.replace_expr(0, 1, &other).unwrap());
    assert_eq!(mixed.changes.len(), 1);
    assert_eq!(mixed.changes[0].rule, 1);
    for duplicate in [&same, &other] {
        let error = file
            .replace_many(&[edit(0, 0, &same), edit(0, 0, duplicate)])
            .unwrap_err();
        assert!(error.contains("duplicate edit at groups[0].rules[0]"));
    }
}

#[test]
fn a_late_error_never_exposes_an_earlier_edit() {
    let options = ParseOptions {
        max_input_bytes: 5,
        ..Default::default()
    };
    let file = RuleFile::parse_with_options("alerts.yml", PAIR, PromQl, options).unwrap();
    let first = Expr::parse("down", PromQl).unwrap();
    let vm_only = Expr::parse("up default 0", MetricsQl).unwrap();
    let too_long = Expr::parse("sum(up)", PromQl).unwrap();
    for second in [
        edit(0, 1, &vm_only),
        edit(0, 1, &too_long),
        edit(0, 2, &first),
    ] {
        let error = file
            .replace_many(&[edit(0, 0, &first), second])
            .unwrap_err();
        assert!(
            error.contains("alerts.yml") && error.contains(&format!("rules[{}]", second.rule)),
            "{error}"
        );
        assert_eq!(file.groups()[0].rules[0].expr, "up");
        assert_eq!(file.groups()[0].rules[1].expr, "up");
    }
    let retry = file.replace_many(&[edit(0, 1, &first)]).unwrap();
    assert_eq!(retry.source, PAIR.replace("A, expr: up", "A, expr: 'down'"));
    assert_eq!(first.build(PromQl).unwrap(), "down");
}

#[test]
fn repair_queries_without_evaluating_a_broken_sibling() {
    let input = PAIR
        .replace("expr: up", "expr: 'up +'")
        .replace("rules: [", "rules: [{alert: Broken, expr: 'bad('}, ");
    let file = RuleFile::parse("vm.yml", &input, MetricsQl).unwrap();
    let shared = Expr::parse("up default 0", MetricsQl).unwrap();
    let preview = file
        .replace_many(&[edit(0, 2, &shared), edit(0, 1, &shared)])
        .unwrap();
    assert_eq!(preview.source, input.replace("'up +'", "'(up default 0)'"));
    assert!(file.expression(0, 1).is_err());
    let result = RuleFile::parse("vm.yml", &preview.source, MetricsQl).unwrap();
    assert!(result.expression(0, 0).is_err());
    assert!(result.expression(0, 1).is_ok() && result.expression(0, 2).is_ok());
}

#[test]
fn a_shared_replacement_cannot_multiply_past_the_yaml_budget() {
    let source = format!(
        "groups:\n- name: api\n  rules:\n{}",
        "  - alert: A\n    expr: up\n".repeat(160)
    );
    let file = RuleFile::parse("large", &source, PromQl).unwrap();
    let shared = Expr::parse(&"a".repeat(65536), PromQl).unwrap();
    let edits: Vec<_> = (0..160).map(|rule| edit(0, rule, &shared)).collect();
    let error = file.replace_many(&edits).unwrap_err();
    assert!(error.contains("8 MiB"), "{error}");
    assert!(file.replace_many(&edits[..1]).is_ok());
}
