"""Public parsing, ownership, explicit budgets and compatibility contracts."""
import copy
import gc
import json
import pickle
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from types import SimpleNamespace

import pytest

from metricraft import ParseError, QueryBuilder as Q


@pytest.mark.parametrize("query, path, expected", [
    ("up anchored anchored", [0], "other anchored"),
    ("rate(up smoothed[5m] smoothed)", [0, 0, 0], "rate(other[5m] smoothed)"),
    ("up offset 0s @ start() offset 1m", [0, 0], "other @ start() offset 1m"),
])
def test_promql_selector_modifiers_survive_path_edits(query, path, expected):
    original = Q.parse(query + " + down")
    changed = original.replace_at([0, *path], Q.from_metric("other"), mode="promql")
    assert changed.build("promql") == f"({expected} + down)"
    assert changed.at_path([1]).shares_node(original.at_path([1]))
    assert original.at_path([0, *path]).build("promql") == "up"
    assert Q.parse(changed.build("promql")).build("promql") == changed.build("promql")


def test_promql_zero_offset_only_normalizes_when_needed():
    assert Q.parse("up offset 0s").build("promql") == "up offset 0"
    assert Q.parse("up offset 0s[5m]").build("promql") == "up[5m]"


@pytest.mark.parametrize("modifier", ["anchored", "smoothed"])
def test_promql_instant_selector_suffix_matches_parser_and_preserves_sharing(modifier):
    base = Q.from_metric("up")
    suffix = getattr(base, modifier)()
    assert suffix.at_path([0]).shares_node(base)
    original = suffix.offset("1m") + Q.from_metric("down")
    text = original.build("promql")
    parsed = Q.parse(f"up offset 1m {modifier} + down")
    assert parsed.build("promql") == text
    for query in (original, parsed):
        changed = query.replace_at([0, 0, 0], Q.from_metric("other"), "promql")
        assert changed.build("promql") == f"(other {modifier} offset 1m + down)"
        assert changed.at_path([1]).shares_node(query.at_path([1]))
        assert query.build("promql") == text
        with pytest.raises(ValueError):
            query.build("metricsql")
    with pytest.raises(ValueError):
        Q.parse(f"up {modifier}", "metricsql")
    for invalid in (base.sum(), base.subquery("5m"), Q.from_scalar(1)):
        with pytest.raises(ValueError):
            getattr(invalid, modifier)()
    assert base.build("promql") == "up"


def test_promql_literal_nan_offset_stays_literal_after_an_edit():
    original = Q.parse("up offset -nan")
    assert original.node_kind() == "offset"
    changed = original.replace_at([0], Q.from_metric("down"), "promql")
    assert changed.build("promql") == "down offset -NaN"
    assert original.build("promql") == "up offset -NaN"
    with pytest.raises(ValueError):
        changed.build("metricsql")
    with pytest.raises(ValueError):
        Q.from_metric("up").offset("NaN")
    with pytest.raises(ValueError):
        original.replace_at([0], Q.parse("sum(up)"), "promql")


def test_promql_nan_in_arithmetic_is_scoped_to_parsed_offsets():
    features = ("promql-duration-expr",)
    assert Q.parse("up offset (NaN)").node_kind() == "offset_expression"
    original = Q.parse("up offset ((NaN)^0)", features=features)
    assert original.node_kind() == "offset_expression"
    changed = original.replace_at([0], Q.from_metric("down"), "promql", features=features)
    assert changed.at_path([1]).shares_node(original.at_path([1]))
    text = changed.build("promql", features=features)
    assert Q.parse(text, features=features).build("promql", features=features) == text
    window = Q.parse("up[step()]", features=features)
    with pytest.raises(ValueError):
        window.replace_at([1], original.at_path([1]), "promql", features=features)
    with pytest.raises(ValueError):
        Q.from_metric("up").offset(original.at_path([1])).build("promql", features=features)


@pytest.mark.parametrize("pattern, op", [
    (r"a+\Q\E?", "!~"), ("a{00}", "=~"), (r"\12", "=~"),
    (r"\p{Greek}+", "=~"), (r"\P{^Sidetic}*", "!~"), ("[a&&b]", "=~"),
    (r"[\p{Latin}-\p{Greek}]", "=~"), ("[[:alpha:]-z]", "=~"),
    ("(?ii)A", "=~"), ("(?P<x>a)(?<x>b)", "=~"), ("a+(?ii)?", "!~"),
])
def test_re2_matcher_roundtrip_and_empty_label_checks(pattern, op):
    source = Q.parse(f"{{job{op}`{pattern}`}} + down")
    edited = source.replace_at([1], Q.from_metric("other"), "promql")
    matcher = source.at_path([0])
    assert edited.at_path([0]).shares_node(matcher)
    built = Q.from_labels().where("job", op, pattern).build("promql")
    assert matcher.build("promql") == built
    assert json.dumps(pattern) in built
    assert Q.parse(edited.build("promql")).build("promql") == edited.build("promql")


@pytest.mark.parametrize("pattern", ["a{999}(?i){2}", "a{999}(?ii){2}", r"a{999}\Q\E{2}"])
def test_selector_builder_checks_nested_re2_counts_across_empty_groups(pattern):
    with pytest.raises(ValueError, match="repeat count"):
        Q.from_labels().where_regex("job", pattern)
    with pytest.raises(ParseError, match="repeat count"):
        Q.parse(f'{{job=~{json.dumps(pattern)}}}')
    valid = Q.from_labels().where_not_regex("job", "a{999}(?i){0}(?i){2}")
    assert Q.parse(valid.build("promql")).build("promql") == valid.build("promql")


