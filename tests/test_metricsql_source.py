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
