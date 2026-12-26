"""Canonical text and UTF-8 rejections shared with the Go and TypeScript SDKs."""
import json
from pathlib import Path

import pytest

from metricraft import ParseError, QueryBuilder


@pytest.mark.parametrize("case", json.loads(
    (Path(__file__).parents[1] / "go/testdata/queries.json").read_text(encoding="utf-8")))
def test_shared_query(case):
    mode = case["dialect"]
    if "error" in case:
        with pytest.raises(ParseError) as exc:
            QueryBuilder.parse(case["input"], mode)
        error = exc.value
        assert (error.kind, error.start, error.end) == (case["error"], case["start"], case["end"])
    else:
        assert QueryBuilder.parse(case["input"], mode).build(mode) == case["output"]
