"""Occurrence-aware changes to saved PromQL and MetricsQL rules."""
from types import SimpleNamespace

import pytest

from metricraft import QueryBuilder as Q, ast


def threshold(item):
    if item.parent is None or item.path[-1] != 1:
        return False
    parent = item.parent.fields()
    return (isinstance(parent, ast.Binary) and parent.operator == ">"
            and item.node.fields() == ast.Number(100))


def test_saved_rule_distinguishes_thresholds_from_other_numbers_and_limits_search():
    rule = Q.parse("sum(rate(requests_total[5m])) * 100 > 100 or errors > 100")
    matches = list(rule.find(threshold))
    assert [m.path for m in matches] == [(0, 1), (1, 1)]
    assert matches[0].node.shares_node(rule.at_path(matches[0].path))
    value = Q.from_scalar(250)

    def update(item):
        return value if threshold(item) else None

    first = rule.rewrite(update, "promql")
    both = rule.rewrite(update, "promql", all_matches=True)
    second = rule.rewrite(update, "promql", within=[1], all_matches=True)
    assert first.at_path([1]).shares_node(rule.at_path([1]))
    assert second.at_path([0]).shares_node(rule.at_path([0]))
    assert both.at_path([0, 0]).shares_node(rule.at_path([0, 0]))
    for match in matches:
        assert both.at_path(match.path).shares_node(value)
    assert both.build("promql").count("> 250") == 2
    assert "* 100" in both.build("promql")
    assert rule.build("promql").count("> 100") == 2


def test_shadowed_declarations_and_function_parameters_are_not_conflated():
    rule = Q.parse("WITH (x=up, f(x)=x+x) x + f(x)", "metricsql")
    outer, param = ast.Binding("x", (0,)), ast.Binding("x", (1,), 0)
    assert [m.path for m in rule.find(lambda m: m.binding == param)] == [(1, 0, 0), (1, 0, 1)]
    assert [m.path for m in rule.find(lambda m: m.binding == outer)] == [(2, 0), (2, 1, 0)]
    nested = Q.parse("WITH (x=up, y=x) (WITH(x=x+down) x) + y", "metricsql")
    hits = list(nested.find(lambda m: m.binding == outer, within=(2,)))
    assert [m.path for m in hits] == [(2, 0, 0, 0)]
    assert hits[0].lookup("y") == ast.Binding("y", (1,))
    assert next(nested.find(lambda m: m.path == (0,))).lookup("x") is None
    assert next(nested.find(lambda m: m.path == (2, 0, 1))).binding == ast.Binding("x", (2, 0, 0))


def test_nested_with_rewrites_only_references_to_the_selected_declaration():
    rule = Q.parse("WITH (n=100) (up>n) or (WITH (n=200) down>n)", "metricsql")
    result = rule.rewrite(
        lambda m: Q.from_scalar(150) if m.binding == ast.Binding("n", (0,)) else None,
        within=[1], all_matches=True,
    )
    assert "up > 150" in result.build()
    assert result.at_path([1, 1]).shares_node(rule.at_path([1, 1]))
    assert "down > 200" in result.resolve().build()
    assert "up > 100" in rule.resolve().build()


def test_shared_occurrences_are_visited_individually_and_outer_matches_prune():
    shared = Q.parse("up + down")
    root = shared + shared
    assert [m.path for m in root.find(lambda m: m.node.shares_node(shared))] == [(0,), (1,)]
    seen = []

    def replace(item):
        seen.append(item.path)
        if item.node.shares_node(shared):
            return Q.from_metric("left" if item.path == (0,) else "right")
        return None

    assert root.rewrite(replace, all_matches=True).build() == "(left + right)"
    assert seen == [(), (0,), (1,)]
    assert root.rewrite(lambda m: None).shares_node(root)
    assert root.rewrite(lambda m: m.node).shares_node(root)


