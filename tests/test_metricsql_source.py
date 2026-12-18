"""Source operations are opt-in and never make a query execution-ready."""
from types import SimpleNamespace

import pytest

from metricraft import ParseError, QueryBuilder as Q


def source(text, **options):
    return Q.parse(text, "metricsql", validation="source", **options)


def test_rebinding_edit_keeps_definition_and_shared_argument():
    text = "WITH (f(start,x)=x) f(1, up @ start())"
    with pytest.raises(ParseError):
        Q.parse(text, "metricsql")
    root = source(text)
    changed = root.replace_at([1, 0], Q.from_scalar(2), validation="source")
    assert "f(1, up @ start())" in root.render_source()
    assert "f(2, up @ start())" in changed.render_source()
    assert changed.at_path([1, 1]).shares_node(root.at_path([1, 1]))
    assert changed.at_path([0]).shares_node(root.at_path([0]))
    assert source(changed.render_source()).render_source() == changed.render_source()
    with pytest.raises(ValueError):
        changed.build()
    with pytest.raises(ValueError):
        root.replace_at([1, 0], Q.from_scalar(2))


def test_empty_selector_keeps_filter_until_repaired():
    root = source('WITH (m={}) m{job="api"}')
    assert 'm{job="api"}' in root.render_source()
    with pytest.raises(ValueError):
        root.build()
    fixed = root.replace_at([0], Q.from_metric("requests"))
    assert fixed.at_path([1]).shares_node(root.at_path([1]))
    assert 'm{job="api"}' in fixed.build()


def test_ranking_arity_can_be_repaired_without_affecting_a_sibling():
    root = source("topk(3,up,down) + errors")
    assert len(root.at_path([0]).children()) == 3
    with pytest.raises(ValueError, match="argument count"):
        root.build()
    fixed = root.replace_at([0], Q.parse("topk(3,up)"))
    assert fixed.at_path([1]).shares_node(root.at_path([1]))
    assert Q.parse(fixed.build(), "metricsql").build() == fixed.build()


def test_source_uses_explicit_validation_and_preserves_native_errors():
    q = source("up")
    for bad in ("off", True, None):
        with pytest.raises(ValueError, match="validation"):
            Q.parse("up", "metricsql", validation=bad)
        with pytest.raises(ValueError, match="validation"):
            q.replace_at([], q, validation=bad)
    with pytest.raises(ValueError, match="MetricsQL"):
        Q.parse("up", validation="source")
    with pytest.raises(ValueError, match="MetricsQL"):
        q.replace_at([], q, "promql", validation="source")
    with pytest.raises(ParseError) as limit:
        source("up + down", max_work=1)
    assert limit.value.kind == "limit"
    with pytest.raises(ValueError, match="max_output_bytes"):
        q.render_source(max_output_bytes=1)
    with pytest.raises(ParseError) as syntax:
        source("topk(3,,up)")
    assert syntax.value.kind == "syntax"
    from metricraft import _native_source
    with pytest.raises(RuntimeError, match="matching"):
        _native_source._bind(SimpleNamespace())


def test_resolve_keeps_declarations_and_returns_a_shared_immutable_graph():
    root = source("WITH (x=up) x+x")
    expanded = root.resolve()
    left, right = expanded.children()
    assert left.shares_node(right)
    assert left.shares_node(root.at_path([0]))
    assert expanded.resolve().shares_node(expanded)
    edited = expanded.replace_at([0], Q.from_metric("down"))
    assert edited.at_path([1]).shares_node(right)
    assert edited.build() == "(down + up)"
    assert expanded.build() == "(up + up)"
    assert root.render_source().startswith("WITH")


def test_expansion_is_explicit_even_when_a_binding_loses_filters():
    root = source('WITH (m={}) m{job="api"}')
    assert root.resolve().build() == "{}"
    assert 'm{job="api"}' in root.render_source()
    with pytest.raises(ValueError):
        root.build()
    query = source("WITH (f(job,x)=x) f(zone,sum by(job)(up))")
    assert query.resolve().build() == "sum by (zone) (up)"
    replaced = query.replace_at([1, 0], Q.from_metric("region"), validation="source")
    assert replaced.resolve().build() == "sum by (region) (up)"
    assert query.resolve().build() == "sum by (zone) (up)"


def test_resolve_checks_output_work_and_execution():
    with pytest.raises(ValueError, match="argument count"):
        source("topk(3,up,down)").resolve()
    rule = source("WITH(f(x)=x+x) f(f(f(f(f(f(up))))))")
    with pytest.raises(ValueError, match="work"):
        source("up + down").resolve(max_work=1)
    with pytest.raises(ValueError, match="work"):
        rule.resolve(max_work=1)
    with pytest.raises(ValueError, match="max_output_bytes"):
        rule.resolve(max_output_bytes=128)
    with pytest.raises(ValueError, match="max_expanded_nodes"):
        rule.resolve(max_expanded_nodes=32)
    with pytest.raises(TypeError):
        rule.resolve(max_work=True)
    with pytest.raises(ValueError):
        rule.resolve(max_work=0)


def test_resolved_or_keeps_propagated_metric_under_an_extra_regex():
    rule = source('WITH(s="up",m={__name__=s or job="api"}) m{__name__=~".+"}')
    result = rule.resolve()
    assert result.build().count('__name__="up"') == 2
    assert result.build().count('__name__=~".+"') == 2
    assert rule.render_source().startswith("WITH")
    repeated = source('WITH(a={job="api"},b={a,a},c={b,b}) up{c}')
    assert repeated.resolve().build() == 'up{job="api"}'


def test_missing_optional_resolution_export_keeps_source_operations(monkeypatch):
    from metricraft import _native_source

    monkeypatch.setattr(_native_source, "_expand", None)
    root = source("up")
    assert root.render_source() == "up"
    assert root.build() == "up"
    with pytest.raises(RuntimeError, match="matching"):
        root.resolve()
