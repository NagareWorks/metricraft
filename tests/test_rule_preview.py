from pathlib import Path

import pytest

from metricraft import QueryBuilder as Q, RuleChange, RuleEdit, RuleFile, RulePreview


SOURCE = (Path(__file__).parent / "conformance/rules.yaml").read_text(encoding="utf-8")


@pytest.mark.parametrize("mode", ["promql", "metricsql"])
def test_ordered_preview_repairs_bad_rules_and_preserves_the_rest(mode):
    source = SOURCE.replace("|-", "|- # keep").replace("\n", "\r\n")
    up = Q.from_metric("up")
    # Reverse input order, reuse a handle and include a canonical no-op.
    edits = (RuleEdit(g, r, up) for g, r in [(1, 0), (0, 2), (0, 0)])
    result = RuleFile.preview("alerts.yml", source, edits, mode)
    expected = source.replace('up{job="服务"} + )', "up").replace("median(up)", "'up'")
    assert result == RulePreview(expected, (
        RuleChange(0, 0, "alert", "Traffic", 'up{job="服务"} + )', "up"),
        RuleChange(1, 0, "record", "api:median", "median(up)", "up"),
    ))
    assert RuleFile.inspect("a", source, mode).groups[0].rules[0].diagnostics
    assert not RuleFile.inspect("a", result.source, mode).groups[0].rules[0].diagnostics
    for batch in ([], [RuleEdit(0, 0, up)]):
        assert RuleFile.preview("a", result.source, batch, mode) == RulePreview(expected, ())
    assert up.build(mode) == "up"


def test_reparse_uses_the_target_feature_flags():
    features = ["promql-binop-fill-modifiers"]
    query = Q.parse("a + fill(0) b", features=features)
    edits = [RuleEdit(0, 0, query)]
    with pytest.raises(ValueError):
        RuleFile.preview("a", SOURCE, edits)
    preview = RuleFile.preview("a", SOURCE, edits, features=features)
    rule = RuleFile.inspect("a", preview.source, features=features).groups[0].rules[0]
    assert not rule.diagnostics and rule.expr == preview.changes[0].after


def test_invalid_batches_have_no_partial_result_or_lost_handles():
    up = Q.from_metric("up")
    median = Q.parse("median(up)", "metricsql")
    first = RuleEdit(0, 0, up)
    for bad in [first, RuleEdit(0, 99, up), RuleEdit(0, 1, median)]:
        with pytest.raises(ValueError):
            RuleFile.preview("a", SOURCE, [first, bad])
    # A replacement can build, yet fail reparsing under a tighter input limit.
    with pytest.raises(ValueError, match="rules.*expr"):
        RuleFile.preview("a", SOURCE, [first, RuleEdit(0, 1, up.sum())], max_input_bytes=2)
    for bad in [RuleEdit(True, 0, up), RuleEdit(0, 0, "raw text")]:
        with pytest.raises(TypeError):
            RuleFile.preview("a", SOURCE, [bad])
    for index in [-1, 2**64]:
        with pytest.raises(ValueError):
            RuleFile.preview("a", SOURCE, [RuleEdit(index, 0, up)])
    assert up.build() == "up"
    assert median.build("metricsql") == "median (up)"
    fixed = RuleFile.preview("a", SOURCE, [first])
    assert len(fixed.changes) == 1
    assert RuleFile.inspect("a", fixed.source).groups[1].rules[0].diagnostics[0].code == "query.dialect"


def test_computed_replacements_are_resolved_once_and_held_until_return(monkeypatch):
    import weakref
    from metricraft import _native_rules

    seen = []

    class Computed(RuleEdit):
        @property
        def replacement(self):
            value = Q.from_metric("fixed")
            seen.append(weakref.ref(value))
            return value

    call = _native_rules._call

    def checked(*args):
        assert len(seen) == 2 and all(ref() is not None for ref in seen)
        return call(*args)

    monkeypatch.setattr(_native_rules, "_call", checked)
    edits = (Computed(g, 0, Q.from_metric("unused")) for g in range(2))
    preview = RuleFile.preview("a", SOURCE, edits)
    assert [item.after for item in preview.changes] == ["fixed", "fixed"]