def test_vm_regex_quote_checks_the_joined_pattern_and_preserves_promql():
    source = r'up{job=~`\Qapi`}'
    prom = Q.parse(source)
    assert Q.parse(prom.build("promql")).build("promql") == prom.build("promql")
    with pytest.raises(ParseError, match="unclosed RE2 quote") as exc:
        Q.parse(source, "metricsql")
    assert source[exc.value.start:exc.value.end] == r"`\Qapi`"
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        prom.build("metricsql")
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        Q.from_metric("up").where_regex("job", r"\Qapi").build("metricsql")

    query = Q.parse(r'WITH (f(a,b)=up{job=~a+b}) f(`\Q`, `api\E`)', "metricsql")
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        query.replace_at([1, 1], Q.from_string("worker"))
    edited = query.replace_at([1, 1], Q.from_string(r"worker\E"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("op", ["=~", "!~"])
def test_vm_expression_regex_checks_literal_alias_and_edit(op):
    up = Q.from_metric("up")
    opened = Q.from_string(r"\Qapi")
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        up.where("job", op, opened).build("metricsql")
    expr = up.where("job", op, Q.reference("rx", kind="string"))
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        expr.with_(rx=opened).build("metricsql")
    valid = up.where("job", op, opened + Q.from_string(r"\E"))
    assert Q.parse(valid.build(), "metricsql").build() == valid.build()
    with pytest.raises(ValueError, match="unclosed RE2 quote"):
        valid.replace_at([1, 1], Q.from_string(""))
    assert valid.at_path([0]).shares_node(up)


def test_selector_regex_error_hides_internal_property_translation():
    with pytest.raises(ValueError, match="invalid selector regex") as exc:
        Q.from_labels().where_regex("job", r"\p{L}(")
    assert r"\p{Cc}" not in str(exc.value)
    assert "^" not in str(exc.value)


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_escaped_byte_strings_preserve_content_and_budget(mode):
    source = r'"a\377\x00\"\\\x80"'
    text = r'"\x61\xff\x00\x22\x5c\x80"'
    node = Q.parse(source, mode)
    assert node.value_type() == node.node_kind() == "string"
    assert node.build(mode, max_output_bytes=len(text)) == text
    assert node.analyze()["complexity"]["output_bytes"] == len(text)
    assert json.loads(node.to_debug_json())["nodes"][0]["value_hex"] == "61ff00225c80"
    assert Q.parse(text, mode).build(mode) == text
    assert Q.parse(r'"\xc3\xa9"', mode).build(mode) == '"é"'
    assert Q.from_string(r"\xff").build(mode) != Q.parse(r'"\xff"', mode).build(mode)
    with pytest.raises(ValueError):
        node.build(mode, max_output_bytes=len(text) - 1)
    with pytest.raises(ParseError) as error:
        Q.parse(source, mode, max_output_bytes=len(text) - 1)
    assert error.value.kind == "limit"


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_byte_string_arguments_survive_immutable_edits(mode):
    original = Q.parse(r'label_replace(up,"host","\xff","job","(.*)")', mode)
    edited = original.replace_at([0], Q.from_metric("other"), mode)
    assert edited.at_path([2]).shares_node(original.at_path([2]))
    assert edited.at_path([2]).build(mode) == r'"\xff"'
    replaced = edited.replace_at([2], Q.from_string("ok"), mode)
    assert replaced.at_path([0]).shares_node(edited.at_path([0]))
    assert replaced.at_path([2]).build(mode) == '"ok"'
    assert Q.parse(edited.build(mode), mode).build(mode) == edited.build(mode)


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_byte_matcher_keeps_selector_sharing_and_exact_budget(mode):
    source = r'up{job="a\377\x00\""}'
    text = r'up{job="\x61\xff\x00\x22"}'
    leaf = Q.parse(source, mode)
    assert leaf.build(mode, max_output_bytes=len(text)) == text
    assert leaf.analyze()["complexity"]["output_bytes"] == len(text)
    assert json.loads(leaf.to_debug_json())["matchers"][0]["value_hex"] == "61ff0022"
    assert Q.parse(text, mode).build(mode) == text
    with pytest.raises(ParseError) as error:
        Q.parse(source, mode, max_output_bytes=len(text) - 1)
    assert error.value.kind == "limit"
    original = leaf + leaf
    updated = original.replace_at([1], leaf.where_eq("zone", "us"), mode)
    assert updated.at_path([0]).shares_node(leaf)
    assert updated.analyze()["complexity"]["matcher_count"] == 2
    assert updated.at_path([1]).build(mode) == text[:-1] + ',zone="us"}'
    assert original.at_path([1]).build(mode) == text


def test_byte_matcher_moves_metric_inside_braces_in_promql():
    source = r'up{__name__!="\xff"}'
    leaf = Q.parse(source, "metricsql")
    for node, tail in [(leaf, "}"), (leaf.where_eq("zone", "eu"), ',zone="eu"}')]:
        for mode, text in [("metricsql", source[:-1] + tail),
                           ("promql", r'{__name__="up",__name__!="\xff"' + tail)]:
            assert node.build(mode, max_output_bytes=len(text)) == text
            assert Q.parse(text, mode).build(mode) == text
            with pytest.raises(ValueError):
                node.build(mode, max_output_bytes=len(text) - 1)


def test_byte_matcher_rechecks_dialect_after_adding_filters():
    source = r'up{job=~"\xff|a"}'
    filtered = Q.parse(source).where_eq("zone", "eu")
    assert Q.parse(filtered.build("promql")).build("promql") == filtered.build("promql")
    with pytest.raises(ValueError):
        filtered.build("metricsql")
    with pytest.raises(ParseError):
        Q.parse(source, "metricsql")


def test_exact_byte_names_survive_branch_edits_and_recheck_conflicts():
    source = r'{__name__="\xff" or job="api"}'
    query = Q.parse(source, "metricsql")
    sibling = query.at_path([1])
    assert sibling.build() == r'{job="api",__name__="\xff"}'
    edited = query.replace_at([0], Q.parse(r'{__name__="\xfe"}', "metricsql"))
    assert edited.at_path([1]).shares_node(sibling)
    assert edited.build() == r'{__name__="\xfe" or job="api",__name__="\xff"}'
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    assert query.at_path([0]).build("promql") == r'{__name__="\xff"}'
    conflict = Q.parse(r'{__name__="\xff",__name__="\xfe"}')
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        conflict.build("metricsql")


@pytest.mark.parametrize("source", [r'{__name__="\xff"}', r'{__name__="\xff" or job="api"}', None])
def test_byte_names_validate_appended_expression_matchers(source):
    same = Q.parse(r'"\xff"', "metricsql")
    if source is None:
        query = Q.from_labels().where_eq("__name__", same)
    else:
        query = Q.parse(source, "metricsql" if " or " in source else "promql")
    checked = query.where_eq("__name__", same).build("metricsql")
    assert Q.parse(checked, "metricsql").build() == checked
    for name in (Q.from_string("up"), Q.from_string(""), Q.parse(r'"\xfe"', "metricsql"),
                 Q.from_string("u") + Q.from_string("p")):
        with pytest.raises(ValueError, match="conflicting exact metric names"):
            query.where_eq("__name__", name).build("metricsql")


def test_computed_byte_names_validate_after_string_replacement():
    query = Q.parse(r'WITH (s="\xff") {__name__=s,__name__="\xff"}', "metricsql")
    text = query.build()
    assert query.build(max_output_bytes=len(text)) == text
    with pytest.raises(ValueError, match="max_output_bytes"):
        query.build(max_output_bytes=len(text) - 1)
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        query.replace_at([0], Q.parse(r'"\xfe"', "metricsql"))
    assert Q.parse(text, "metricsql").build() == text


@pytest.mark.parametrize("source", [r'up{job=~".*\xff"}', r'up{"区"=~".*\xff",zone="a"}'])
def test_quoted_promql_byte_regex_error_points_to_value(source):
    with pytest.raises(ParseError) as error:
        Q.parse(source)
    assert error.value.kind == "validation"
    assert source.encode()[error.value.start:error.value.end] == rb'".*\xff"'


def test_quoted_promql_label_bytes_keep_identity_and_sharing():
    source = r'up{"\377"="\xfe","\xfe"="a",""="b",job="api"}'
    text = source.replace(r"\377", r"\xff")
    leaf = Q.parse(source)
    assert leaf.build("promql", max_output_bytes=len(text)) == text
    assert Q.parse(text).build("promql") == text
    assert Q.parse(r'{"\377"}').build("promql") == r'{__name__="\xff"}'
    matchers = json.loads(leaf.to_debug_json())["matchers"]
    assert any(m.get("label_hex") == "ff" and m["value_hex"] == "fe" for m in matchers)
    metrics = leaf.analyze()["metrics"]
    assert metrics["unique_labels"] == 4
    assert metrics["label_names_hex"] == ["fe", "ff"]
    assert metrics["label_names"] == ["", "job"]
    original = leaf + leaf
    edited = original.replace_at([1], leaf.where_eq("zone", "eu"), "promql")
    assert edited.at_path([0]).shares_node(leaf)
    assert edited.analyze()["complexity"]["matcher_count"] == 5
    assert edited.at_path([1]).build("promql") == text[:-1] + ',zone="eu"}'
    with pytest.raises(ParseError) as error:
        Q.parse(source, max_output_bytes=len(text) - 1)
    assert error.value.kind == "limit"
    with pytest.raises(ValueError):
        edited.build("metricsql")


@pytest.mark.parametrize("source", [
    r'sum by ("\x00")(up)', r'up + on("\n") other', r'up{"\t"!="api"}', r'up{""="api"}',
])
def test_quoted_promql_labels_survive_edits_without_relaxing_builders(source):
    node = Q.parse(source)
    edited = (node.replace_at([0], Q.from_metric("healthy"), "promql")
              if node.children() else node.where_eq("zone", "eu"))
    text = edited.build("promql")
    assert Q.parse(text).build("promql") == text
    assert edited.analyze()["complexity"]["output_bytes"] == len(text)
    vm = edited.build("metricsql")
    assert Q.parse(vm, "metricsql").build("promql") == text
    with pytest.raises(ValueError):
        Q.from_metric("up").where_eq("", "api")
    with pytest.raises(ValueError):
        Q.from_metric("up").sum().by("\n")


@pytest.mark.parametrize(("source", "fragment"), [
    (r'sum by ("\x00","\n")(up)', r'by ("\u0000", n)'),
    (r'sum without ("\😀")(up)', r'without ("\😀")'),
    (r'up + on("a\x0ab") group_left("a�") down', r'on ("a\u000ab") group_left ("a�")'),
    (r'up + ignoring("a\ufffd") group_right("\ud800") down',
     r'ignoring ("a\\ufffd") group_right ("\ud800")'),
])
def test_vm_modifier_identifiers_preserve_decoded_names_on_edit(source, fragment):
    original = Q.parse(source, "metricsql")
    edited = original.replace_at([0], Q.from_metric("healthy"))
    if original.node_kind() == "binary":
        assert original.at_path([1]).shares_node(edited.at_path([1]))
    text = edited.build()
    assert fragment in text and "healthy" in text
    size = len(text.encode())
    assert Q.parse(text, "metricsql", max_output_bytes=size).build() == text
    with pytest.raises(ValueError, match="max_output_bytes"):
        edited.build(max_output_bytes=size - 1)
    prom = edited.build("promql")
    assert Q.parse(prom).build("metricsql") == text


@pytest.mark.parametrize("source", ['sum by ("a{}") (up)', 'up + on("a{}") down'])
def test_vm_modifier_limits_use_the_rendered_identifier_size(source):
    text = Q.parse(source.format("�" * 32), "metricsql").build()
    size = len(text.encode())
    assert Q.parse(text, "metricsql", max_output_bytes=size).build() == text
    with pytest.raises(ParseError) as error:
        Q.parse(text, "metricsql", max_output_bytes=size - 1)
    assert error.value.kind == "limit"


def test_vm_selector_identifiers_are_distinct_from_string_escapes():
    leaf = Q.parse(r'up{"\ufffd"="x","�"="y",""="z","a\x0ab"="\ufffd"}', "metricsql")
    fields = {m["label"]: m["value"] for m in json.loads(leaf.to_debug_json())["matchers"]}
    assert fields == {r"\ufffd": "x", "�": "y", "": "z", "a\nb": "�"}
    assert leaf.analyze()["metrics"]["unique_labels"] == 4
    edited = (leaf + leaf).replace_at([0], leaf.where_eq("zone", "eu"))
    assert edited.at_path([1]).shares_node(leaf)
    for mode in ("metricsql", "promql"):
        text = edited.build(mode)
        size = len(text.encode())
        assert Q.parse(text, mode, max_output_bytes=size).build(mode) == text
        with pytest.raises(ValueError, match="max_output_bytes"):
            edited.build(mode, max_output_bytes=size - 1)
    for name in ("", "\n"):
        with pytest.raises(ValueError):
            Q.from_metric("up").where_eq(name, Q.from_string("api"))


def test_vm_bound_selector_labels_keep_their_own_encoding_after_edits():
    query = Q.parse(r'WITH (s="api") up{"a\x09"=s or "�"=s}', "metricsql")
    edited = query.replace_at([0], Q.from_string("worker"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    text = edited.build()
    assert r'"a\u0009"=s' in text and '"�"=s' in text
    assert Q.parse(text, "metricsql", max_output_bytes=len(text.encode())).build() == text
    with pytest.raises(ValueError, match="max_output_bytes"):
        edited.build(max_output_bytes=len(text.encode()) - 1)


@pytest.mark.parametrize(("param", "reference"), [
    (r'"a\x2db"', r"a\-b"), (r'"a\-b"', r"a\-b"), (r'"a\n"', "an"),
    (r'"a\x00"', r"a\x00"), (r'"a�b"', r"a\ud800b"), (r'"\😀"', r"\😀"),
])
def test_vm_quoted_parameters_keep_their_bindings_when_edited(param, reference):
    source = f"WITH (f({param})={reference}) f(up)+f(down)"
    query = Q.parse(source, "metricsql")
    edited = query.replace_at([1, 1, 0], Q.from_metric("healthy"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert "f(healthy)" in edited.build() and "f(down)" in query.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ParseError, match="duplicate WITH parameter"):
        Q.parse(f"WITH (f({param},{reference})=up) f(up,down)", "metricsql")
    with pytest.raises(ParseError, match="argument count"):
        Q.parse(source.replace("f(down)", "f(up,down)"), "metricsql")


@pytest.mark.parametrize("name", ["fill", "FILL_LEFT", "bool", "on", "ignoring", "group_right"])
def test_same_string_operand_has_exact_byte_counts_in_matchers_and_expressions(name):
    source = rf'WITH (s="a",{name}="b") label_set(up{{job=s+{name}}},"label",s+\{name})'
    query = Q.parse(source, "metricsql")
    fragment = query.at_path([2, 0, 1])
    edited = query.replace_at([2, 2], fragment)
    assert edited.at_path([2, 2]).shares_node(edited.at_path([2, 0, 1]))
    text = edited.build()
    assert f'job=s + {name}' in text and rf'"label", s + \{name}' in text
    assert Q.parse(text, "metricsql").build() == text == query.build()
    limit = len(text.encode())
    assert edited.analyze()["complexity"]["output_bytes"] == limit
    assert edited.build(max_output_bytes=limit) == text
    with pytest.raises(ValueError, match="max_output_bytes"):
        edited.build(max_output_bytes=limit - 1)


def test_numeric_keyword_references_follow_their_destination_syntax():
    source = r'WITH (Inf="a", NaN="pi") label_set(up{job=Inf+NaN},"label",\Inf+\NaN)'
    query = Q.parse(source, "metricsql")
    fragment = query.at_path([2, 0, 1])
    expression = query.at_path([2, 2])
    for left, right in zip(fragment.children(), expression.children()):
        assert left.shares_node(right)
    edited = query.replace_at([2, 2], fragment)
    assert edited.at_path([2, 0, 1]).shares_node(edited.at_path([2, 2]))
    text = edited.build()
    assert 'job=Inf + NaN' in text and r'"label", \Inf + \NaN' in text
    assert query.build() == text == Q.parse(text, "metricsql").build()
    assert edited.analyze()["complexity"]["output_bytes"] == len(text)
    with pytest.raises(ValueError, match="max_output_bytes"):
        edited.build(max_output_bytes=len(text) - 1)
    with pytest.raises(ValueError, match="unbound template reference"):
        fragment.build()


@pytest.mark.parametrize("name", ["Inf", "NaN"])
def test_numeric_keyword_builder_reference_still_works_in_filter_lists(name):
    source = Q.parse('WITH (f={job="api"}) up{f}', "metricsql")
    query = source.with_(**{name: Q.parse('{zone="eu"}', "metricsql")})
    edited = query.replace_at([1, 1, 1], Q.reference(name))
    assert edited.at_path([1, 1, 0]).shares_node(query.at_path([1, 1, 0]))
    text = edited.build()
    assert f'__name__="up",{name}}}' in text and '__name__="up",f}' in query.build()
    assert edited.analyze()["complexity"]["output_bytes"] == len(text)
    assert Q.parse(text, "metricsql").build() == text


def test_reserved_binding_does_not_override_a_numeric_literal():
    query = Q.parse(r"WITH (Inf=up) \Inf + Inf", "metricsql")
    assert query.at_path([1, 1]).build() == "inf"
    changed = query.replace_at([0], Q.from_metric("down"))
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert changed.build() == r"WITH (Inf = down) (((\Inf) + inf))"


def test_quoted_only_parameter_survives_shared_selector_branch_edits():
    name = "a\U000f0000"
    metric = f'__name__="{name}"'
    original = Q.parse(
        f'WITH (f("{name}")={{{metric},job="api" or zone="eu"}}) f(up)', "metricsql"
    )
    edited = original.replace_at([0, 0, 1, 1], Q.parse('{job="db"}', "metricsql"))
    for path in ([0, 0, 0], [0, 0, 1, 0], [1]):
        assert original.at_path(path).shares_node(edited.at_path(path))
    text = edited.build()
    assert text.count(metric) == 2 and 'job="db"' in text and 'zone="eu"' in original.build()
    size = len(text.encode())
    assert Q.parse(text, "metricsql", max_output_bytes=size).build() == text
    with pytest.raises(ValueError, match="max_output_bytes"):
        edited.build(max_output_bytes=size - 1)
    with pytest.raises(ValueError, match="unbound WITH"):
        edited.at_path([0, 0]).build()
    with pytest.raises(ValueError, match="unnamed"):
        edited.replace_at([0, 0, 1], Q.from_metric("down"))


@pytest.mark.parametrize("name", ["a\U000f0000", "a-b"])
def test_parsed_parameter_moved_to_builder_matcher_needs_a_plain_identifier(name):
    query = Q.parse(
        f'WITH (f("{name}")=label_set(up,"job",{{__name__="{name}"}})) f("api")',
        "metricsql",
    )
    reference = query.at_path([0, 0, 2])
    for value in (reference, reference + "x", "x" + reference):
        matcher = Q.from_metric("up").where_eq("job", value)
        with pytest.raises(ValueError, match="unescaped WITH name"):
            query.replace_at([0, 0], matcher)
        with pytest.raises(ValueError, match="unescaped WITH name"):
            matcher.build("metricsql")
    assert Q.parse(query.build(), "metricsql").build() == query.build()


def test_parsed_query_composes_and_owns_its_source():
    source = 'rate(requests_total{job="api"}[5m])'
    parsed = Q.parse(source)
    del source
    gc.collect()
    assert parsed.sum().by("job").build("promql") == 'sum by (job) (rate(requests_total{job="api"}[5m]))'
    assert parsed.build("promql") == 'rate(requests_total{job="api"}[5m])'
    assert copy.copy(parsed) is parsed
    assert copy.deepcopy(parsed) is parsed
    assert not hasattr(parsed, "__dict__")
    with pytest.raises(AttributeError, match="immutable"):
        parsed._handle = None
    assert Q.from_string("up + 1").build() == '"up + 1"'


def test_vm_placeholders_are_tokens_and_keep_automatic_windows():
    saved = Q.parse("rate(up[$__rate_interval]) + $__interval", "metricsql")
    assert saved.at_path([0, 0]).node_kind() == "range"
    edited = saved.replace_at([0, 0, 0], Q.from_metric("down"))
    assert edited.at_path([1]).shares_node(saved.at_path([1]))
    assert edited.build() == "(rate(down[$__rate_interval]) + 1i)"
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    assert Q.parse("up[$__interval:2m]", "metricsql").build() == "(up)[:2m]"
    assert Q.parse("up[5m:$__interval]", "metricsql").build() == "(up)[5m:1i]"
    quoted = 'up{job="$__interval"}'
    assert Q.parse(quoted + ' # $__rate_interval', "metricsql").build() == quoted
    for name in ("$__range", "$__interval_ms", "$__intervalX", "$job"):
        with pytest.raises(ParseError):
            Q.parse("up[" + name + "]", "metricsql")


def test_vm_numeric_literals_and_duration_contexts():
    tree = Q.parse("up > 1MiB", "metricsql")
    assert tree.at_path([1]).node_kind() == "number"
    assert tree.build() == "(up > 1048576)"
    changed = tree.replace_at([1], Q.parse("0xFF", "metricsql"))
    assert changed.at_path([0]).shares_node(tree.at_path([0]))
    assert changed.build() == "(up > 255)"
    assert Q.parse("1m", "metricsql").build() == "1m"
    assert Q.parse("a + fill(1m) b", "metricsql").build() == "(a + fill(1000000) b)"
    assert Q.parse("1MiBif up", "metricsql").build() == "(1048576 if up)"
    assert Q.parse("1KiBdefault up", "metricsql").build() == "(1024 default up)"
    assert Q.parse("WITH (w=1KiB) w", "metricsql").build() == "WITH (w = 1KiB) (w)"
    for source in ("1.2.", "0xF.Fp2", "0b11.0", "0o7.", "1.2e3.", "1KiB."):
        with pytest.raises(ParseError) as invalid:
            Q.parse(source, "metricsql")
        assert invalid.value.kind == "syntax"
    for source in ("WITH (w=1KiB) up[w]", "WITH (w=0x10) up offset w", "up[1M]"):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")


def test_vm_duration_token_boundaries_and_shared_edits():
    for source in ("1e3s", "1_000s", "1e3m", "1_000ms", ".5ms", "1Mif up", "up[1_000m]", "up[.5m]"):
        with pytest.raises(ParseError) as invalid:
            Q.parse(source, "metricsql")
        assert invalid.value.kind == "syntax"
    saved = Q.parse("up offset 1h-5m + down", "metricsql")
    updated = saved.replace_at([0, 0], Q.from_metric("other"))
    assert updated.build() == "(other offset 1h-5m + down)"
    assert updated.at_path([1]).shares_node(saved.at_path([1]))
    assert Q.parse("up offset 1h - 5m", "metricsql").node_kind() == "binary"
    assert Q.parse("up offset 1h-5m").node_kind() == "binary"
    assert Q.parse("up[5m:0s]", "metricsql").replace_at([0], Q.from_metric("x")).build() == "(x)[5m:0s]"
    with pytest.raises(ParseError):
        Q.parse("up[5m:0s]")
    with pytest.raises(ValueError):
        Q.from_metric("up").subquery("5m", "0s")


def test_metricsql_fill_preserves_sides_and_dialect_across_edits():
    source = "a + fill_left(0) fill_right(-1) b"
    tree = Q.parse(source, "metricsql")
    edited = tree.replace_at([1], Q.from_metric("c"))
    assert tree.build() == "(" + source + ")"
    assert edited.build() == "(a + fill_left(0) fill_right(-1) c)"
    assert edited.at_path([0]).shares_node(tree.at_path([0]))
    flags = ("promql-binop-fill-modifiers",)
    with pytest.raises(ValueError):
        edited.build("promql", features=flags)
    with pytest.raises(ParseError):
        Q.parse(source)
    prom = Q.parse(source, features=flags)
    assert prom.build("promql", features=flags) == tree.build()
    with pytest.raises(ValueError):
        prom.build()

    repeated = "a + fill(1) fill_left(-2) b"
    assert Q.parse(repeated, "metricsql").build() == "(a + fill_left(-2) fill_right(1) b)"
    with pytest.raises(ParseError):
        Q.parse(repeated, features=flags)
    join = Q.parse('a + on(job) group_left(*) prefix "src_" fill(1) b', "metricsql")
    renamed = join.replace_at([2], Q.from_string("dst_"))
    assert renamed.build() == '(a + on (job) group_left (*) prefix "dst_" fill(1) b)'
    assert Q.parse(renamed.build(), "metricsql").build() == renamed.build()


def test_metricsql_fill_overrides_are_bounded_by_the_final_sides():
    prefix = "a + on (" + "x" * 4096 + ") "
    source = prefix + "fill_left(1) fill(2) fill_right(3) " * 500 + "b"
    tree = Q.parse(source, "metricsql", max_expanded_nodes=5)
    assert tree.build() == "(" + prefix + "fill_left(2) fill_right(3) b)"
    with pytest.raises(ParseError) as rejected:
        Q.parse(source, "metricsql", max_work=100)
    assert rejected.value.kind == "limit"


def test_keep_metric_names_on_clocks_and_scalar_operands():
    tree = Q.parse("a + b @ end() keep_metric_names", "metricsql")
    clock = tree.at_path([1, 1])
    assert clock.node_kind() == "keep_metric_names"
    assert clock.value_type() == "scalar"
    edited = tree.replace_at([1, 1, 0], Q.parse("start()", "metricsql"))
    assert edited.build() == "(a + b @ (start() keep_metric_names))"
    for path in ([0], [1, 0]):
        assert edited.at_path(path).shares_node(tree.at_path(path))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    scalar = Q.parse("(1 + 2) keep_metric_names", "metricsql")
    assert scalar.replace_at([0, 0], Q.from_scalar(7)).build() == "(7 + 2) keep_metric_names"
    with pytest.raises(ValueError):
        scalar.replace_at([0], Q.from_scalar(7))
    with pytest.raises(ValueError):
        clock.at_path([0]).keep_metric_names()


def test_keep_metric_names_distinguishes_negation_and_outer_sum():
    outer = Q.parse("a + -b keep_metric_names", "metricsql")
    inner = Q.parse("a + (-b) keep_metric_names", "metricsql")
    assert outer.node_kind() == inner.at_path([1]).node_kind() == "keep_metric_names"
    assert inner.at_path([1, 0]).node_kind() == "unary"
    edited = inner.replace_at([1, 0, 0], Q.from_metric("other"))
    assert edited.at_path([0]).shares_node(inner.at_path([0]))
    text = "(a + (-(other)) keep_metric_names)"
    assert edited.build(max_output_bytes=len(text)) == text
    assert Q.parse(text, "metricsql").build() == text
    with pytest.raises(ValueError):
        edited.build(max_output_bytes=len(text) - 1)
    query = Q.parse("WITH (f(x)=(-x) keep_metric_names) f(up)+f(1)", "metricsql")
    assert [n.value_type() for n in query.at_path([1]).children()] == ["instant", "scalar"]


def test_saved_keep_names_edits_share_unmodified_branches():
    original = Q.from_metric("requests_total").rate("5m").keep_metric_names()
    saved = original.add(1).keep_metric_names().build()
    parsed = Q.parse(saved, "metricsql")
    assert parsed.node_kind() == parsed.at_path([0, 0]).node_kind() == "keep_metric_names"
    edited = parsed.replace_at([0, 1], Q.from_scalar(2))
    assert edited.at_path([0, 0]).shares_node(parsed.at_path([0, 0]))
    assert parsed.build() == saved
    assert edited.build() == "(rate(requests_total[5m]) keep_metric_names + 2) keep_metric_names"
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError):
        parsed.replace_at([0], Q.from_metric("other"))
    with pytest.raises(ParseError):
        Q.parse(saved)


@pytest.mark.parametrize("source", ["ru(free, total)", "ttf(up)", "range_median(up)", 'alias(up, "x")'])
def test_keep_names_cannot_retarget_a_default_with_template(source):
    saved = Q.parse("abs(up) keep_metric_names", "metricsql")
    target = Q.parse(source, "metricsql")
    with pytest.raises(ValueError, match="WITH template"):
        saved.replace_at([0], target)
    assert saved.build() == "abs(up) keep_metric_names"
    text = target.keep_metric_names().build()
    wrapped = Q.parse(text, "metricsql")
    assert wrapped.build() == text
    assert wrapped.node_kind() == "keep_metric_names"
    with pytest.raises(ValueError, match="WITH template"):
        wrapped.replace_at([0], saved.at_path([0]))
    assert saved.replace_at([0], target.abs()).build() == "abs(" + target.build() + ") keep_metric_names"


def test_string_addition_suffix_preserves_grouping_and_substitution():
    original = Q.parse('("a" + ("b")) keep_metric_names', "metricsql")
    assert original.node_kind() == "keep_metric_names"
    assert original.at_path([0]).node_kind() == "parentheses"
    assert original.at_path([0, 0]).node_kind() == "binary"
    changed = original.replace_at([0, 0, 1, 0], Q.from_string("x"))
    assert changed.at_path([0, 0, 0]).shares_node(original.at_path([0, 0, 0]))
    assert changed.build() == '("a" + ("x")) keep_metric_names'
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="keep_metric_names"):
        original.replace_at([0, 0, 1], Q.from_string("b"))
    with pytest.raises(ParseError):
        Q.parse('("a" + "b") keep_metric_names', "metricsql")

    source = Q.parse('WITH(s="a",b=s+"pi" keep_metric_names) up{job=~b}', "metricsql")
    edited = source.replace_at([1, 0, 1], Q.from_string("bc"))
    assert edited.at_path([2]).shares_node(source.at_path([2]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        source.replace_at([1, 0, 1], Q.from_string("["))
    with pytest.raises(ParseError):
        Q.parse('WITH(s="a",b=(s+"pi") keep_metric_names) up{job=b}', "metricsql")


@pytest.mark.parametrize("comma", ["", ","])
def test_double_group_keeps_the_suffix_on_the_outer_string_addition(comma):
    query = Q.parse(f'"a" + (("b" + on() "c"){comma}) keep_metric_names', "metricsql")
    assert query.node_kind() == "keep_metric_names"
    assert query.at_path([0, 1, 0, 0]).node_kind() == "binary"
    edited = query.replace_at([0, 1, 0, 0, 1], Q.from_string("d"))
    assert edited.at_path([0, 0]).shares_node(query.at_path([0, 0]))
    assert Q.parse(edited.build(), "metricsql").node_kind() == "keep_metric_names"
    with pytest.raises(ValueError, match="keep_metric_names"):
        query.replace_at([0, 1], query.at_path([0, 1, 0]))
    inner = Q.parse('"a" + ("b" + on() "c") keep_metric_names', "metricsql")
    assert inner.at_path([1]).node_kind() == "keep_metric_names"


def test_string_addition_edit_cannot_move_its_suffix_to_a_call():
    source = Q.parse('WITH(s="a",f(x)=x,m=f("x")) s+"b" keep_metric_names', "metricsql")
    with pytest.raises(ValueError, match="keep_metric_names"):
        source.replace_at([3, 0, 1], source.at_path([2]))
    assert source.build().endswith('s + "b" keep_metric_names')


@pytest.mark.parametrize("replacement", ['s+f("x")', '(s+"x")', 's+WITH() "x"'])
def test_string_addition_suffix_rejects_exposed_operations_after_edit(replacement):
    source = Q.parse(
        f'WITH(s="a",f(x)=x,m={replacement}) s+"b" keep_metric_names', "metricsql",
    )
    with pytest.raises(ValueError, match="keep_metric_names"):
        source.replace_at([3, 0, 1], source.at_path([2]))
    assert source.at_path([3]).node_kind() == "keep_metric_names"


def test_adding_a_suffixed_addition_cannot_duplicate_the_suffix():
    source = Q.parse('"a" + ("b") keep_metric_names', "metricsql")
    with pytest.raises(ValueError, match="keep_metric_names"):
        source.replace_at([0, 1], source)
    raw = Q.parse('WITH(s="a",m="c"+"d") s+"b" keep_metric_names', "metricsql")
    edited = raw.replace_at([2, 0, 1], raw.at_path([1]))
    assert edited.at_path([2, 0, 1]).shares_node(raw.at_path([1]))
    rebuilt = Q.parse(edited.build(), "metricsql")
    assert rebuilt.at_path([2]).node_kind() == "keep_metric_names"
    assert rebuilt.build() == edited.build()


def test_suffixed_string_call_rechecks_regex_after_edit():
    source = Q.parse('WITH(f(x)=x,s=f("api") keep_metric_names) up{job=~s}', "metricsql")
    edited = source.replace_at([1, 0, 0], Q.from_string("worker"))
    for path in ([0], [2]):
        assert edited.at_path(path).shares_node(source.at_path(path))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        source.replace_at([1, 0, 0], Q.from_string("["))


def test_keep_names_on_template_calls_stays_with_the_call_after_edits():
    source = "WITH (f(x)=abs(x)) a + f(up) keep_metric_names"
    tree = Q.parse(source, "metricsql")
    assert tree.at_path([1]).node_kind() == "binary"
    assert tree.at_path([1, 1]).node_kind() == "keep_metric_names"
    edited = tree.replace_at([1, 1, 0, 0], Q.from_metric("other"))
    for path in ([0], [1, 0]):
        assert edited.at_path(path).shares_node(tree.at_path(path))
    text = "WITH (f(x) = abs(x)) ((a + f(other) keep_metric_names))"
    assert edited.build(max_output_bytes=len(text)) == text
    assert Q.parse(text, "metricsql").build() == text
    assert "f(up) keep_metric_names" in tree.build()
    with pytest.raises(ValueError, match="WITH template"):
        tree.replace_at([1, 1, 0], Q.from_metric("up").abs())
    alias = Q.parse('alias(up,"old") keep_metric_names', "metricsql")
    renamed = alias.replace_at([0, 1], Q.from_string("new"))
    assert renamed.build() == 'alias(up, "new") keep_metric_names'
    assert renamed.at_path([0, 0]).shares_node(alias.at_path([0, 0]))


@pytest.mark.parametrize(("source", "call"), [
    ("RU(free,total)", "RU(free,total)"),
    ('温度 + ALIAS(up,"x") keep_metric_names', 'ALIAS(up,"x")'),
])
def test_keep_names_wrong_case_error_covers_the_template_call(source, call):
    with pytest.raises(ParseError) as error:
        Q.parse(source, "metricsql")
    assert error.value.kind == "validation"
    assert source.encode()[error.value.start:error.value.end] == call.encode()


def test_keep_names_preserves_empty_parentheses_on_value_calls():
    tree = Q.parse("WITH (m=up) m() keep_metric_names", "metricsql")
    edited = tree.replace_at([0], Q.from_metric("other"))
    assert edited.at_path([1]).shares_node(tree.at_path([1]))
    assert edited.build() == "WITH (m = other) (m() keep_metric_names)"
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ParseError):
        Q.parse("WITH (m=up) m keep_metric_names", "metricsql")


def test_parse_errors_report_utf8_byte_ranges_and_recover():
    source = '{"温度"} + @'
    with pytest.raises(ParseError) as failure:
        Q.parse(source)
    error = failure.value
    assert isinstance(error, ValueError)
    assert error.kind == "syntax"
    assert (error.start, error.end) == (len(source.encode()) - 1, len(source.encode()))
    assert Q.parse("up").build("promql") == "up"
    assert error.kind == "syntax"  # Retaining an exception does not retain mutable TLS state.


def test_nul_in_source_is_parsed_without_truncation():
    with pytest.raises(ParseError) as failure:
        Q.parse("up\0 + other")
    assert (failure.value.start, failure.value.end) == (2, 3)
    assert Q.parse('up{job="a\0b"}').build("promql") == r'up{job="a\u0000b"}'


def test_parse_error_survives_copy_and_worker_process_propagation():
    with ProcessPoolExecutor(max_workers=1) as pool:
        with pytest.raises(ParseError) as failure:
            pool.submit(Q.parse, "up + @").result(timeout=30)
        assert pool.submit(str.lower, "UP").result(timeout=30) == "up"
    for restored in (copy.copy(failure.value), copy.deepcopy(failure.value),
                     pickle.loads(pickle.dumps(failure.value))):
        assert (restored.kind, restored.start, restored.end) == ("syntax", 5, 6)
        assert str(restored) == str(failure.value)


def test_edit_with_without_expanding_shared_references():
    original = Q.parse("WITH (x = up, threshold = 2) x + x > threshold", "metricsql")
    value, threshold, body = original.children()
    left, right = body.at_path([0]).children()
    assert left.shares_node(right)
    assert not left.shares_node(value)
    assert body.at_path([1]).value_type() == threshold.value_type() == "scalar"
    edited = original.replace_at([1], Q.from_scalar(5), "metricsql")
    assert edited.at_path([2]).shares_node(body)
    assert edited.at_path([0]).shares_node(value)
    assert original.build() == "WITH (x = up, threshold = 2) (((x + x) > threshold))"
    assert edited.build() == "WITH (x = up, threshold = 5) (((x + x) > threshold))"
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    single = edited.replace_at([2, 0, 0], Q.from_metric("down"), "metricsql")
    assert single.at_path([2, 0, 1]).shares_node(right)
    assert single.build() == "WITH (x = up, threshold = 5) (((down + x) > threshold))"
    assert edited.at_path([2, 0, 0]).shares_node(left)
    with pytest.raises(ValueError):
        edited.build("promql")
    with pytest.raises(ValueError, match="unbound"):
        left.build()


def test_with_function_edits_share_the_definition_or_the_call_site():
    original = Q.parse("WITH (scale(x, n) = x * n) scale(up, 2) + scale(down, 3)", "metricsql")
    definition, body = original.children()
    first, second = body.children()
    assert [arg.value_type() for arg in first.children()] == ["instant", "scalar"]
    assert definition.at_path([0, 1]).value_type() == "scalar"
    changed_call = original.replace_at([1, 0, 1], Q.from_scalar(5))
    assert changed_call.at_path([0]).shares_node(definition)
    assert changed_call.at_path([1, 1]).shares_node(second)
    assert changed_call.build().endswith("((scale(up, 5) + scale(down, 3)))")
    changed_function = original.replace_at([0, 0, 1], Q.from_scalar(10))
    assert changed_function.at_path([1]).shares_node(body)
    assert changed_function.build().startswith("WITH (scale(x, n) = (x * 10))")
    assert original.build() == "WITH (scale(x, n) = (x * n)) ((scale(up, 2) + scale(down, 3)))"
    with pytest.raises(ValueError, match="type"):
        original.replace_at([1, 0, 1], Q.from_metric("other"))


def test_with_call_signature_survives_edits_and_rejects_foreign_arguments():
    source = Q.parse("WITH (f(x) = x + up) f(1) + f(2)", "metricsql")
    other = Q.parse("WITH (f(x) = x + up) f(down)", "metricsql")
    changed = source.replace_at([0, 0, 1], Q.from_metric("other"))
    for query in (source, changed):
        with pytest.raises(ValueError, match="signature"):
            query.replace_at([1, 0], other.at_path([1]))
        with pytest.raises(ValueError, match="signature"):
            query.replace_at([0], other.at_path([0]))
        with pytest.raises(ValueError, match="parameter type"):
            query.replace_at([0, 0, 1], other.at_path([0, 0, 0]))
    assert changed.at_path([1]).shares_node(source.at_path([1]))
    shadowed = Q.parse("WITH (f(x) = x, g(f) = f) f(up) + g(up)", "metricsql")
    with pytest.raises(ValueError, match="cannot call WITH parameter"):
        shadowed.replace_at([1, 0], shadowed.at_path([2, 0]))


def test_edits_reject_selectors_and_calls_that_become_template_references():
    source = Q.parse("WITH (a = 1, f(x) = up) f(1)", "metricsql")
    for replacement in (Q.from_metric("x"), Q.from_metric("a"), Q.parse('{__name__="x"}')):
        with pytest.raises(ValueError, match="capture"):
            source.replace_at([1, 0], replacement)
    assert source.replace_at([1, 0], Q.from_metric("other")).at_path([2]).shares_node(
        source.at_path([2])
    )
    other = Q.parse("WITH (f(abs) = up) f(1)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        other.replace_at([0, 0], Q.parse("abs(up)"))


def test_computed_metric_names_validate_each_call_and_share_definitions():
    query = Q.parse(
        'WITH(f(s)={__name__=s+"_total",job="api"}) f("first")+f("other")', "metricsql"
    )
    edited = query.replace_at([1, 0, 0], Q.from_string("second"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert 'f("second")' in edited.build() and 'f("first")' in query.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    conflict = Q.parse('WITH(f(s)=up{__name__=s},g(a)=f(a)) g("up")+g("up")', "metricsql")
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        conflict.replace_at([2, 1, 0], Q.from_string("other"))


def test_computed_metric_names_use_declaration_scope_and_recheck_capture():
    query = Q.parse('WITH(m=up,f(s)={__name__=s}) WITH(m=1) f("m")', "metricsql")
    assert Q.parse(query.build(), "metricsql").build() == query.build()
    with pytest.raises(ValueError, match="capture"):
        query.replace_at([2, 1, 0], Q.from_string("s"))
    with pytest.raises(ValueError, match="capture"):
        Q.parse('WITH(f(x,s)={__name__=s}) f(1,"x")', "metricsql")


def test_computed_selector_alternatives_are_local_to_each_call():
    source = Q.parse(
        'WITH(m=up{job="a" or job="b"},f(s,t)=WITH(n={__name__=s}) '
        '{__name__=t,zone="a" or zone="b"}) f("m","down")+f("up","n")',
        "metricsql",
    )
    with pytest.raises(ValueError, match="cannot both contain or"):
        source.replace_at([2, 1, 0], Q.from_string("m"))
    changed = source.replace_at([2, 1, 0], Q.from_string("healthy"))
    assert changed.at_path([2, 0]).shares_node(source.at_path([2, 0]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


@pytest.mark.parametrize("binding", ["n={__name__=s}[5m]", "n()={__name__=s}"])
def test_metric_name_edit_respects_dependent_or_filters(binding):
    source = Q.parse(
        'WITH(m=up{job="a" or job="b"},f(s)=WITH(' + binding + ') '
        'n{zone="a" or zone="b"}) f("up")', "metricsql",
    )
    with pytest.raises(ValueError, match="cannot both contain or"):
        source.replace_at([2, 0], Q.from_string("m"))
    assert Q.parse(source.build(), "metricsql").build() == source.build()


def test_shared_zero_argument_name_keeps_distinct_declaration_constraints():
    query = Q.parse(
        'WITH(m=up{job="a" or job="b"},f(s)=WITH(n()={__name__=s}) n{env="x"},'
        'g(s)=WITH(n()={__name__=s}) n{zone="a" or zone="b"}) f("m")+g("up")',
        "metricsql",
    )
    definition = query.at_path([1, 0, 0])
    edited = query.replace_at([2, 0, 0], definition)
    assert edited.at_path([2, 0, 0]).shares_node(definition)
    assert edited.build() == query.build()
    with pytest.raises(ValueError, match="cannot both contain or"):
        edited.replace_at([3, 1, 0], Q.from_string("m"))


def test_reused_with_block_retains_each_enclosing_function_constraint():
    query = Q.parse(
        'WITH(m=up{job="a" or job="b"},'
        'f(s)=WITH(h(a)=a{env="x"}) WITH(n()={__name__=s}) h(n),'
        'g(s)=WITH(h(a)=a{zone="a" or zone="b"}) WITH(n()={__name__=s}) h(n)) '
        'f("m")+g("up")', "metricsql",
    )
    block = query.at_path([1, 0, 1])
    edited = query.replace_at([2, 0, 1], block)
    assert edited.at_path([2, 0, 1]).shares_node(block)
    assert edited.build() == query.build()
    with pytest.raises(ValueError, match="cannot both contain or"):
        edited.replace_at([3, 1, 0], Q.from_string("m"))


def test_conditional_name_checks_follow_the_shared_block_and_current_arguments():
    query = Q.parse(
        'WITH(m=up{job="a" or job="b"},'
        'f(s,x)=WITH(n={__name__=s}) {x or __name__="n"},'
        'g(s,x)=WITH(n={__name__=s}) {x or __name__="n"}) '
        'f("up",{job="a"})+g("up",{job="a"})', "metricsql",
    )
    edited = query.replace_at([2, 0], query.at_path([1, 0]))
    assert edited.at_path([2, 0]).shares_node(edited.at_path([1, 0]))
    with pytest.raises(ValueError, match="cannot both contain or"):
        edited.replace_at([3, 0, 0], Q.from_string("m"))
    filtered = edited.replace_at([3, 0, 1], Q.parse('{__name__=~"a"}', "metricsql"))
    changed = filtered.replace_at([3, 0, 0], Q.from_string("m"))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


def test_computed_metric_name_cannot_capture_a_typed_binding():
    source = Q.parse('WITH (f(x, s) = up) f(1, "x")', "metricsql")
    ref = Q.reference("s", kind="string")
    for value in (ref, "" + ref):
        selector = Q.from_labels().where_eq("__name__", value)
        with pytest.raises(ValueError, match="computed metric name"):
            source.replace_at([0, 0], selector)
        assert selector.with_(s="x").build()
    indirect = Q.from_labels().where_eq("__name__", ref).with_(s="x")
    with pytest.raises(ValueError, match="computed metric name"):
        source.at_path([1]).with_(m=indirect, f=source.at_path([0])).build()


def test_modifier_capture_and_repeated_argument_expansion():
    source = Q.parse("WITH (f(job) = up) f(1)", "metricsql")
    for expr in ("sum by (job)(up)", "up + on(job) down", "up + ignoring(job) down"):
        with pytest.raises(ValueError, match="capture"):
            source.replace_at([0, 0], Q.parse(expr))
    quoted = Q.parse("WITH (f(without) = up) f(1)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        quoted.replace_at([0, 0], Q.from_metric("up").sum().by("without"))
    later = Q.parse("WITH (f(job, x) = x) f(1, up)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        later.replace_at([1, 1], Q.from_metric("up").sum().by("job"))


@pytest.mark.parametrize("name", ["start", "end"])
def test_timestamp_capture_is_rejected_during_parsing_and_editing(name):
    with pytest.raises(ParseError, match="capture"):
        Q.parse(f"WITH (f({name}, x) = x) f(1, up @ {name}())", "metricsql")
    source = Q.parse(f"WITH (f({name}) = up) f(1)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        source.replace_at([0, 0], Q.parse(f"up @ {name}()"))
    assert source.replace_at([0, 0], Q.parse("up @ 1")).at_path([1]).shares_node(source.at_path([1]))


def test_nested_pattern_edits_keep_the_original_scope_and_shared_use():
    query = Q.parse('WITH (p="[", s=WITH(p="api") p+".*") up{job=~s}', "metricsql")
    edited = query.replace_at([1, 0], Q.from_string("worker"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([2]).shares_node(query.at_path([2]))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert 'p = "worker"' in edited.build() and 'p = "api"' in query.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([1, 0], Q.from_string("["))


@pytest.mark.parametrize(("tail", "result"), [
    ("[1m]", "range"), ("[5m:30s]", "range"), (" offset 1h", "instant"),
    (" @ start()", "instant"), (" @ (end()-1)", "instant"),
])
def test_string_rollups_preserve_source_and_group_replacement(tail, result):
    query = Q.parse('"s"' + tail, "metricsql")
    assert query.value_type() == result
    assert query.at_path([0]).value_type() == "string"
    operand = Q.parse('"a" + on() "b"', "metricsql")
    edited = query.replace_at([0], operand)
    assert edited.at_path([0]).shares_node(operand)
    if len(query.children()) > 1:
        assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert edited.build().startswith('("a" + on () "b")')
    again = Q.parse(edited.build(), "metricsql")
    assert again.build() == edited.build() and again.value_type() == result
    with pytest.raises(ParseError):
        Q.parse('"s"' + tail, "promql")


@pytest.mark.parametrize("tail", ["[d]", "[d:d]", " offset d"])
def test_bound_string_rollup_edit_keeps_the_duration(tail):
    query = Q.parse('WITH(d=5m) "s"' + tail, "metricsql")
    edited = query.replace_at([1, 0], Q.from_string("t"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("tail", ["[5m]", " offset 1m", " @ 1"])
def test_string_rollup_protects_a_matching_keyword_after_edits(tail):
    saved = Q.parse(f'WITH(on="x") up + (on{tail})', "metricsql")
    edited = saved.replace_at([1, 0], Q.from_metric("down"))
    assert edited.at_path([1, 1]).shares_node(saved.at_path([1, 1]))
    assert f"down + (on{tail})" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_string_rollup_cannot_supply_a_matcher_or_a_literal_timestamp():
    for source in ('WITH(x="a" offset 1m) up{job=x}', 'up @ "1"', 'up @ ("1")'):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")


def test_signed_timestamps_keep_rollups_inside_the_operand():
    saved = Q.parse("up @ -1 offset 1h", "metricsql")
    assert saved.node_kind() == "at_expression"
    assert saved.at_path([1, 0]).node_kind() == "offset"
    edited = saved.replace_at([1, 0, 0], Q.from_scalar(2))
    assert edited.at_path([0]).shares_node(saved.at_path([0]))
    assert saved.build() == "up @ (-(1 offset 1h))"
    assert edited.build() == "up @ (-(2 offset 1h))"
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    inner = Q.parse("up @ +1[5m]", "metricsql")
    assert inner.replace_at([1, 0], Q.from_scalar(-2)).build() == "up @ ((-2)[5m])"
    assert Q.parse("up @ 1 offset 1h", "metricsql").node_kind() == "offset"
    assert Q.parse("up @ -1 ^ 2", "metricsql").node_kind() == "binary"
    literal = Q.parse("up @ -1", "metricsql")
    assert literal.node_kind() == "at" and len(literal.children()) == 1
    outer = literal.offset("1h")
    assert outer.build("metricsql") == "up offset 1h @ -1"
    assert outer.build("promql") == "up @ -1 offset 1h"
    with pytest.raises(ValueError, match="max_expanded_nodes"):
        outer.build("metricsql", max_expanded_nodes=2)
    unused = Q.parse("WITH (f(t)=up @ +t) down", "metricsql")
    for query in (unused, Q.parse(unused.build(), "metricsql")):
        assert query.at_path([0, 0, 1]).value_type() == "scalar"
    filtered = Q.parse('WITH (f(t)=up @ +t{job="api"}) down', "metricsql")
    for query in (filtered, Q.parse(filtered.build(), "metricsql")):
        assert query.at_path([0, 0, 1, 0]).value_type() == "instant"
    empty = Q.parse("WITH (f(t)=up @ t{} + (down offset t)) down", "metricsql")
    for query in (empty, Q.parse(empty.build(), "metricsql")):
        timestamp = query.at_path([0, 0, 0, 1])
        assert timestamp.value_type() == "scalar"
        assert timestamp.shares_node(query.at_path([0, 0, 1, 1]))
    when = Q.parse("up @ vector(30)", "metricsql")
    assert when.replace_at([1, 0], Q.from_scalar(40)).build() == "up @ (vector(40))"


def test_timestamp_references_share_nodes_and_keep_clock_spelling():
    source = Q.parse("WITH (t=1) up @ t + down @ t", "metricsql")
    reference = source.at_path([1, 0, 1])
    assert reference.value_type() == "scalar"
    assert reference.shares_node(source.at_path([1, 1, 1]))
    edited = source.replace_at([1, 0, 1], Q.from_scalar(42))
    assert edited.at_path([1, 1]).shares_node(source.at_path([1, 1]))
    assert edited.at_path([0]).shares_node(source.at_path([0]))
    assert "up @ (42)" in edited.build() and "up @ (t)" in source.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="value type"):
        source.replace_at([1, 0, 1], Q.from_metric("other"))

    clock = Q.parse("WITH (start=1) up @ START()", "metricsql")
    assert "down @ START()" in clock.replace_at([1, 0], Q.from_metric("down")).build()
    with pytest.raises(ValueError, match="capture"):
        clock.replace_at([1], Q.parse("down @ start()", "metricsql"))


def test_shadowed_aggregate_retains_modifier_metadata_across_argument_edits():
    query = Q.parse("WITH (sum(x)=x) sum by(job)(up) limit 5", "metricsql")
    edited = query.replace_at([1, 0], Q.from_metric("down"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert "sum(down) by (job) limit 5" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    ordinary = Q.parse("sum by(job)(up) limit 5", "metricsql")
    assert "by" in ordinary.build() and "limit 5" in ordinary.build()


def test_mixed_metric_alternatives_keep_literal_names_across_edits():
    query = Q.parse('WITH (m=up) {__name__="m" or __name__="n"}', "metricsql")
    edited = query.replace_at([0], Q.from_metric("other"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert '__name__="m"' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="capture"):
        query.replace_at([1, 1], query.at_path([1, 0]))
    ordered = Q.parse('WITH (m=up,s="m") {__name__="m",__name__=s or __name__="n"}', "metricsql")
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        ordered.replace_at([1], Q.from_string(""))
    duplicate = Q.parse('WITH (m=up{job="a" or job="b"},s="m") {__name__=s,__name__="m" or __name__="m"}', "metricsql")
    with pytest.raises(ValueError, match="cannot both contain or"):
        duplicate.replace_at([1], Q.from_string(""))
    renamed = query.replace_at([1, 0, 1], Q.from_string("api"))
    assert renamed.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert Q.parse(renamed.build(), "metricsql").build() == renamed.build()


def test_computed_name_filters_recheck_conflicts_and_do_not_retarget_siblings():
    literal = Q.parse('WITH (s="up") {job="api",__name__=s}', "metricsql")
    with pytest.raises(ValueError, match="selector"):
        literal.replace_at([1, 1], Q.from_string("s"))
    branches = Q.parse('WITH (m=up{job="a" or job="b"},s="m") {__name__=s,zone="us"}', "metricsql")
    nested = Q.parse('WITH (m=up,s="m",n={__name__=s},t="n") {__name__=t,zone="us" or zone="eu"}', "metricsql")
    with pytest.raises(ValueError, match="cannot both contain or"):
        nested.replace_at([0], branches.at_path([0]))
    renamed = branches.replace_at([1], Q.from_string("other"))
    assert renamed.at_path([2]).shares_node(branches.at_path([2]))
    assert Q.parse(renamed.build(), "metricsql").build() == renamed.build()
    deferred = Q.parse('WITH (x=custom(up),s="up") {__name__=s}', "metricsql")
    with pytest.raises(ValueError, match="selector"):
        deferred.replace_at([1], Q.from_string("x"))
    query = Q.parse('WITH (s="up") up{__name__=s}', "metricsql")
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        query.replace_at([0], Q.from_string("down"))
    query = Q.parse('WITH (s="api") {__name__=s or __name__="db" or zone="us"}', "metricsql")
    changed = query.replace_at([0], Q.from_string("worker"))
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert 'or zone="us"}' in changed.build()
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


def test_concatenated_bindings_keep_lexical_scope_and_validate_after_edits():
    source = 'WITH (a="api", b=a+".*") WITH (a="[") up{job=~b}'
    query = Q.parse(source, "metricsql")
    updated = query.replace_at([0], Q.from_string("worker"))
    assert updated.at_path([1]).shares_node(query.at_path([1]))
    assert updated.at_path([2]).shares_node(query.at_path([2]))
    assert Q.parse(updated.build(), "metricsql").build() == updated.build()
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([0], Q.from_string("["))
    metric = Q.parse('WITH (a="u", b=a+"p") up{__name__=b}', "metricsql")
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        metric.replace_at([0], Q.from_string("d"))


def test_regex_parameters_are_checked_at_each_call_and_after_forwarding():
    query = Q.parse('WITH (f(s)=up{job=~s},g(t)=f(t)) g("a")+g("b")', "metricsql")
    for path in ([2, 0, 0], [2, 1, 0]):
        with pytest.raises(ValueError, match="regex"):
            query.replace_at(path, Q.from_string("["))
    changed = query.replace_at([2, 0, 0], Q.from_string("api|worker"))
    assert changed.at_path([0]).shares_node(query.at_path([0]))
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    joined = Q.parse('WITH (f(a,b)=up{job=~a+b}) f("[","a]")', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        joined.replace_at([1, 1], Q.from_string("a"))
    nested = Q.parse('WITH (f(s)=WITH (a=s) up{job=~a}) f("api")', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        nested.replace_at([1, 0], Q.from_string("["))


def test_regex_alias_targets_are_checked_in_the_scope_of_the_declaration():
    source = 'WITH (r="a.*", s=r) WITH (r="[") up{job=~s}'
    query = Q.parse(source, "metricsql")
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([0], Q.from_string("["))
    updated = query.replace_at([0], Q.from_string("api|worker"))
    assert updated.at_path([1]).shares_node(query.at_path([1]))
    assert updated.at_path([2]).shares_node(query.at_path([2]))
    assert Q.parse(updated.build(), "metricsql").build() == updated.build()


def test_alias_resolution_uses_the_scope_at_each_declaration_after_edits():
    source = 'WITH (m=up, alias_m=m) WITH (m=abs(down)) alias_m{job="api"}'
    query = Q.parse(source, "metricsql")
    edited = query.replace_at([0], Q.from_metric("other"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert edited.at_path([2]).shares_node(query.at_path([2]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="selector"):
        query.replace_at([0], Q.parse("abs(up)", "metricsql"))
    filters = Q.parse('WITH (f={job="api"}, g=f) up{g}', "metricsql")
    with pytest.raises(ValueError, match="filter"):
        filters.replace_at([0], Q.from_metric("other"))
    duration = Q.parse("WITH (w=5m, y=w) up[y]", "metricsql")
    with pytest.raises(ValueError, match="duration"):
        duration.replace_at([0], Q.from_scalar(-1))


def test_alias_edits_follow_the_parser_rules_at_each_use_site():
    labels = Q.parse("WITH (a=(), b=(), c=a) sum by(b)(up)", "metricsql")
    with pytest.raises(ValueError, match="label parameter"):
        labels.replace_at([1], labels.at_path([2]))
    regex = Q.parse('WITH (s="api", t="dev", a=s) up{job=~t}', "metricsql")
    edited = regex.replace_at([1], regex.at_path([2]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        edited.replace_at([0], Q.from_string("["))
    nested = Q.parse('WITH (f(x)=WITH (a=x) a{job="api"}) f(up)', "metricsql")
    with pytest.raises(ValueError, match="selector"):
        nested.replace_at([1, 0], Q.parse("abs(up)"))
    empty = Q.parse("WITH (f(x)=WITH (a=x) a{}) f(abs(up))", "metricsql")
    with pytest.raises(ValueError, match="selector"):
        empty.replace_at([0, 0, 1, 1], nested.at_path([0, 0, 1, 1]))
    moved = nested.replace_at([1, 0], Q.from_metric("other"))
    assert moved.at_path([0]).shares_node(nested.at_path([0]))
    assert Q.parse(moved.build(), "metricsql").build() == moved.build()


def test_unknown_calls_stay_structured_and_cannot_be_moved_into_the_result():
    query = Q.parse("WITH (x=custom(up), y=x) up", "metricsql")
    edited = query.replace_at([0, 0], Q.from_metric("down"))
    assert "custom(down)" in edited.build()
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="unknown MetricsQL function"):
        edited.replace_at([2], edited.at_path([1]))
    with pytest.raises(ValueError, match="unknown MetricsQL function"):
        edited.at_path([0]).build("metricsql")
    restored = edited.replace_at([0], Q.from_metric("other"))
    assert "other" in restored.replace_at([2], restored.at_path([1])).build()


def test_metric_edits_do_not_make_unknown_calls_reachable():
    query = Q.parse("WITH (x=custom(up), y=x) down", "metricsql")
    for item in (Q.from_metric("x"), Q.from_metric("y"), Q.parse('{__name__="x"}', "metricsql")):
        with pytest.raises(ValueError, match="unknown MetricsQL function"):
            query.replace_at([2], item)
    active = Q.parse("WITH (x=custom(up), y=up) y", "metricsql")
    with pytest.raises(ValueError, match="unknown MetricsQL function"):
        active.replace_at([1], Q.from_metric("x"))
    inactive = Q.parse("WITH (x=custom(up), y=up) down", "metricsql")
    edited = inactive.replace_at([1], Q.from_metric("x"))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    nested = Q.parse("WITH (x=down) up", "metricsql").replace_at([1], Q.from_metric("x"))
    text = query.replace_at([2], nested).build()
    assert Q.parse(text, "metricsql").build() == text
    shadowed = Q.parse("WITH (abs=custom(up)) down", "metricsql")
    with pytest.raises(ValueError, match="unknown MetricsQL function"):
        shadowed.replace_at([1], Q.parse("abs(up)"))


def test_parameter_returns_use_the_argument_type_and_share_the_definition():
    query = Q.parse('WITH (f(x,y)=x) f(up,down) + f("api",up[5m])', "metricsql")
    assert [v.value_type() for v in query.at_path([1]).children()] == ["instant", "string"]
    changed = query.replace_at([1, 1, 0], Q.from_string("worker"))
    assert changed.at_path([0]).shares_node(query.at_path([0]))
    assert changed.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="signature"):
        query.replace_at([0, 0], Q.reference("y"))
    with pytest.raises(ValueError, match="signature"):
        query.replace_at([0, 0], Q.from_metric("other"))
    for calls in ('f(up,"s")+f(down,1)', 'f(down,1)+f(up,"s")'):
        original = Q.parse("WITH (f(x,y)=x) " + calls, "metricsql")
        with pytest.raises(ValueError, match="signature"):
            original.replace_at([0, 0], Q.from_metric("other"))
        assert Q.parse(original.build(), "metricsql").build() == original.build()
    ranges = Q.parse("WITH (f(x)=x) f(up) + f(up[1m])", "metricsql")
    assert ranges.at_path([1, 1]).value_type() == "range"
    mixed = Q.parse('WITH (f(x)=x) f("text")+f(2)', "metricsql")
    updated = mixed.replace_at([1, 1, 0], Q.from_scalar(3))
    assert Q.parse(updated.build(), "metricsql").build() == updated.build()


def test_vm_unary_transform_string_conversion_stays_local_to_the_dialect():
    original = Q.parse('abs("s")', "metricsql")
    assert original.replace_at([0], Q.from_string("t")).build() == 'abs("t")'
    assert original.build() == 'abs("s")'
    with pytest.raises(ValueError, match="MetricsQL"):
        original.build("promql")
    with pytest.raises(ValueError, match="requires Instant"):
        Q.from_string("s").abs()
    for source in ('abs()', 'abs("s","t")'):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")


@pytest.mark.parametrize("other", ["up", "up[1m]", "1"])
def test_vm_transform_calls_share_a_body_across_argument_types(other):
    for left, right in [(other, '"s"'), ('"s"', other)]:
        query = Q.parse(f"WITH (f(x)=abs(x)) f({left})+f({right})", "metricsql")
        index = int(left == other)
        edited = query.replace_at([1, index, 0], Q.from_string("t"))
        assert edited.at_path([0]).shares_node(query.at_path([0]))
        assert edited.at_path([1, 1 - index]).shares_node(query.at_path([1, 1 - index]))
        assert 'f("t")' in edited.build() and 'f("s")' in query.build()
        assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    original = Q.parse(f'WITH (f(x)=abs(x)) f({other})+f("s")', "metricsql")
    argument = original.at_path([0, 0, 0])
    revised = original.replace_at([0, 0], argument.ceil())
    assert revised.at_path([1]).shares_node(original.at_path([1]))
    assert "ceil(x)" in revised.build()


def test_vm_transform_edits_check_every_use_of_the_same_reference():
    query = Q.parse('WITH (f(x)=abs(x)) f(up)+f("s")', "metricsql")
    x = Q.reference("x")
    for body in (x.abs() + x, x + x.abs()):
        with pytest.raises(ValueError, match="signature"):
            query.replace_at([0, 0], body)
    nested = Q.parse('WITH (f(x)=scalar(abs(x))) f("s")+f(up)', "metricsql")
    assert [c.value_type() for c in nested.at_path([1]).children()] == ["scalar", "scalar"]


@pytest.mark.parametrize(("body", "args", "types"), [
    ("x == bool x", ('"s"', "up"), ("scalar", "instant")),
    ('x+x=="ss"', ('"s"', "2"), ("scalar", "instant")),
    ('(x=="s") + (x==1)', ('"s"', "1"), ("instant", "instant")),
    ("(x==x)==1", ('"s"', "2"), ("scalar", "scalar")),
    ("x == bool on(job) x", ('"s"', "up"), ("scalar", "instant")),
    ("x or x", ("up[1m]", "2"), ("instant", "scalar")),
    ("x ifnot x", ('"s"', "2"), ("instant", "scalar")),
    ("x[1m]", ("up", "2"), ("range", "range")),
    ("x[1m:2s]", ('"s"', "2"), ("range", "range")),
    ("x @ end()", ("up[1m]", '"s"'), ("range", "instant")),
    ("x offset 1m", ("up[1m]", "2"), ("range", "scalar")),
    ("(x+x) offset 1m", ("up[1m]", "2"), ("instant", "scalar")),
    ("(x==x) @ end()", ('"s"', "up"), ("scalar", "instant")),
    ("x+1", ("up[1m]", "2"), ("instant", "scalar")),
    ("x*2", ('"s"', "3"), ("instant", "scalar")),
    ("x+x", ('"s"', "up"), ("string", "instant")),
    ("sum(x)", ("up[5m]", "2"), ("instant", "instant")),
    ("abs(x)+x", ("up", '"s"'), ("instant", "instant")),
    ("up", ('"s"', "up"), ("instant", "instant")),
])
def test_mixed_series_calls_resolve_in_both_orders(body, args, types):
    for a, b in ((0, 1), (1, 0)):
        source = f"WITH(f(x)={body}) f({args[a]}) + f({args[b]})"
        tree = Q.parse(source, "metricsql")
        assert [c.value_type() for c in tree.at_path([1]).children()] == [types[a], types[b]]
        rebuilt = Q.parse(tree.build(), "metricsql")
        assert rebuilt.build() == tree.build()


@pytest.mark.parametrize("calls", ['f(up)+f("s")', 'f("s")+f(up)'])
def test_mixed_invalid_timestamp_is_a_validation_error_in_either_order(calls):
    with pytest.raises(ParseError) as error:
        Q.parse(f"WITH(f(x)=up @ x) {calls}", "metricsql")
    assert error.value.kind == "validation"


def test_forwarded_calls_validate_every_signature_when_definitions_change():
    tree = Q.parse("WITH(f(x)=x+1,g(y)=f(y)+2) g(up)+g(2)", "metricsql")
    assert [c.value_type() for c in tree.at_path([2]).children()] == ["instant", "scalar"]
    changed = tree.replace_at([0, 0, 1], Q.from_scalar(3))
    assert changed.at_path([1]).shares_node(tree.at_path([1]))
    updated = changed.replace_at([1, 0, 1], Q.from_scalar(4))
    assert updated.at_path([0]).shares_node(changed.at_path([0]))
    assert updated.at_path([2]).shares_node(tree.at_path([2]))
    assert Q.parse(updated.build(), "metricsql").build() == updated.build()
    other = Q.parse("WITH(f(x)=abs(x)) f(up)", "metricsql")
    with pytest.raises(ValueError, match="signature"):
        updated.replace_at([0], other.at_path([0]))
    with pytest.raises(ValueError, match="signature"):
        tree.replace_at([0, 0], Q.from_metric("other"))
    with pytest.raises(ValueError, match="signature"):
        tree.replace_at([1, 0], Q.from_metric("other"))


def test_forwarded_signatures_charge_retained_work_after_the_calls_are_removed():
    from itertools import product

    calls = ", ".join("g(" + ",".join(args) + ")" for args in product(("up", "1"), repeat=5))
    source = "WITH(f(a,b,c,d,e)=a,g(a,b,c,d,e)=f(a,b,c,d,e)) sum(" + calls + ")"
    tree = Q.parse(source, "metricsql")
    edited = tree.replace_at([2], Q.from_metric("m"))
    assert len(edited.build()) < 128
    assert edited.at_path([1]).shares_node(tree.at_path([1]))
    with pytest.raises(ValueError, match="forwarded signatures exceed max_output_bytes"):
        edited.build(max_output_bytes=128)


def test_forwarded_lookups_charge_equal_length_name_comparisons():
    prefix = "z" * 90
    callee = prefix + "0"
    query = Q.parse(f"WITH({callee}(x)=x+1,g(y)={callee}(y)) g(up)+g(2)", "metricsql")
    bindings = {callee: query.at_path([0])}
    bindings.update({prefix + str(i): Q.from_metric("up") for i in range(1, 9)})
    bindings.update({"g" + str(i): query.at_path([1]) for i in range(6)})
    edited = Q.from_metric("up").with_(**bindings)
    assert len(edited.build()) < 2000
    with pytest.raises(ValueError, match="forwarded binding lookup exceeds max_output_bytes"):
        edited.build(max_output_bytes=2000)


def test_replaying_a_forwarded_call_charges_the_original_literal():
    prefix = "WITH(f(x)=x,g(y)=f(y)+1." + "0" * 4096 + ") "
    assert Q.parse(prefix + "g(up)+g(up)", "metricsql", max_work=1024).build()
    with pytest.raises(ParseError) as caught:
        Q.parse(prefix + "g(up)+g(2)", "metricsql", max_work=1024)
    assert caught.value.kind == "limit"


def test_forwarded_string_substitution_preserves_sibling_calls():
    tree = Q.parse('WITH(f(x)=x+x,g(y)=f(y),v=g(up),s=g("a")) up{job=~s}', "metricsql")
    edited = tree.replace_at([3, 0], Q.from_string("b"))
    for i in (0, 1, 2, 4):
        assert edited.at_path([i]).shares_node(tree.at_path([i]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        tree.replace_at([3, 0], Q.from_string("["))


def test_mixed_offsets_preserve_range_calls_and_share_siblings():
    query = Q.parse("WITH(f(x)=x offset 1m) f(up)+f(up[1m])", "metricsql")
    edited = query.replace_at([1, 1, 0], Q.parse("other[2m]", "metricsql"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert Q.parse(edited.build(), "metricsql").at_path([1, 1]).value_type() == "range"
    with pytest.raises(ValueError, match="signature"):
        edited.replace_at([0, 0], Q.reference("x") * 2)


def test_mixed_comparison_rejects_edits_that_change_the_string_call():
    tree = Q.parse('WITH(f(x)=x == bool x) f(up)+f("s")', "metricsql")
    x = Q.reference("x")
    edited = tree.replace_at([0, 0], x > x)
    assert edited.at_path([1]).shares_node(tree.at_path([1]))
    assert Q.parse(edited.build(), "metricsql").at_path([1, 1]).value_type() == "scalar"
    with pytest.raises(ValueError, match="signature"):
        edited.replace_at([0, 0], x * x)


def test_mixed_addition_edits_recheck_non_primary_return_types():
    tree = Q.parse('WITH(f(x)=x+x) f(up)+f("s")', "metricsql")
    edited = tree.replace_at([1, 1, 0], Q.from_string("t"))
    assert edited.at_path([0]).shares_node(tree.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(tree.at_path([1, 0]))
    assert Q.parse(edited.build(), "metricsql").at_path([1, 1]).value_type() == "string"
    assert tree.at_path([0, 0]).value_type() == "string"
    identity = tree.replace_at([0, 0], Q.reference("x", kind="string"))
    assert identity.at_path([1]).shares_node(tree.at_path([1]))
    with pytest.raises(ValueError, match="signature"):
        tree.replace_at([0, 0], Q.from_string("constant"))
    with pytest.raises(ValueError, match="value type"):
        tree.replace_at([0, 0], Q.from_metric("other"))
    with pytest.raises(ValueError, match="value type"):
        tree.replace_at([0, 0], Q.reference("x") * 2)


def test_mixed_addition_rechecks_matchers_without_copying_other_calls():
    tree = Q.parse('WITH(f(x)=x+x,v=f(up),s=f("a")) up{job=~s}', "metricsql")
    edited = tree.replace_at([2, 0], Q.from_string("b"))
    for index in (0, 1, 3):
        assert edited.at_path([index]).shares_node(tree.at_path([index]))
    assert 's = f("a")' in tree.build()
    assert 's = f("b")' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="regex"):
        tree.replace_at([2, 0], Q.from_string("["))


def test_mixed_definition_edits_use_the_latest_argument_roles():
    source = Q.parse('WITH(f(x)=x*2) f(up)+f("s")', "metricsql")
    x = Q.reference("x")
    transformed = source.replace_at([0, 0], x.abs())
    assert transformed.at_path([1]).shares_node(source.at_path([1]))
    for tree in (transformed, Q.parse(transformed.build(), "metricsql")):
        with pytest.raises(ValueError, match="signature"):
            tree.replace_at([0, 0], x.abs() + x)
    # A different branch still has the original arithmetic contract.
    assert source.replace_at([0, 0], x.abs() + x).at_path([1]).shares_node(source.at_path([1]))


@pytest.mark.parametrize("text", [
    'WITH(f(a,b)=a) f(up,down)+f(up,"s")',
    'WITH(f(a,b,c)=a) f(up,down,up)+f(up,down,"s")',
    'WITH(f(a,b,c)=a) f(up,down,"s")+f(up,down,up)',
])
def test_forwarded_result_can_become_a_compatible_series_transform(text):
    source = Q.parse(text, "metricsql")
    revised = source.replace_at([0, 0], Q.reference("b").abs())
    assert revised.at_path([1]).shares_node(source.at_path([1]))
    assert Q.parse(revised.build(), "metricsql").build() == revised.build()
    assert revised.replace_at([0, 0], Q.reference("a")).build() == source.build()


def test_numeric_call_sites_share_one_body_and_recheck_their_results():
    query = Q.parse("WITH (f(x)=x) f(up)+f(2)", "metricsql")
    assert [c.value_type() for c in query.at_path([1]).children()] == ["instant", "scalar"]
    rebound = query.replace_at([0, 0], Q.reference("x"))
    assert rebound.build() == query.build()
    assert rebound.at_path([1]).shares_node(query.at_path([1]))
    # This body would change the scalar result. Reject its cached cost
    # before walking it to infer the incompatible signature.
    large = Q.from_metric("down")
    for _ in range(12):
        large = large + large
    with pytest.raises(ValueError, match="max_expanded_nodes"):
        query.replace_at([0, 0], large, max_expanded_nodes=10)
    with pytest.raises(ValueError, match="max_output_bytes"):
        query.replace_at([0, 0], large, max_output_bytes=20)
    with pytest.raises(ValueError, match="signature"):
        query.replace_at([0, 0], large)
    edited = query.replace_at([1, 0, 0], Q.from_metric("down"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    with pytest.raises(ValueError, match="signature"):
        query.replace_at([0, 0], Q.from_metric("down"))
    scoped = Q.parse("WITH (f(x,y)=x) f(up,1)+f(1,up)", "metricsql")
    other = Q.parse("WITH (f(x,y)=x) f(up,up)", "metricsql")
    with pytest.raises(ValueError, match="signature"):
        scoped.replace_at([1, 0], other.at_path([1]))
    nested = Q.parse("WITH (f(x,y)=x+y) f(up,f(1,2))", "metricsql")
    assert nested.at_path([1, 1]).value_type() == "scalar"
    assert nested.at_path([1]).value_type() == "instant"


def test_uncalled_parameters_keep_one_typed_reference_per_declaration():
    query = Q.parse("WITH (f(s)=up{job=s}+down{job=~s}, g(s)=up @ s) other", "metricsql")
    string = query.at_path([0, 0, 0, 1])
    assert string.value_type() == "string"
    assert string.shares_node(query.at_path([0, 0, 1, 1]))
    timestamp = query.at_path([1, 0, 1])
    assert timestamp.value_type() == "scalar"
    assert not timestamp.shares_node(string)
    edited = query.replace_at([1, 0, 0], Q.from_metric("new_metric"))
    assert edited.at_path([1, 0, 1]).shares_node(timestamp)
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_unused_function_body_remains_editable_and_the_same_named_metric_is_literal():
    query = Q.parse("WITH (f(x)=x+up) f", "metricsql")
    edited = query.replace_at([0, 0, 1], Q.from_metric("down"))
    assert edited.at_path([0, 0, 0]).shares_node(query.at_path([0, 0, 0]))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert edited.at_path([1]).build() == "f"
    assert "down" in edited.build() and "down" not in query.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("source, kind, operator", [
    ('"x" == bool "y"', "scalar", "== bool"),
    ('"x" + fill(0) "y"', "string", "+ fill(0)"),
    ('up == bool on(job) group_left(team) "y"', "instant", "on (job) group_left (team)"),
    ('up * "y"', "instant", "*"),
])
def test_metricsql_string_operands_keep_modifiers_and_shared_siblings(source, kind, operator):
    query = Q.parse(source, "metricsql")
    assert query.value_type() == kind
    edited = query.replace_at([1], Q.from_string("api"))
    assert edited.value_type() == kind
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert '"y"' in query.build() and '"api"' in edited.build()
    assert operator in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ParseError):
        Q.parse(source, "promql")
    with pytest.raises(ValueError, match="MetricsQL"):
        edited.build("promql")


def test_modified_concatenation_belongs_in_a_binding_outside_matcher_syntax():
    query = Q.parse('WITH(s="a" + on() "pi") up{job=~s}', "metricsql")
    edited = query.replace_at([0, 1], Q.from_string("bc"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="fragment"):
        query.replace_at([1, 1], query.at_path([0]))


def test_mixed_addition_keeps_the_grouped_string_after_vector_edits():
    query = Q.parse('WITH (s="a") up + (s+"c")', "metricsql")
    edited = query.replace_at([1, 0], Q.from_metric("down"))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert 'down + (s + "c")' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("name", ["on", "ignoring", "bool", "On", "BOOL"])
def test_mixed_addition_protects_edited_string_references(name):
    query = Q.parse(f'WITH ({name}="a", t={name}) up + t', "metricsql")
    edited = query.replace_at([2, 1], query.at_path([1]))
    assert edited.at_path([2, 0]).shares_node(query.at_path([2, 0]))
    assert f"up + ({name})" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_lexical_builtin_shadowing_rechecks_edited_arguments():
    query = Q.parse("WITH (abs(x)=abs(x)+1) abs(up)", "metricsql")
    changed = query.replace_at([1, 0], Q.from_metric("down"))
    assert changed.at_path([0]).shares_node(query.at_path([0]))
    assert "abs(down)" in changed.build()
    nested = query.replace_at([1, 0], query.at_path([1]))
    assert nested.at_path([0]).shares_node(query.at_path([0]))
    assert nested.at_path([1, 0]).shares_node(query.at_path([1]))
    assert "abs(abs(up))" in nested.build()
    assert Q.parse(nested.build(), "metricsql").build() == nested.build()
    later = Q.parse("WITH (abs(x)=abs(x)+1, g(t)=t) abs(up) + g(down)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        later.replace_at([2, 1, 0], later.at_path([2, 0]))


def test_modifier_capture_follows_the_substituted_label_and_caller():
    source = Q.parse("WITH (f(l)=sum by(l)(up),g(job,a)=a) g(zone,f(team))", "metricsql")
    edited = source.replace_at([2, 1, 0], Q.from_metric("instance"))
    for path in ([0], [1], [2, 0]):
        assert edited.at_path(path).shares_node(source.at_path(path))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="capture"):
        source.replace_at([2, 1, 0], Q.from_metric("job"))
    assert "f(team)" in source.build()


def test_scoped_builtin_spelling_survives_edits_and_rejects_exact_capture():
    query = Q.parse("WITH (abs=up) ABS(other)", "metricsql")
    changed = query.replace_at([1, 0], Q.from_metric("worker"))
    assert changed.at_path([0]).shares_node(query.at_path([0]))
    assert changed.build() == "WITH (abs = up) (ABS(worker))"
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="capture"):
        query.replace_at([1], Q.parse("abs(other)"))
    with pytest.raises(ValueError):
        query.at_path([1]).build("promql")
    assert query.build() == "WITH (abs = up) (ABS(other))"


@pytest.mark.parametrize("call", [
    "HISTOGRAM_COUNT(x)", "histogram_count(x)", "Histogram_Sum(x)", "INFO(x)",
    'HISTOGRAM_QUANTILES(x,"q",0.99)', 'histogram_quantiles(x,"q",0.99)',
])
def test_scoped_builtin_spelling_cannot_change_the_dialect(call):
    with pytest.raises(ParseError) as error:
        Q.parse(f"WITH (x=up) {call}", "metricsql")
    assert error.value.kind == "dialect"


def test_intervening_binding_requires_an_exact_call_name():
    original = Q.parse("WITH (a=ABS(up), abs(x)=down, f(y)=y) f(a) + abs(up)", "metricsql")
    edited = original.replace_at([0, 0], Q.from_metric("other"))
    assert "a = ABS(other)" in edited.build()
    assert original.at_path([3]).shares_node(edited.at_path([3]))
    with pytest.raises(ParseError, match="capture"):
        Q.parse("WITH (a=ABS(up), ABS(x)=down, f(y)=y) f(a) + ABS(up)", "metricsql")
    source = Q.parse("WITH (a=up, abs(x)=down, f(y)=y) f(a) + abs(up)", "metricsql")
    with pytest.raises(ValueError, match="capture"):
        source.replace_at([0], Q.parse("abs(up)"))
    assert source.replace_at([0], Q.parse("ceil(up)")).at_path([3]).shares_node(source.at_path([3]))


def test_string_with_argument_preserves_substitution_after_edit():
    source = Q.parse('WITH (f(s) = "a" + s) f("b")', "metricsql")
    arg = Q.reference("v", kind="string").with_(v="b")
    updated = source.replace_at([1, 0], arg)
    assert 'f(WITH (v = "b") v)' in updated.build()
    assert Q.parse(updated.build(), "metricsql").build() == updated.build()


def test_builder_copy_all_retains_literal_prefix_metadata_across_edits():
    join = (Q.from_metric("up") + Q.from_metric("down")).on("job")
    query = join.group_right_all(prefix="src_")
    assert len(query.children()) == 2
    edited = query.replace_at([0], Q.from_metric("other"))
    assert 'group_right (*) prefix "src_"' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_detached_name_only_alternatives_require_a_bound_symbol():
    source = 'WITH (m=up) {job="api" or __name__="m"}'
    query = Q.parse(source, "metricsql")
    filters = query.at_path([1, 1])
    with pytest.raises(ValueError, match="empty selector alternative"):
        filters.build("metricsql")
    with pytest.raises(ValueError, match="empty selector alternative"):
        query.replace_at([1], filters)
    assert filters.at_path([1]).build("metricsql") == "{}"
    filled = filters.replace_at([1], Q.parse('{zone="us"}', "metricsql"))
    assert filled.build("metricsql") == '{job="api" or zone="us"}'


def test_name_only_alternatives_use_the_edited_symbol():
    source = 'WITH (m=up{zone="us"}, n=down) {__name__="m" or job="api"}'
    query = Q.parse(source, "metricsql")
    rebound = query.replace_at([2, 0], Q.reference("n"))
    assert 'n{__name__="n" or job="api"}' in rebound.build()
    assert rebound.at_path([2, 1]).shares_node(query.at_path([2, 1]))
    filled = query.replace_at([2, 1, 0], Q.parse('{region="eu"}', "metricsql"))
    assert 'm{region="eu" or job="api"}' in filled.build()
    assert 'm{__name__="m" or job="api"}' in query.build()
    for text in (query.build(), rebound.build(), filled.build()):
        assert Q.parse(text, "metricsql").build() == text


@pytest.mark.parametrize(("source", "path", "sibling"), [
    ('sum("s",up) by(job) limit 2', [0, 0], [0, 1]),
    ('count_values("v","s")', [1], [0]),
    ('topk("s",up)', [0], [1]),
    ('quantiles("q",0.5,"s")', [2], [1]),
    ('quantiles("q","s",up)', [1], [2]),
])
def test_aggregate_string_series_edits_preserve_other_arguments(source, path, sibling):
    query = Q.parse(source, "metricsql")
    assert query.at_path(path).value_type() == "string"
    edited = query.replace_at(path, Q.from_string("new"))
    assert edited.at_path(sibling).shares_node(query.at_path(sibling))
    assert edited.build() == query.build().replace('"s"', '"new"')
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize(("source", "grouping"), [
    ("AVG by(job)(a, b, c,)", "by"),
    ("avg(a, b, c) without(job)", "without"),
])
def test_edit_middle_aggregate_input_preserves_grouping_and_siblings(source, grouping):
    original = Q.parse(source, "metricsql")
    left, middle, right = original.children()
    replacement = Q.from_metric("replacement")
    edited = original.replace_at([1], replacement, "metricsql")

    expected = left.avg(replacement, right)
    expected = expected.by("job") if grouping == "by" else expected.without("job")
    assert original.node_kind() == "aggregate"
    assert original.build() == f"avg {grouping} (job) (a, b, c)"
    assert original.at_path([1]).shares_node(middle)
    assert edited.at_path([0]).shares_node(left)
    assert edited.at_path([2]).shares_node(right)
    assert edited.build() == expected.build() == f"avg {grouping} (job) (a, replacement, c)"
    with pytest.raises(ParseError):
        Q.parse(original.build(), "promql")
    with pytest.raises(ValueError):
        edited.build("promql")


def test_vm_string_series_keep_aggregate_roles_and_arity():
    for source in ('count_values(1,"s")', 'topk(2,"s",up)', 'topk_avg(2,"s",3)',
                   'quantiles(1,0.5,"s")', 'outliers_iqr("s",up)'):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")
    with pytest.raises(ValueError):
        Q.from_string("s").sum()


@pytest.mark.parametrize("source", ['("s",up)', 'union("s",up)', '("s",("x","y"))'])
def test_mixed_series_list_edits_preserve_siblings(source):
    query = Q.parse("sum(" + source + ")", "metricsql")
    assert query.at_path([0]).value_type() == "instant"
    edited = query.replace_at([0, 0], Q.from_string("new"))
    assert edited.at_path([0, 1]).shares_node(query.at_path([0, 1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("source", ['("s","t") + 1', '-("s","t")', 'abs(("s","t"))'])
def test_string_list_keeps_tuple_metadata_in_series_positions(source):
    query = Q.parse(source, "metricsql")
    assert query.value_type() == "instant"
    assert query.at_path([0]).value_type() == "tuple"
    edited = query.replace_at([0, 0], Q.from_string("x"))
    assert edited.at_path([0, 1]).shares_node(query.at_path([0, 1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_singleton_tuple_cannot_change_a_union_into_string_concatenation():
    query = Q.parse('("s","t") + "v"', "metricsql")
    single = Q.from_tuple("x")
    for replacement in (single, single.with_(a=Q.from_metric("down")), Q.from_tuple(1)):
        with pytest.raises(ValueError, match="series union"):
            query.replace_at([0], replacement)
    edited = query.replace_at([0], Q.from_tuple("a", "b"))
    assert Q.parse(edited.build(), "metricsql").value_type() == query.value_type() == "instant"
    via_name = Q.parse('WITH(x=("s","t")) x + "v"', "metricsql")
    with pytest.raises(ValueError, match="series union"):
        via_name.replace_at([0], single)


def test_tuple_reference_checks_the_destination_binding():
    ref = Q.parse('WITH(x=("a","b")) x', "metricsql").at_path([1])
    query = Q.parse('("a","b") + "v"', "metricsql")
    single = Q.from_tuple("s")
    for value in (single, single.with_(y=1), Q.from_tuple(1)):
        scoped = query.with_(x=value)
        with pytest.raises(ValueError, match="series union"):
            scoped.replace_at([1, 0], ref)
    with pytest.raises(ValueError, match="declared type"):
        query.with_(x=Q.from_metric("up")).replace_at([1, 0], ref)
    scoped = query.with_(x=Q.from_tuple("c", "d"))
    edited = scoped.replace_at([1, 0], ref)
    assert edited.at_path([0]).shares_node(scoped.at_path([0]))
    assert Q.parse(edited.build(), "metricsql").value_type() == edited.value_type() == "instant"


def test_tuple_references_require_typed_parameters_and_real_union_arguments():
    ref = Q.parse('WITH(x=("a","b")) x', "metricsql").at_path([1])
    query = Q.parse('("a","b") + "v"', "metricsql")
    single = Q.from_tuple("s")
    original = Q.template_call("f", single).with_(f=Q.template("x", body=query))
    with pytest.raises(ValueError, match="typed WITH parameter"):
        original.replace_at([0, 0, 0], ref)
    definition = Q.parse('WITH(f(x)=x+"v") f(("a","b"))', "metricsql").at_path([0])
    for argument in (single, single.with_(y=1)):
        with pytest.raises(ValueError, match="series union"):
            Q.template_call("f", argument).with_(f=definition).build("metricsql")
    call = Q.template_call("f", Q.from_tuple("a", "b")).with_(f=definition)
    assert Q.parse(call.build("metricsql"), "metricsql").value_type() == "instant"


def test_singleton_tuple_remains_valid_for_scalar_comparisons_and_rollup_names():
    up = Q.from_metric("up")
    for original in (up.eq_any(1, 2), up.ne_all(1, 2)):
        changed = original.replace_at([1], Q.from_tuple(3))
        assert changed.at_path([0]).shares_node(up)
        assert "(3)" in changed.build("metricsql")
    rollup = Q.parse('aggr_over_time(("sum_over_time","max_over_time"),up[5m])', "metricsql")
    updated = rollup.replace_at([0], Q.from_tuple("min_over_time"))
    assert updated.at_path([1]).shares_node(rollup.at_path([1]))
    assert Q.parse(updated.build(), "metricsql").value_type() == "instant"


def test_vm_series_conversion_does_not_apply_to_names_or_labels():
    for source in ('aggr_over_time(("max_over_time",up),up[5m])',
                   'aggr_over_time(("bad","max_over_time"),"s")',
                   'label_set("s",("a","b"),"v")', 'rollup("s","bad")'):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")


def test_empty_series_list_is_not_a_rollup_name_list():
    assert Q.parse("()", "metricsql").build() == "()"
    with pytest.raises(ParseError, match="literal function names"):
        Q.parse("aggr_over_time((), up[5m])", "metricsql")
    q = Q.parse('aggr_over_time(("avg_over_time", "max_over_time"), up[5m])', "metricsql")
    with pytest.raises(ValueError, match="type"):
        q.replace_at([0], Q.parse("()", "metricsql"))


def test_alias_grouping_is_checked_without_preserving_renderer_parentheses():
    for source in (
        "WITH (keys=((job),zone), f(x)=sum by(x)(up)) f(keys)",
        "WITH (x=(())) sum by(x)(up)",
    ):
        with pytest.raises(ParseError):
            Q.parse(source, "metricsql")
    for arg in ("-up", "abs(-up)", "(up)[1m]", "((up))[1m]", "(up)[5m:]", "(up,down)[1m:]"):
        text = Q.parse(f"WITH (f(x)=x) f({arg})", "metricsql").build()
        for _ in range(4):
            assert Q.parse(text, "metricsql").build() == text


def test_edited_label_lists_revalidate_forwarding_and_share_the_definition():
    query = Q.parse(
        "WITH (f(x)=sum by(x)(up),g(y)=f(y)) g((job,zone))", "metricsql"
    )
    edited = query.replace_at([2, 0], Q.parse("(service,zone)", "metricsql"))
    assert all(edited.at_path([i]).shares_node(query.at_path([i])) for i in (0, 1))
    assert "by (x)" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    for bad in ('up{job="api"}', 'abs(up)', '(job,abs(up))'):
        with pytest.raises(ValueError, match="WITH modifier"):
            query.replace_at([2, 0], Q.parse(bad, "metricsql"))


def test_mixed_calls_validate_every_symbolic_label_list_on_edit():
    query = Q.parse('WITH(f(x,k)=x + on(k) x) f("s",job)+f(up,(job,zone))', "metricsql")
    edited = query.replace_at([1, 1, 1, 1], Q.from_metric("region"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert edited.at_path([1, 1, 1, 0]).shares_node(query.at_path([1, 1, 1, 0]))
    assert "(job, region)" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="WITH modifier"):
        edited.replace_at([1, 0, 1], Q.parse("abs(up)"))
    with pytest.raises(ValueError, match="WITH modifier"):
        edited.replace_at([1, 1, 1, 0], Q.parse('up{job="api"}'))


def test_rebuilt_join_retains_the_label_parameter_and_checks_its_scope():
    query = Q.parse("WITH (f(x)=up + on(x) down) f(job)", "metricsql")
    edited = query.replace_at([0, 0, 1], Q.from_metric("other"))
    assert "on (x) other" in edited.build()
    with pytest.raises(ValueError):
        edited.at_path([0, 0]).build()
    with pytest.raises(ValueError, match="WITH modifier"):
        edited.replace_at([1, 0], Q.parse("abs(up)", "metricsql"))


def test_series_list_arguments_share_untouched_items_and_definition():
    query = Q.parse("WITH (twice(x)=x+x) twice((up,down))", "metricsql")
    values = query.at_path([1, 0])
    assert values.value_type() == "instant"
    assert len(values.children()) == 2
    edited = query.replace_at([1, 0, 0], Q.from_metric("other"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0, 1]).shares_node(values.at_path([1]))
    assert "twice((other, down))" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_explicit_bound_name_shares_the_metric_and_preserves_filter_edits():
    empty = Q.parse("WITH (m=up) m{}", "metricsql")
    changed = empty.replace_at([1, 1], Q.parse('{job="api"}', "metricsql"))
    assert 'm{job="api"}' in changed.build()
    assert empty.at_path([1, 0]).shares_node(changed.at_path([1, 0]))
    source = 'WITH (m=up) {__name__="m"} + {job="api",__name__="m"}'
    query = Q.parse(source, "metricsql")
    assert query.at_path([1, 0]).shares_node(query.at_path([1, 1, 0]))
    edited = query.replace_at([1, 1, 1], Q.parse('{job="db"}', "metricsql"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert 'm{job="db"}' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError):
        query.replace_at([0], Q.parse("abs(up)", "metricsql"))


def test_subquery_bound_intervals_are_children_in_source_order():
    query = Q.parse("WITH (w=5m,s=30s) rate(up[w:s])", "metricsql")
    edited = query.replace_at([2, 0, 2], query.at_path([2, 0, 1]))
    assert "up[w:w]" in edited.build()
    assert "up[w:s]" in query.build()
    assert edited.at_path([2, 0, 0]).shares_node(query.at_path([2, 0, 0]))
    assert edited.at_path([2, 0, 1]).shares_node(edited.at_path([2, 0, 2]))
    with pytest.raises(ValueError, match="duration"):
        query.replace_at([2, 0, 2], Q.from_scalar(10))
    mixed = Q.parse("WITH (w=1m) up[5m:w]", "metricsql")
    assert mixed.at_path([1, 1]).node_kind() == "template"


def test_with_windows_and_offsets_reuse_the_reference_and_revalidate_replacements():
    query = Q.parse("WITH (w=5m) w + m[w] offset w", "metricsql")
    reference = query.at_path([1, 0])
    assert reference.shares_node(query.at_path([1, 1, 0, 1]))
    assert reference.shares_node(query.at_path([1, 1, 1]))
    edited = query.replace_at([0], Q.parse("2i", "metricsql"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert "w = 2i" in edited.build()
    with pytest.raises(ValueError, match="duration"):
        query.replace_at([0], Q.parse("1 + 2", "metricsql"))
    call = Q.parse("WITH (f(w)=m[w], g(x)=f(x)) g(5m)", "metricsql")
    with pytest.raises(ValueError, match="duration"):
        call.replace_at([2, 0], Q.parse("now()", "metricsql"))


def test_with_numeric_window_keeps_its_original_decimal_seconds():
    query = Q.parse("WITH (w=010) w + rate(up[w] offset w)", "metricsql")
    assert query.at_path([0]).node_kind() == "number"
    assert "w = 010" in query.build()
    graph = json.loads(query.to_debug_json())
    assert [n["value"] for n in graph["nodes"] if n["kind"] == "number"] == [8]
    edited = query.replace_at([0], Q.from_scalar(8))
    assert "w = 8" in edited.build()
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(query.build(), "metricsql").build() == query.build()


def test_step_duration_literals_preserve_units_and_share_the_unchanged_body():
    query = Q.parse("WITH (w=2.5i) w + 1m", "metricsql")
    assert query.at_path([0]).node_kind() == "duration"
    edited = query.replace_at([0], Q.parse("5ms", "metricsql"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert "2.5i" in query.build()
    assert "5ms" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_aggregate_template_calls_keep_the_definition_after_an_edit():
    query = Q.parse("WITH (sum(a,b)=a+b) SUM(c,d)", "metricsql")
    edited = query.replace_at([1, 0], Q.from_metric("up"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert r"\sum(up, d)" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_aggregate_limit_preserves_exact_digits_across_with_edits():
    query = Q.parse("WITH (m=up) sum(m) limit 9007199254740993", "metricsql")
    replacement = Q.parse("WITH (m=up) avg(m)", "metricsql").at_path([1])
    edited = query.replace_at([1, 0], replacement)
    assert query.at_path([0]).shares_node(edited.at_path([0]))
    assert "avg (m) limit 9007199254740993" in edited.build()
    assert "sum (m) limit 9007199254740993" in query.build()
    with pytest.raises(ValueError, match="aggregation"):
        query.replace_at([1, 0], Q.from_metric("down"))


def test_with_names_are_decoded_before_lookup_and_escaped_after_edits():
    source = r"WITH (m\x2dname=up) m\-name + m\x2dname"
    query = Q.parse(source, "metricsql")
    assert query.at_path([1, 0]).shares_node(query.at_path([1, 1]))
    edited = query.replace_at([0], Q.from_metric("down"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert edited.build().count(r"m\-name") == 3
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="duplicate WITH"):
        Q.parse(r"WITH (x=1,\x78=2) x", "metricsql")


def test_edited_string_concatenation_groups_escaped_fragments():
    query = Q.parse(r'WITH (x\-y="a", s="b") "p" + s', "metricsql")
    value = Q.parse(r'WITH (x\-y="a") x\-y', "metricsql").at_path([1])
    edited = query.replace_at([2, 1], value)
    assert edited.build().endswith(r'"p" + (x\-y)')
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_parsed_modifier_labels_preserve_repetitions_through_edits(mode):
    source = Q.parse("sum by(job,job)(up) + on(job,job) group_left(team,team) quota", mode)
    edited = source.replace_at([0, 0], Q.from_metric("other"))
    assert edited.build() == "(sum by (job, job) (other) + on (job, job) group_left (team, team) quota)"
    assert edited.at_path([1]).shares_node(source.at_path([1]))
    assert Q.parse(edited.build(), mode).build() == edited.build()
    assert source.at_path([0, 0]).build() == "up"


def test_repeated_modifiers_keep_builder_and_dialect_constraints():
    labels = Q.parse(r"sum by(foo\-bar,foo\x2dbar)(up)", "metricsql")
    assert labels.build() == 'sum by ("foo-bar", "foo-bar") (up)'
    source = "up + on(job,job) group_left(job) quota"
    vm = Q.parse(source, "metricsql").replace_at([1], Q.from_metric("other"))
    assert vm.build() == "(up + on (job, job) group_left (job) other)"
    with pytest.raises(ValueError):
        vm.build("promql")
    with pytest.raises(ParseError):
        Q.parse(source)
    up, quota = Q.from_metric("up"), Q.from_metric("quota")
    with pytest.raises(ValueError, match="duplicate"):
        up.sum().by("job", "job")
    with pytest.raises(ValueError, match="duplicate"):
        (up + quota).on("job", "job")
    with pytest.raises(ValueError, match="overlap"):
        (up + quota).on("job").group_left("job")


def test_moved_string_fragments_require_unescaped_names():
    query = Q.parse(r'WITH (x\-y="a", s="c") up{job=s}', "metricsql")
    value = Q.parse(r'WITH (x\-y="a") x\-y', "metricsql").at_path([1])
    with pytest.raises(ValueError, match="unescaped WITH name"):
        query.replace_at([2, 1], value).build()


def test_empty_scope_and_zero_argument_references_remain_editable():
    empty = Q.parse("WITH () up", "metricsql")
    assert len(empty.children()) == 1
    assert empty.replace_at([0], Q.from_metric("down")).build() == "WITH () (down)"
    query = Q.parse("WITH (m=up, scale()=m + m()) scale + scale()", "metricsql")
    definition, body = query.at_path([1]), query.at_path([2])
    assert definition.at_path([0, 0]).shares_node(definition.at_path([0, 1]))
    edited = query.replace_at([1, 0], Q.from_metric("worker"))
    assert edited.at_path([2]).shares_node(body)
    assert "scale() = worker" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_zero_argument_filter_checks_edited_definition_body():
    query = Q.parse('WITH (tags()={job="api"}) up{tags}', "metricsql")
    edited = query.replace_at([0, 0], Q.parse('{job="db"}', "metricsql"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert 'tags() = {job="db"}' in edited.build()
    with pytest.raises(ValueError, match="WITH filter"):
        query.replace_at([0, 0], Q.from_metric("up"))


def test_byte_string_prefix_edits_share_join_operands():
    source = Q.parse(r'a + on() group_left(*) prefix "\xff" b', "metricsql")
    assert source.at_path([2]).build() == r'"\xff"'
    changed = source.replace_at([2], Q.parse(r'"\xfe"'))
    assert changed.at_path([2]).build() == r'"\xfe"'
    for index in (0, 1):
        assert changed.at_path([index]).shares_node(source.at_path([index]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


def test_regex_return_values_keep_caller_and_definition_scopes_separate():
    query = Q.parse('WITH (p="[",f(x)=p+x,s=WITH(p="a]") f(p)) up{job=~s}', "metricsql")
    changed = query.replace_at([2, 0], Q.from_string("b]"))
    for path in ([0], [1], [2, 1], [3]):
        assert changed.at_path(path).shares_node(query.at_path(path))
    text = changed.build()
    assert 'p = "b]"' in text and 'p = "a]"' in query.build()
    assert Q.parse(text, "metricsql").build() == text
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([2, 0], Q.from_string("a"))


def test_regex_return_values_recheck_each_call_after_edits():
    query = Q.parse(
        'WITH (wrap(t)="^"+t+"$", g(y)=up{job=~y}) g(wrap("api"))+g(wrap("db"))',
        "metricsql",
    )
    changed = query.replace_at([2, 1, 0, 0], Q.from_string("worker"))
    for path in ([0], [1], [2, 0]):
        assert changed.at_path(path).shares_node(query.at_path(path))
    assert 'wrap("worker")' in changed.build()
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([2, 1, 0, 0], Q.from_string("["))


def test_vm_regex_fragments_are_decoded_together_after_edits():
    source = r'WITH (f(a,b)=up{job=~a+b}) f("\xc3","\xa9")'
    query = Q.parse(source, "metricsql")
    edited = query.replace_at([1, 1], Q.parse(r'"\xaa"'))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert edited.build().endswith(r'(f("\xc3", "\xaa"))')
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="UTF-8"):
        query.replace_at([1, 1], Q.from_string("x"))
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([1, 1], Q.parse(r'"\xa9["'))
    with pytest.raises(ParseError) as error:
        Q.parse(source, "metricsql", max_work=100)
    assert error.value.kind == "limit"
    assert query.build().endswith(r'(f("\xc3", "\xa9"))')


def test_vm_regex_fragments_stay_editable_in_aliases_and_metric_names():
    for matcher in ("job=~", "__name__="):
        source = r'WITH (s="\xc3",t="\xa9") {' + matcher + 's+t}'
        original = Q.parse(source, "metricsql")
        updated = original.replace_at([1], Q.parse(r'"\xaa"'))
        assert updated.at_path([2]).shares_node(original.at_path([2]))
        assert Q.parse(updated.build(), "metricsql").build() == updated.build()
    direct = Q.parse(r'up{job=~"\xc3"+"\xa9"}', "metricsql")
    assert direct.at_path([1, 0]).build() == r'"\xc3"'
    with pytest.raises(ValueError, match="UTF-8"):
        direct.replace_at([1, 0], Q.from_string("a"))


def test_byte_string_argument_does_not_capture_shadowed_builtin():
    query = Q.parse(r'WITH (abs(x)=abs(x)+1, f(s)="a"+s) f("\xff")', "metricsql")
    assert Q.parse(query.build(), "metricsql").build() == query.build()
    regex = Q.parse('WITH (s="api") up{job=~s}', "metricsql")
    with pytest.raises(ValueError):
        regex.replace_at([0], Q.parse(r'"\xff"'))


def test_join_prefix_edits_preserve_matching_and_both_operands():
    query = Q.parse('WITH (p="src") up + on(job) group_left(*) prefix p+"_" down', "metricsql")
    edited = query.replace_at([1, 2, 1], Q.from_string("."))
    for i in (0, 1):
        assert edited.at_path([1, i]).shares_node(query.at_path([1, i]))
    assert 'group_left (*) prefix p + "."' in edited.build()
    rhs = edited.replace_at([1, 1], Q.from_metric("other"))
    assert rhs.at_path([1, 2]).shares_node(edited.at_path([1, 2]))
    assert Q.parse(rhs.build(), "metricsql").build() == rhs.build()
    with pytest.raises(ValueError):
        query.replace_at([1, 2], Q.reference("missing", kind="string"))


def test_join_prefix_ending_in_a_symbol_survives_grouped_rhs_edit():
    query = Q.parse('WITH (s="b") a + on() group_left(job) prefix "a"+s up', "metricsql")
    edited = query.replace_at([1, 1], Q.parse("up + down", "metricsql"))
    assert edited.at_path([1, 2]).shares_node(query.at_path([1, 2]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_with_direct_subquery_rebuild_preserves_target_and_step():
    query = Q.parse('WITH (m=up[5m:15s]) m{job="api"}', "metricsql")
    edited = query.replace_at([0, 0], Q.from_metric("down"))
    assert edited.at_path([1]).shares_node(query.at_path([1]))
    assert "down[5m:15s]" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    assert Q.parse("up[5m:15s]", "metricsql").build() == "(up)[5m:15s]"


def test_with_window_argument_keeps_the_definition_shared_on_edit():
    source = 'WITH (pick(m)=m{job="api"}[5m]) pick(up[10m] offset 3s)'
    query = Q.parse(source, "metricsql")
    edited = query.replace_at([1, 0], Q.parse("down[30m]", "metricsql"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert "pick(down[30m])" in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    with pytest.raises(ValueError, match="WITH metric"):
        query.replace_at([1, 0], Q.parse("abs(up)[30m]", "metricsql"))


def test_forwarded_filter_parameter_checks_the_outer_call_on_edit():
    query = Q.parse(
        'WITH (pick(m,s)=m{s}, wrap(x,y)=pick(x,y)) wrap(up,{job="api"})',
        "metricsql",
    )
    edited = query.replace_at([2, 1], Q.parse('{job="worker"}', "metricsql"))
    assert all(edited.at_path([i]).shares_node(query.at_path([i])) for i in (0, 1))
    assert 'wrap(up, {job="worker"})' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    for value in ("down", '{job="api" or job="db"}', 'abs(up)'):
        with pytest.raises(ValueError, match="WITH filter"):
            query.replace_at([2, 1], Q.parse(value, "metricsql"))
    with pytest.raises(ValueError, match="WITH metric"):
        query.replace_at([2, 0], Q.parse("abs(up)", "metricsql"))


def test_forwarded_metric_allows_only_one_rollup_layer():
    query = Q.parse('WITH (f(m)=m{job="api"}, g(x)=f(x offset 1m)) g(up)', "metricsql")
    for value in ("down offset 5m", "down @ 100"):
        with pytest.raises(ValueError, match="WITH metric"):
            query.replace_at([2, 0], Q.parse(value, "metricsql"))


def test_filter_and_metric_constraints_accumulate_for_a_shared_parameter():
    query = Q.parse('WITH (both(x)=x{job="api"} + up{x}) both({zone="us"})', "metricsql")
    for value in ("down", "{}"):
        with pytest.raises(ValueError, match="WITH (filter|metric)"):
            query.replace_at([1, 0], Q.parse(value, "metricsql"))


def test_filtered_parameters_recheck_every_call_after_an_edit():
    query = Q.parse('WITH (pick(m)=m{job="api"}) pick(up) + pick(down)', "metricsql")
    edited = query.replace_at([1, 1, 0], Q.parse('other{zone="eu"}', "metricsql"))
    assert edited.at_path([0]).shares_node(query.at_path([0]))
    assert edited.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert 'pick(down)' in query.build() and 'pick(other{zone="eu"})' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()

    for invalid in ('abs(up)', '{}'):
        with pytest.raises(ValueError, match="WITH metric"):
            query.replace_at([1, 1, 0], Q.parse(invalid, "metricsql"))
    branched = query.replace_at([1, 0, 0], Q.parse('up{x="a" or x="b"}', "metricsql"))
    with pytest.raises(ValueError, match="both contain or"):
        branched.replace_at([0, 0, 1], Q.parse('{y="c" or y="d"}', "metricsql"))


def test_parameter_requirements_follow_the_edited_definition():
    identity = Q.parse("WITH (pick(m)=m) pick(abs(up))", "metricsql")
    filtered = Q.parse('WITH (pick(m)=m{job="api"}) pick(up)', "metricsql")
    with pytest.raises(ValueError, match="WITH metric"):
        identity.replace_at([0, 0], filtered.at_path([0, 0]))
    relaxed = filtered.replace_at([0, 0], identity.at_path([0, 0]))
    assert relaxed.replace_at([1, 0], Q.parse("abs(up)", "metricsql")).build() == identity.build()


def test_bound_metric_edits_keep_the_binding_and_local_filters_independent():
    query = Q.parse('WITH (m=up) m{job="api"} + m{job="db"}', "metricsql")
    body = query.at_path([1])
    symbol = body.at_path([0, 0])
    assert symbol.shares_node(body.at_path([1, 0]))
    changed = query.replace_at([0], Q.from_metric("down"))
    assert changed.at_path([1]).shares_node(body)
    assert 'm = down' in changed.build() and 'm = up' in query.build()
    edited = query.replace_at([1, 0, 1], Q.parse('{zone="eu"}', "metricsql"))
    assert edited.at_path([1, 0, 0]).shares_node(symbol)
    assert edited.at_path([1, 1]).shares_node(body.at_path([1]))
    assert 'm{zone="eu"}' in edited.build() and 'm{job="db"}' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    assert query.analyze()["complexity"]["matcher_count"] == 2


@pytest.mark.parametrize("name", ["NaN", "nan", "Inf", "iNF", "oN"])
def test_bound_metric_rejects_reserved_reference_names_on_edit(name):
    query = Q.parse('WITH (m=up) m{job="api"}', "metricsql")
    nested = query.with_(**{name: Q.from_metric("down")})
    with pytest.raises(ValueError, match="metric reference"):
        nested.replace_at([1, 1, 0], Q.reference(name))
    assert nested.at_path([1]).shares_node(query)


def test_bound_metric_revalidates_both_children_and_destination_scope():
    query = Q.parse('WITH (m=up) m{job="api" or job="db"}', "metricsql")
    for value in ('{}', 'abs(up)', 'down{x="y" or x="z"}'):
        with pytest.raises(ValueError, match="WITH metric"):
            query.replace_at([0], Q.parse(value, "metricsql"))
    with pytest.raises(ValueError, match="metric reference"):
        query.replace_at([1, 0], Q.from_metric("other"))
    for value in ('down', '{__name__="down"}', '{job="api" or __name__="other"}'):
        with pytest.raises(ValueError, match="unnamed"):
            query.replace_at([1, 1], Q.parse(value, "metricsql"))
    for destination in ("WITH (m=abs(up)) up", "WITH (n=up) up"):
        with pytest.raises(ValueError, match="WITH metric"):
            Q.parse(destination, "metricsql").replace_at([1], query.at_path([1]))
    rebound = Q.parse("WITH (m=down) up", "metricsql").replace_at([1], query.at_path([1]))
    assert rebound.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(rebound.build(), "metricsql").build() == rebound.build()
    nested = query.with_(inf_count=Q.from_metric("down"))
    retargeted = nested.replace_at([1, 1, 0], Q.reference("inf_count"))
    assert 'inf_count{job="api"' in retargeted.build()
    assert Q.parse(retargeted.build(), "metricsql").build() == retargeted.build()
    scoped = Q.parse('WITH (a=abs(up),m=up) m{job="api"}', "metricsql")
    with pytest.raises(ValueError, match="capture"):
        scoped.replace_at([1], Q.from_metric("a"))


def test_conditional_metric_propagation_rechecks_each_filter_argument():
    source = 'WITH (f(m,x)={x or __name__="m"},g(y,z)=f(y,z)) g(up{a="a" or a="b"},{__name__!="down"})'
    query = Q.parse(source, "metricsql")
    with pytest.raises(ValueError, match="cannot both contain or"):
        query.replace_at([2, 1], Q.parse('{job="api"}'))
    mixed = Q.parse('WITH (m=up,f={job="api"}) {__name__="m" or __name__="n" or f}', "metricsql")
    with pytest.raises(ValueError, match="capture"):
        mixed.replace_at([2, 1], mixed.at_path([2, 2]))


def test_shared_name_filters_defer_propagation_until_after_substitution():
    source = 'WITH (f={job="api"}) {f or __name__="up"}'
    query = Q.parse(source, "metricsql")
    regex = Q.parse('{__name__=~"http_.*"}', "metricsql")
    changed = query.replace_at([0], regex)
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert '{f or __name__="up"}' in changed.build()
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="WITH filter"):
        changed.replace_at([0], Q.parse('{__name__="down"}', "metricsql"))


def test_edit_shared_filter_list_or_replace_one_use():
    query = Q.parse('WITH (prod={env="prod"}, test={env="test"}) up{prod} + down{prod}', "metricsql")
    body = query.at_path([2])
    assert body.at_path([0, 1]).shares_node(body.at_path([1, 1]))
    changed = query.replace_at([0], Q.parse('{env="staging"}', "metricsql"))
    assert changed.at_path([2]).shares_node(body)
    assert 'env="prod"' in query.build() and 'env="staging"' in changed.build()
    other = Q.parse('WITH (test={env="test"}) up{test}', "metricsql")
    single = query.replace_at([2, 0, 1], other.at_path([1, 1]))
    assert single.at_path([2, 1]).shares_node(body.at_path([1]))
    assert '",test}' in single.build() and '",prod}' in single.build()
    assert Q.parse(single.build(), "metricsql").build() == single.build()
    assert query.analyze()["complexity"]["matcher_count"] == 2


def test_filter_reference_rechecks_its_destination_and_metric():
    query = Q.parse('WITH (f={job="api"}) up{f}', "metricsql")
    for value in ('down', '{env="a" or env="b"}', '{__name__="up"}', 'rate(up[5m])'):
        with pytest.raises(ValueError, match="WITH filter"):
            query.replace_at([0], Q.parse(value, "metricsql"))
    with pytest.raises(ValueError, match="filter reference"):
        query.replace_at([1, 1], Q.from_metric("other"))
    with pytest.raises(ValueError, match="capture"):
        query.replace_at([1, 0], Q.from_metric("f"))
    other = Q.parse("WITH (f=down) up", "metricsql")
    with pytest.raises(ValueError, match="WITH filter"):
        other.replace_at([1], query.at_path([1]))
    rebound = Q.parse('WITH (f={job="worker"}) up', "metricsql")
    moved = rebound.replace_at([1], query.at_path([1]))
    assert moved.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(moved.build(), "metricsql").build() == moved.build()


@pytest.mark.parametrize(("selector", "sibling"), [
    ('{f or zone="us"}', 1), ('{zone="us" or f}', 0),
])
def test_filter_list_rejects_metric_capture_from_another_branch(selector, sibling):
    query = Q.parse('WITH (f={job="api"}) ' + selector, "metricsql")
    for metric in (Q.from_metric("f"), Q.parse('{__name__="f"}', "metricsql")):
        with pytest.raises(ValueError, match="capture"):
            query.replace_at([1, sibling], metric)
    changed = query.replace_at([1, sibling], Q.from_metric("up"))
    assert changed.at_path([1, 1 - sibling]).shares_node(query.at_path([1, 1 - sibling]))


def test_edit_one_bound_matcher_or_the_shared_value():
    query = Q.parse('WITH (s = "api") up{job=s, service!=s}', "metricsql")
    assert query.at_path([1, 1]).shares_node(query.at_path([1, 0, 1]))
    changed = query.replace_at([0], Q.from_string('a"} or down{job="b'))
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    assert changed.build().count(r'\"') == 2
    single = query.replace_at([1, 1], Q.from_string("worker"))
    assert single.at_path([1, 0]).shares_node(query.at_path([1, 0]))
    assert 'job=s,service!="worker"' in single.build()
    assert 'job=s,service!=s' in query.build()


def test_edit_one_matcher_fragment_keeps_the_other_terms_shared():
    query = Q.parse('WITH (s="api") up{job=s+"-v1",env!="dev-"+s}', "metricsql")
    changed = query.replace_at([1, 0, 1, 1], Q.from_string('-v2"} or down{job="x'))
    assert changed.at_path([1, 1]).shares_node(query.at_path([1, 1]))
    assert changed.at_path([1, 0, 1, 0]).shares_node(query.at_path([1, 1, 1]))
    assert 'job=s + "-v1"' in query.build()
    assert changed.build().count(r'\"') == 2
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="matcher value"):
        query.replace_at([1, 1, 0], Q.from_string("prod").parenthesize())


def test_concatenated_regex_rechecks_edits_and_destination_bindings():
    query = Q.parse('WITH (s="api") up{job!~"("+s+")"}', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([0], Q.from_string("["))
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([1, 1, 1], Q.from_string(""))
    other = Q.parse('WITH (s="[") down', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        other.replace_at([1], query.at_path([1]))
    changed = query.replace_at([0], Q.from_string("api|worker"))
    assert changed.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


def test_regex_binding_validation_survives_edits_and_rebinding():
    query = Q.parse('WITH (rx = "a.*") up{job=~rx}', "metricsql")
    for path in ([0], [1, 1]):
        with pytest.raises(ValueError, match="regex"):
            query.replace_at(path, Q.from_string("["))
    other = Q.parse('WITH (rx = "[") down', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        other.replace_at([1], query.at_path([1]))
    valid = query.replace_at([0], Q.from_string("api|worker"))
    assert valid.at_path([1]).shares_node(query.at_path([1]))
    assert Q.parse(valid.build(), "metricsql").build() == valid.build()


def test_grouped_string_validation_is_scoped_and_keeps_label_checks():
    left = Q.parse('WITH (s="api") up{job=s}', "metricsql")
    right = Q.parse('WITH (t=("db")) label_set(down,"team",t)', "metricsql")
    for combined in (left + right, right + left):
        assert Q.parse(combined.build(), "metricsql").build() == combined.build()
    with pytest.raises(ParseError, match="label name"):
        Q.parse('label_set(up, (""), "value")', "metricsql")
    with pytest.raises(ParseError, match="label name"):
        Q.parse('WITH (s="api") label_set(up{job=s}, (""), "v")', "metricsql")
    valid = Q.parse(
        'WITH (s="api") label_set(up{job=s},"team","a" + WITH (b="b") b)', "metricsql"
    )
    assert Q.parse(valid.build(), "metricsql").build() == valid.build()


def test_only_the_substituted_string_must_be_ungrouped():
    query = Q.parse('WITH (f(a,b)=up{job=a}) f("api",("unused"))', "metricsql")
    unused = query.at_path([1, 1])
    changed = query.replace_at([1, 0], Q.from_string("db"))
    assert changed.at_path([1, 1]).shares_node(unused)
    assert changed.at_path([0]).shares_node(query.at_path([0]))
    assert 'f("db", ("unused"))' in changed.build()
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()
    with pytest.raises(ValueError, match="grouped strings"):
        query.replace_at([1, 0], unused)
    assert 'f("api", ("unused"))' in query.build()


@pytest.mark.parametrize(
    "body,index",
    [('label_set(up,"team","v")', 1), ('quantiles("team",0.5,up)', 0),
     ('count_values("team",up)', 0)],
)
def test_grouped_label_edits_are_validated_like_parsed_literals(body, index):
    source = Q.parse(f'WITH (s=("")) {body}', "metricsql")
    with pytest.raises(ValueError, match="label"):
        source.replace_at([1, index], source.at_path([0]))


def test_modifier_names_stay_references_in_strings_after_edit():
    source = Q.parse('WITH (fill(x)=x,a=fill("b"),s="a"+"c") up{job=s}', "metricsql")
    edited = source.replace_at([2, 1], source.at_path([1]))
    assert edited.at_path([2, 1]).shares_node(source.at_path([1]))
    assert r'"a" + \fill("b")' in edited.build()
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()
    grouped = Q.parse('WITH (fill(x)=x,a=(fill("b")),s="a"+"c") up{job=s}', "metricsql")
    with pytest.raises(ValueError, match="grouped strings"):
        grouped.replace_at([2, 1], grouped.at_path([1]))
    for text in (r'WITH (fill="s") up or \fill',
                 r'WITH (prefix="s") "a" + on() group_left() \prefix'):
        original = Q.parse(text, "metricsql")
        updated = original.replace_at([0], Q.from_string("worker"))
        assert updated.at_path([1]).shares_node(original.at_path([1]))
        assert Q.parse(updated.build(), "metricsql").build() == updated.build()


def test_shared_string_forwarder_rechecks_its_local_requirements():
    source = Q.parse(
        'WITH (z=up) (WITH (f(a)=up{job=a},s="ok") WITH (g(x)=f(x)) g(s)) + '
        '(WITH (f(a)=up,s=("ok")) WITH (g(x)=f(x)) g(s))',
        "metricsql",
    )
    forwarder = source.at_path([1, 0, 2])
    changed = source.replace_at([1, 1, 2], forwarder)
    assert changed.at_path([1, 1, 2]).shares_node(forwarder)
    assert Q.parse(changed.build(), "metricsql").build() == changed.build()


def test_string_with_at_end_keeps_its_scope_when_an_operand_is_appended():
    query = Q.parse('WITH (s="a"+WITH(t="pi") t) up{job=s}', "metricsql")
    fragment = query.at_path([0])
    extended = fragment + Q.from_string("!")
    assert extended.at_path([0]).shares_node(fragment)
    text = extended.build()
    assert text == '("a" + WITH (t = "pi") t) + "!"'
    assert Q.parse(text, "metricsql").build() == text
    with pytest.raises(ValueError, match="grouped strings"):
        query.replace_at([0], extended)


def test_mixed_matchers_keep_validation_and_unique_diagnostics():
    query = Q.parse('WITH (s = "api") up{zone="a",job=s,env=~"prod"}', "metricsql")
    with pytest.raises(ValueError, match="regex"):
        query.replace_at([1, 1], Q.from_string("["))
    report = (query + query).analyze()
    assert report["complexity"]["matcher_count"] == 3
    assert sorted(report["metrics"]["label_names"]) == ["env", "job", "zone"]
    assert any("regex" in item for item in report["performance"]["potential_issues"])
    pattern = Q.parse('WITH (rx="api.*") up{job=~rx}', "metricsql").analyze()
    assert pattern["complexity"]["matcher_count"] == 1
    assert pattern["metrics"]["label_names"] == ["job"]
    assert any("regex" in item for item in pattern["performance"]["potential_issues"])


@pytest.mark.parametrize(("selector", "path"), [
    ('{job=s,__name__="up"}', [1]),
    ('{job=s,__name__=~"u.*"}', [1]),
    ('{job=s,"up"}', [1]),
    ('{job=s or __name__="up"}', [1, 0]),
])
def test_bound_metric_name_edits_validate_references_and_literals(selector, path):
    query = Q.parse('WITH (s="api") ' + selector, "metricsql")
    reference = query.at_path(path + [0, 1])
    bound = query.replace_at(path + [1], reference)
    assert bound.at_path(path + [1]).shares_node(reference)
    assert Q.parse(bound.build(), "metricsql").build() == bound.build()
    with pytest.raises(ValueError, match="unbound"):
        query.replace_at(path + [1], Q.reference("missing", kind="string"))
    edited = query.replace_at(path + [1], Q.from_string("down"))
    assert edited.at_path(path + [0]).shares_node(query.at_path(path + [0]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_exact_name_edits_recheck_the_whole_branch_in_source_order():
    for selector in ('up{job=s,__name__="up"}', '{__name__="up",job=s,__name__="up"}',
                     '{job=s,__name__="up",__name__="up"}'):
        query = Q.parse('WITH (s="api") ' + selector, "metricsql")
        for replacement in ("down", ""):
            with pytest.raises(ValueError, match="conflicting exact metric names"):
                query.replace_at([1, 1], Q.from_string(replacement))
        assert Q.parse(query.build(), "metricsql").build() == query.build()
    query = Q.parse('WITH (s="api") {job=s,__name__="",__name__="up"}', "metricsql")
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        query.replace_at([1, 0, 1], Q.from_string("down"))
    with pytest.raises(ValueError, match="conflicting exact metric names"):
        query.replace_at([1, 0, 0, 0], Q.from_metric("up"))
    left = Q.parse('WITH (s="api") {job=s,__name__="up" or job=s,__name__="down"}', "metricsql")
    edited = left.replace_at([1, 0, 1], Q.from_string("other"))
    assert edited.at_path([1, 1]).shares_node(left.at_path([1, 1]))
    assert Q.parse(edited.build(), "metricsql").build() == edited.build()


def test_nested_with_calls_keep_a_single_definition():
    depth = 16
    source = "WITH (dup(x) = x + x) " + "dup(" * depth + "up" + ")" * depth
    original = Q.parse(source, "metricsql")
    assert original.analyze()["complexity"]["node_count"] <= depth + 6
    edited = original.replace_at([1] + [0] * depth, Q.from_metric("down"))
    assert original.at_path([0]).shares_node(edited.at_path([0]))
    assert edited.build().count("dup(") == depth + 1


def test_call_argument_reference_is_checked_in_its_destination_scope():
    original = Q.parse("WITH (a = down, f(x) = x + up) f(1) + f(2)", "metricsql")
    foreign = Q.parse("WITH (a = 1, f(x) = x + up) f(a)", "metricsql")
    for target in (original, original.replace_at([0], Q.from_metric("other"))):
        with pytest.raises(ValueError, match="wrong declared type"):
            target.replace_at([2, 0], foreign.at_path([2]))
    compatible = Q.parse("WITH (a = 3, f(x) = x + up) f(1) + f(2)", "metricsql")
    moved = compatible.replace_at([2, 0], foreign.at_path([2]))
    assert Q.parse(moved.build(), "metricsql").build() == moved.build()

    ref = foreign.at_path([2, 0])
    dynamic = ref.with_(a=Q.from_metric("down"))
    assert dynamic.build() == "WITH (a = down) (a)"
    with pytest.raises(ValueError, match="wrong declared type"):
        original.replace_at([2, 0, 0], dynamic)
    with pytest.raises(ValueError, match="wrong declared type"):
        foreign.at_path([2]).with_(a=Q.from_metric("down"), f=original.at_path([1])).build()
    valid = original.replace_at([2, 0, 0], ref.with_(a=3))
    assert Q.parse(valid.build(), "metricsql").build() == valid.build()

    calls = (foreign.at_path([2]) + original.at_path([2, 1])).with_(f=original.at_path([1]))
    with pytest.raises(ValueError, match="wrong declared type"):
        calls.with_(a=dynamic).build()
    outer = calls.with_(a=ref.with_(a=3))
    assert Q.parse(outer.build(), "metricsql").build() == outer.build()
    for combined in (original + dynamic, dynamic + original):
        assert dynamic.build() in combined.build()


def test_builder_function_without_a_signature_cannot_supply_a_typed_argument():
    original = Q.parse("WITH (f(x) = x + up) f(1) + f(2)", "metricsql")
    dynamic = Q.template_call("g", Q.from_metric("down"), kind="scalar").with_(
        g=Q.template("y", body=Q.reference("y", kind="scalar"))
    )
    assert dynamic.build() == "WITH (g(y) = y) (g(down))"
    with pytest.raises(ValueError, match="signature"):
        original.replace_at([1, 0, 0], dynamic)


def test_parsed_call_requires_a_typed_definition_after_rebinding():
    source = Q.parse("WITH (f(x) = x + up) f(1)", "metricsql")
    untyped = Q.template("x", body=Q.reference("x"))
    typed = Q.parse("WITH (f(x) = down + x) f(3)", "metricsql").at_path([0])
    for query in (source, source.replace_at([1, 0], Q.from_scalar(2))):
        with pytest.raises(ValueError, match="signature"):
            query.replace_at([0], untyped)
        with pytest.raises(ValueError, match="signature"):
            query.at_path([1]).with_(f=untyped).build()
        updated = query.replace_at([0], typed)
        assert Q.parse(updated.build(), "metricsql").build() == updated.build()
        assert query.at_path([1]).shares_node(updated.at_path([1]))


def test_dialect_and_experimental_features_are_explicit():
    source = 'sort_by_label(up, "job")'
    with pytest.raises(ParseError, match="experimental_functions"):
        Q.parse(source)
    parsed = Q.parse(source, experimental_functions=True)
    with pytest.raises(ValueError, match="experimental_functions"):
        parsed.build("promql")
    assert parsed.build("promql", experimental_functions=True) == source
    source = "rate(up[5m] smoothed)"
    assert Q.parse(source).build("promql") == source
    parsed = Q.parse(source, features=("promql-extended-range-selectors",))
    assert parsed.build("promql", features=("promql-extended-range-selectors",)) == source


@pytest.mark.parametrize("name,value", [
    ("max_input_bytes", 1), ("max_tokens", 1), ("max_work", 1), ("max_depth", 1),
    ("max_output_bytes", 1), ("max_expanded_nodes", 1), ("max_depth", 129),
])
def test_parser_and_render_budgets_are_enforced(name, value):
    with pytest.raises(ParseError):
        Q.parse("up + other", **{name: value})


@pytest.mark.parametrize("value,error", [(True, TypeError), (1.5, TypeError), (0, ValueError), (-1, ValueError), (2**100, ValueError)])
def test_invalid_python_budgets_are_not_coerced(value, error):
    with pytest.raises(error):
        Q.parse("up", max_tokens=value)


def test_invalid_python_arguments_and_missing_optional_symbol():
    with pytest.raises(TypeError, match="source"):
        Q.parse(1)
    with pytest.raises(TypeError, match="bool"):
        Q.parse("up", experimental_functions=1)
    with pytest.raises(ValueError, match="unknown Prometheus feature"):
        Q.parse("up", features=("unknown",))
    from metricraft import _native, _native_parsing
    _native._check_abi(SimpleNamespace(mc_abi_version=lambda: 4))
    with pytest.raises(RuntimeError, match="does not support query parsing.*matching"):
        _native_parsing._bind(SimpleNamespace())
    assert Q.from_metric("up").build("promql") == "up"


def test_parse_errors_and_results_are_independent_between_threads():
    def run(i):
        source = "up + " + " " * i + "@"
        with pytest.raises(ParseError) as failure:
            Q.parse(source)
        assert failure.value.start == len(source) - 1
        return Q.parse("up").where_eq("worker", str(i)).build("promql")
    with ThreadPoolExecutor(max_workers=8) as executor:
        assert list(executor.map(run, range(32))) == ['up{worker="%s"}' % i for i in range(32)]


def test_metricsql_selector_edit_shares_the_untouched_alternative():
    original = Q.parse('up{job="api" or job="worker"}', 'metricsql')
    api, worker = original.children()
    before = api.or_selector(worker).build('metricsql')
    assert before == '{__name__="up",job="api" or __name__="up",job="worker"}'
    edited = original.replace_at([1], worker.where_eq('zone', 'eu'), 'metricsql')
    assert edited.at_path([0]).shares_node(api)
    assert original.build('metricsql') == before
    assert edited.build('metricsql') == (
        '{__name__="up",job="api" or __name__="up",job="worker",zone="eu"}'
    )


def test_metricsql_replacing_the_named_branch_keeps_its_siblings_metric():
    original = Q.parse('{__name__="up",job="api" or job="worker"}', 'metricsql')
    worker = original.at_path([1])
    edited = original.replace_at([0], Q.from_metric('down'), 'metricsql')
    assert worker.build('metricsql') == '{job="worker",__name__="up"}'
    assert edited.at_path([1]).shares_node(worker)
    assert edited.build('metricsql') == '{__name__="down" or job="worker",__name__="up"}'


def test_metricsql_parse_edit_and_release_share_unchanged_subtrees():
    original = Q.parse('sum by(job)(rate(requests_total)) > 100', 'metricsql')
    query = original.at_path([0])
    edited = original.replace_at([1], Q.from_scalar(200), 'metricsql')
    assert edited.at_path([0]).shares_node(query)
    assert original.build('metricsql').endswith(' > 100)')
    assert edited.build('metricsql').endswith(' > 200)')
    with pytest.raises(ValueError):
        original.build('promql')
    del original
    gc.collect()
    assert query.build('metricsql') == 'sum by (job) (rate(requests_total))'
    assert Q.parse(edited.build('metricsql'), 'metricsql').build('metricsql') == edited.build('metricsql')


@pytest.mark.parametrize('mode', ['promql', 'metricsql'])
def test_parse_budgets_cover_both_dialects(mode):
    with pytest.raises(ParseError) as failure:
        Q.parse('sum(rate(up[5m]))', mode, max_tokens=2)
    assert failure.value.kind == 'limit'
