"""Run in an isolated venv started by typescript/tests/fixtures.py --wheel."""
import asyncio
from importlib.metadata import version
import json
import os
from pathlib import Path
import sys

import metricraft
from metricraft import DatabaseClient, PrometheusConfig, QueryBuilder as Q, VMSingleConfig, _native


async def check(config, mode, end, labels):
    original = Q.parse("vector(1) + 2", mode=mode)
    updated = original.replace_at([1], Q.from_scalar(3), mode)
    assert original.at_path([0]).shares_node(updated.at_path([0]))
    assert original.build(mode) != updated.build(mode)
    saved = updated.build(mode)
    assert Q.parse(saved, mode=mode).build(mode) == saved
    with DatabaseClient(config) as client:
        assert float(client.query(saved, time=end).result[0]["value"][1]) == 4
        for name, value in labels.items():
            assert client.label_values(name, match="mc_label_values").values == [value], name
    async with DatabaseClient(config) as client:
        for stamp, expected in ((2024, 2024), (1.25, 1.25), (0.0009, 0.001)):
            instant = client.query("vector(1)", time=stamp)
            assert instant.result[0]["value"][0] == expected
        cases = Path(__file__).resolve().parents[1] / "tests/conformance/client_times.json"
        for case in json.loads(cases.read_text(encoding="utf-8")):
            # Skip Prometheus wire-only cases outside its int64 nanosecond grid.
            if case["dialect"] != mode or abs(float(case["start"])) > 9223372036:
                continue
            start_ms = round(float(case["start"]) * 1000)
            history = await client.query_range_async("vector(1)", end=case["end"], step="1m")
            assert [t for t, _ in history.result[0]["values"]] == [
                (start_ms + i * 60000) / 1000 for i in range(61)], case
        assert float((await client.query_async(saved, time=end)).result[0]["value"][1]) == 4
        for name, value in labels.items():
            result = await client.label_values_async(name, match="mc_label_values")
            assert result.values == [value], name
    print(mode, saved, "sync + async", len(labels) * 2, "label reads passed")


if __name__ == "__main__":
    prom, vm, timestamp, expected = sys.argv[1:]
    root = Path(metricraft.__file__).resolve().parent
    assert Path(sys.prefix).resolve() in root.parents
    assert metricraft.__version__ == version("metricraft")
    assert "METRICRAFT_NATIVE_LIB" not in os.environ
    assert Path(_native.lib._name).resolve().parent == root / "native"
    print(metricraft.__version__, "loaded bundled", Path(_native.lib._name).name)
    for server, dialect in [(PrometheusConfig("http://" + prom), "promql"),
                            (VMSingleConfig("http://" + vm), "metricsql")]:
        asyncio.run(check(server, dialect, int(timestamp), json.loads(expected)))
