"""Public builder, parser and edit contracts for Prometheus 3.17."""
import pytest

from metricraft import ParseError, QueryBuilder as Q


@pytest.mark.parametrize("op", ["bitand", "bitor", "bitxor"])
def test_bitwise_operators_share_the_binary_node_and_matching_rules(op):
    a, b = Q.from_metric("a"), Q.from_metric("b")
    parsed = Q.parse(f"a {op.upper()} on(job) group_left(zone) b")
    built = getattr(a, op)(b).on("job").group_left("zone")
    text = built.build("promql")
    assert parsed.build("promql") == Q.parse(text).build("promql") == text
    edited = parsed.replace_at([1], Q.from_metric("c"), "promql")
    assert edited.at_path([0]).shares_node(parsed.at_path([0]))
    assert edited.build("promql") == f"(a {op} on (job) group_left (zone) c)"
    assert parsed.build("promql") == text
    assert getattr(Q.from_scalar(3), op)(1).build("promql") == f"(3 {op} 1)"
    assert Q.parse(f"a + b {op} c * d").build("promql") == f"(a + ((b {op} c) * d))"
    for query in (parsed, built, edited):
        with pytest.raises(ValueError, match="PromQL-only"):
            query.build("metricsql")
    with pytest.raises(ValueError):
        getattr(a, op)(b.range("5m"))
    with pytest.raises(ParseError):
        Q.parse(f"a {op} b", "metricsql")
    with pytest.raises(ParseError):
        Q.parse(f"a {op} bool b")


def test_info_rejects_empty_source_but_preserves_the_builder_call():
    up = Q.from_metric("up")
    with pytest.raises(ParseError, match="at least one matcher"):
        Q.parse("info(up, {})", experimental_functions=True)
    for query in (up.info(Q.from_labels()), Q.function("info", up, Q.from_labels())):
        assert query.build("promql", experimental_functions=True) == "info(up)"
    source = 'info(up, {job=""})'
    assert Q.parse(source, experimental_functions=True).build("promql", experimental_functions=True) == source


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_unicode_properties_preserve_the_supplied_pattern(mode):
    for name in ("greek", "Old italic", "ASCII", "assigned", "Uppercase-Letter", "digit"):
        pattern = r"\p{" + name + "}"
        text = Q.from_metric("up").where_regex("job", pattern).build(mode)
        assert name in text and Q.parse(text, mode).build(mode) == text
    for name in ("Grek", "sc=Greek", "unknown"):
        pattern = r"\p{" + name + "}"
        with pytest.raises(ParseError):
            Q.parse("up{job=~`" + pattern + "`}", mode)
        with pytest.raises(ValueError):
            Q.from_labels().where_regex("job", pattern).build(mode)
