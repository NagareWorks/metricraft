"""Public metadata for saved-rule editors. No debug graph or render round trip."""
from dataclasses import FrozenInstanceError

import pytest

from metricraft import QueryBuilder as Q, ast


def test_fields_are_local_and_immutable():
    root = Q.parse('sum by(job)(rate(requests_total{job="api",job!~"dev.*"}[5m])) > 100')
    assert root.fields(max_items=1).operator == ">"
    assert root.at_path([1]).fields() == ast.Number(100)
    aggregate = root.at_path([0])
    assert aggregate.fields() == ast.Aggregate("sum", ast.Modifier("by", ("job",)))
    assert aggregate.at_path([0]).fields() == ast.Function("rate")
    assert aggregate.at_path([0, 0]).fields() == ast.Time("range", "5m")
    selector = aggregate.at_path([0, 0, 0])
    fields = selector.fields(max_items=3)
    assert fields == ast.Selector("requests_total", (
        ast.Matcher("job", "=", "api"), ast.Matcher("job", "!~", "dev.*"),
    ))
    with pytest.raises(FrozenInstanceError):
        fields.matchers[0].value = "worker"
    with pytest.raises(ValueError, match="max_items"):
        selector.fields(max_items=2)
    with pytest.raises(ValueError, match="max_output_bytes"):
        selector.fields(max_output_bytes=4)
    assert selector.fields() == fields


def test_bytes_escaping_and_structural_nodes():
    assert Q.parse(r'up{job="\xff"}').fields().matchers[0].value == b"\xff"
    assert Q.parse(r'"\xff"').fields() == ast.String(b"\xff")
    assert Q.parse(r'"a\x00b"').fields() == ast.String("a\x00b")
    assert Q.parse("Inf").fields().value == float("inf")
    assert Q.parse("(up)").fields() == ast.Selector("up", ())
    assert Q.from_metric("up").parenthesize().fields() is None


def test_grouping_presence_and_modifiers():
    assert Q.parse("sum(up)").fields().grouping is None
    assert Q.parse("sum by()(up)").fields().grouping == ast.Modifier("by", ())
    assert Q.parse("sum without(job)(up)").fields().grouping.kind == "without"
    binary = Q.parse("up > bool on(job) group_left(zone) down").fields()
    assert binary.return_bool and binary.operator == ">"
    assert binary.matching == ast.Modifier("on", ("job",))
    assert binary.grouping == ast.Modifier("group_left", ("zone",))
    filled = Q.parse("up + fill_left(2) down", "promql",
                     features=("promql-binop-fill-modifiers",)).fields()
    assert (filled.fill_left, filled.fill_right) == (2, None)


def test_with_declarations_are_distinct_from_calls_and_bare_references():
    root = Q.parse("WITH (scale(x,n)=x*n) scale(up,2)", "metricsql")
    assert root.fields() == ast.With(("scale",))
    assert root.at_path([0]).fields() == ast.Definition(("x", "n"))
    assert root.at_path([0, 0, 0]).fields() == ast.Reference("x", False)
    assert root.at_path([1]).fields() == ast.Reference("scale", True)
    source = "WITH (total(keys)=sum by(keys)(up)) total((job,zone))"
    group = Q.parse(source, "metricsql").at_path([0, 0]).fields().grouping
    assert group == ast.Modifier("by", ("keys",), (0,))


def test_older_abi4_reports_missing_fields_without_breaking_existing_operations(monkeypatch):
    from metricraft import _native

    inspect = _native.inspect

    def previous(handle, kind, *args):
        if kind == 3:
            raise ValueError("invalid diagnostic kind")
        return inspect(handle, kind, *args)

    monkeypatch.setattr(_native, "inspect", previous)
    node = Q.from_metric("up")
    with pytest.raises(RuntimeError, match="matching MetriCraft wheel or rebuild"):
        node.fields()
    assert node.node_kind() == "selector"
    assert node.build() == "up"
    assert "selector" in node.to_debug_json()
