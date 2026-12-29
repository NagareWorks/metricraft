from pathlib import Path

import pytest

from metricraft import QueryBuilder as Q, Rule, RuleFile, RuleGroup


SOURCE = (Path(__file__).parent / "conformance/rules.yaml").read_text(encoding="utf-8")


def test_rule_identity_positions_and_isolated_findings():
    report = RuleFile.inspect('dev/"服务".yaml', SOURCE)
    assert report.path == 'dev/"服务".yaml'
    first, second = report.groups
    assert isinstance(first, RuleGroup) and first.name == second.name == "服务"
    broken, risky, good = first.rules
    assert isinstance(broken, Rule) and broken.name == risky.name == "Traffic"
    assert broken.kind == "alert" and good.kind == "record"
    assert broken.diagnostics[0].span == (19, 20)
    assert broken.expr.encode()[19:20] == b")"
    assert risky.diagnostics[0].code == "counter.aggregate_before_rate"
    assert risky.diagnostics[0].path == ()
    assert good.expr == "up" and good.diagnostics == ()
    assert second.rules[0].diagnostics[0].code == "query.dialect"
    for group in report.groups:
        for rule in group.rules:
            assert rule.diagnostics == Q.diagnose_query(rule.expr)
    assert not RuleFile.inspect("vm", SOURCE, "metricsql").groups[1].rules[0].diagnostics
    with pytest.raises(AttributeError):
        good.expr = "changed"


def test_options_are_per_expression():
    source = "groups: [{name: api, rules: [{record: r, expr: 'a + fill(0) b'}]}]"
    file = RuleFile.inspect("x", source, features=["promql-binop-fill-modifiers"])
    assert file.groups[0].rules[0].diagnostics == ()
    short = RuleFile.inspect("x", SOURCE, max_input_bytes=2).groups[0]
    assert short.rules[0].diagnostics[0].code == "query.limit"
    assert not short.rules[2].diagnostics
    assert RuleFile.inspect("x", "groups: []").groups == ()


def test_bad_envelopes_and_settings_fail_without_a_partial_report():
    with pytest.raises(ValueError, match="bad.yaml.*missing expr"):
        RuleFile.inspect("bad.yaml", "groups: [{name: g, rules: [{alert: x}]}]")
    with pytest.raises(ValueError, match="NUL"):
        RuleFile.inspect("bad.yaml", SOURCE + "\0")
    with pytest.raises(ValueError, match="depth"):
        RuleFile.inspect("bad.yaml", SOURCE, max_depth=129)
    with pytest.raises(ValueError) as path_error:
        RuleFile.inspect("a\0b", "groups: [{}]")
    assert r"a\0b: groups: [0]: missing group name" in str(path_error.value)
    with pytest.raises(ValueError) as key_error:
        RuleFile.inspect("bad.yaml", r'{"a\0b": 1, "a\0b": 2, groups: []}')
    assert r"duplicate or merge key a\0b" in str(key_error.value)
    with pytest.raises(TypeError):
        RuleFile.inspect("bad.yaml", SOURCE.encode())
