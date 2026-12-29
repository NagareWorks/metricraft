"""Public text and tree diagnostics share the same Rust policy across SDKs."""
import json
from pathlib import Path

import pytest

from metricraft import Diagnostic, ParseError, QueryBuilder as Q


@pytest.mark.parametrize("case", json.loads(
    (Path(__file__).parent / "conformance/diagnostics.json").read_text(encoding="utf-8")))
def test_saved_query(case):
    text, mode = case["text"], case["dialect"]
    issues = Q.diagnose_query(text, mode)
    assert len(issues) == len(case["expected"])
    for issue, expected in zip(issues, case["expected"]):
        assert isinstance(issue, Diagnostic) and issue.reason
        assert issue.code == expected["code"] and issue.severity == expected["severity"]
        assert issue.path == (tuple(expected["path"]) if "path" in expected else None)
        assert issue.span == (tuple(expected["span"]) if "span" in expected else None)
    if issues and issues[0].severity == "error":
        with pytest.raises(ParseError):
            Q.parse(text, mode)
    else:
        assert Q.parse(text, mode).diagnose(mode) == issues


def test_built_diagnostics_do_not_render_or_walk_in_python(monkeypatch):
    rate = Q.from_metric("requests_total").sum().subquery("5m", "1m").rate()
    query = rate + rate
    expected = Q.diagnose_query(query.build("promql"))
    with monkeypatch.context() as patch:
        patch.setattr(Q, "build", lambda *_: pytest.fail("reparsed rendered text"))
        patch.setattr(Q, "at_path", lambda *_: pytest.fail("visited a child"))
        issues = query.diagnose()
    assert issues == expected
    assert [d.path for d in issues] == [(0,), (1,)]
    assert all(query.at_path(d.path).shares_node(rate) for d in issues)
    assert query.analyze()["metrics"]
    assert Q.parse("median(up)", "metricsql").diagnose()[0].code == "query.dialect"


def test_computed_window_preserves_the_edit_path_and_shared_input():
    from metricraft import RuleFile

    up = Q.from_metric("up")
    window = Q.from_duration("5000s") * 2
    dense = up.subquery(window, "1s")
    query = dense.max_over_time()
    expected = Q.diagnose_query("max_over_time(up[10000s:1s])")
    assert query.diagnose("promql") == expected
    assert query.at_path(expected[0].path).shares_node(dense)
    source = "groups: [{name: api, rules: [{record: peak, expr: 'max_over_time(up[(5000s * 2):1s])'}]}]"
    rule = RuleFile.inspect("api.yml", source, "promql").groups[0].rules[0]
    assert rule.diagnostics == expected
    smaller = query.replace_at([0, 1], Q.from_duration("9999s"), "promql")
    assert not smaller.diagnose("promql")
    assert smaller.at_path([0, 0]).shares_node(up)
    assert query.diagnose("promql") == expected


def test_limits_feature_flags_and_binding_errors():
    assert Q.diagnose_query("up", max_input_bytes=1)[0].code == "query.limit"
    source = "a + fill(0) b"
    features = ["promql-binop-fill-modifiers"]
    assert Q.diagnose_query(source, features=features) == ()
    query = Q.parse(source, features=features)
    assert query.diagnose()[0].code == "promql.fill"
    assert query.diagnose(features=features) == ()
    with pytest.raises(TypeError):
        Q.diagnose_query(b"up")
    with pytest.raises(ValueError):
        query.diagnose(max_output_bytes=0)
    with pytest.raises(ValueError):
        Q().diagnose()


def test_invalid_settings_are_not_query_findings():
    with pytest.raises(ValueError, match="depth") as error:
        Q.diagnose_query("up", max_depth=129)
    assert not isinstance(error.value, ParseError)
    with pytest.raises(ParseError) as parsed:
        Q.parse("up", max_depth=129)
    assert parsed.value.kind == "limit"
    assert Q.diagnose_query("up", max_depth=128) == ()
    assert Q.diagnose_query("abs(abs(up))", max_depth=1)[0].code == "query.limit"