def test_rewrite_validates_the_complete_result_even_if_unchanged():
    source = Q.parse("topk(3,up,down)", "metricsql", validation="source")
    assert source.rewrite(lambda m: None, validation="source").shares_node(source)
    with pytest.raises(ValueError):
        source.rewrite(lambda m: None)
    with pytest.raises(ValueError, match="MetricsQL"):
        source.rewrite(lambda m: None, "promql", validation="source")
    rule = Q.parse("WITH (x=up) down", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        rule.rewrite(lambda m: Q.from_metric("x"), within=[1])
    with pytest.raises(ValueError):
        rule.rewrite(lambda m: None, "promql")
    with pytest.raises(ValueError):
        rule.rewrite(lambda m: None, max_output_bytes=1)
    assert "down" in rule.build()


def test_invalid_results_exceptions_and_work_limits_leave_original_unchanged():
    root = Q.parse("up > 100")
    with pytest.raises(TypeError, match="bool"):
        list(root.find(lambda m: m.node))
    with pytest.raises(TypeError, match="QueryBuilder"):
        root.rewrite(lambda m: "bad")
    with pytest.raises(TypeError, match="bool"):
        root.rewrite(lambda m: None, all_matches=1)
    with pytest.raises(ValueError, match="value type"):
        root.rewrite(lambda m: Q.from_metric("down"), within=[1])
    with pytest.raises(ValueError, match="index"):
        root.rewrite(lambda m: None, within=[2])
    with pytest.raises(ValueError, match="max_work"):
        list(root.find(lambda m: False, max_work=1))

    def fail_late(item):
        if item.path == (0,):
            return Q.from_metric("changed")
        if item.path == (1,):
            raise RuntimeError("abort")

    with pytest.raises(RuntimeError, match="abort"):
        root.rewrite(fail_late, all_matches=True)
    assert root.build() == "(up > 100)"
    from metricraft import _native_batch
    with pytest.raises(RuntimeError, match="matching MetriCraft"):
        _native_batch._bind(SimpleNamespace())


def test_output_budget_and_explicit_references_apply_to_the_whole_batch():
    tree = Q.parse("WITH(x=up) down", "metricsql")
    intentional = tree.rewrite(lambda _: Q.reference("x"), within=[1])
    assert intentional.resolve().build() == "up"
    assert Q.parse(intentional.build(), "metricsql").resolve().build() == "up"
    source = Q.parse('WITH(x=up,s="x") down', "metricsql")
    computed = Q.from_labels().where_eq("__name__", Q.reference("s", kind="string"))
    with pytest.raises(ValueError, match="capture"):
        source.rewrite(lambda _: computed, within=[2])
    for _ in range(8):
        tree = tree + tree
    with pytest.raises(ValueError, match="max_expanded_nodes"):
        tree.rewrite(lambda m: Q.from_metric("healthy") if m.node.node_kind() == "selector" else None,
                     all_matches=True, max_expanded_nodes=512)
    assert len(list(tree.find(lambda m: m.node.node_kind() == "selector"))) == 512


def test_iterative_traversal_is_bounded_and_generators_keep_owners_alive():
    deep = Q.from_metric("up")
    for _ in range(1024):
        deep = deep.parenthesize()
    found = next(deep.find(lambda m: m.node.node_kind() == "selector"))
    assert len(found.path) == 1024
    with pytest.raises(ValueError, match="1024"):
        list(deep.parenthesize().find(lambda m: False))
    matches = Q.parse("up + down").find(lambda m: m.node.node_kind() == "selector")
    assert [m.node.build() for m in matches] == ["up", "down"]


def test_budget_includes_pending_siblings_and_declaration_names():
    tree = Q.parse("up + down")
    assert len(list(tree.find(lambda m: True, max_work=5))) == 3
    with pytest.raises(ValueError, match="max_work"):
        list(tree.find(lambda m: True, max_work=4))
    rule = Q.parse("WITH(long_name=up) long_name", "metricsql")
    with pytest.raises(ValueError, match="max_work"):
        next(rule.find(lambda m: True, within=[1], max_work=5))


def test_builder_calls_skip_untyped_parameters_but_parameter_references_do_not():
    f = Q.template(body=Q.from_metric("up"))
    g = Q.template("f", body=Q.template_call("f"))
    root = Q.template_call("g", Q.from_metric("down")).with_(f=f, g=g)
    call = next(root.find(lambda m: True, within=(1, 0)))
    assert call.lookup("f") == ast.Binding("f", (1,), 0)
    assert call.binding == ast.Binding("f", (0,))
    unchanged = root.rewrite(
        lambda m: Q.from_metric("wrong") if m.binding == call.lookup("f") else None,
        all_matches=True,
    )
    assert unchanged.shares_node(root)
    assert "g(f) = f()" in root.build()


def test_search_skips_reference_metadata_and_uses_its_own_declaration_budget(monkeypatch):
    root = Q.template_call("x" * 2048, Q.from_metric("up"))
    for _ in range(5):
        root = root + root
    calls = []
    original = Q.fields

    def inspect(node, **kwargs):
        calls.append(kwargs)
        return original(node, **kwargs)

    monkeypatch.setattr(Q, "fields", inspect)
    assert not list(root.find(lambda _: False))
    assert calls == []
    scoped = Q.parse("WITH(x=up) x", "metricsql")
    match = next(scoped.find(lambda m: True, within=(1,), max_work=20000))
    assert match.binding == ast.Binding("x", (0,))
    assert len(calls) == 1 and calls[0]["max_items"] > 10000


def test_traversal_on_older_abi4_is_actionable(monkeypatch):
    from metricraft import _native_editing

    current = _native_editing.node_info

    def previous(handle, kind):
        if kind < 2:
            return current(handle, kind)
        raise ValueError("invalid node information kind")

    root = Q.parse("WITH(x=up) x", "metricsql")
    monkeypatch.setattr(_native_editing, "node_info", previous)
    with pytest.raises(RuntimeError, match="matching MetriCraft"):
        list(root.find(lambda _: False))
