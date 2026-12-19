"""Install the SDK wheel in isolation and verify client-only execution."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import sysconfig
import tempfile
import venv
import zipfile


SMOKE = '''
import asyncio
from importlib import metadata
import sys

def no_plugins(*args, **kwargs):
    raise AssertionError("The SDK must not discover provider plugins")
metadata.entry_points = no_plugins

from metricraft import (DatabaseClient, PrometheusConfig, VMSingleConfig,
                       VMClusterConfig, HttpClientOptions, QueryBuilder)
import metricraft

assert metricraft.__version__ == metadata.version("metricraft")
assert not metadata.distribution("metricraft").entry_points
assert not hasattr(metricraft, "register_provider")
for retired in ("ProviderLoadError", "RegistryError", "NotConfiguredError", "QueryBuilderError",
                "PositionalError", "InvalidParameterError", "QueryResult", "InsertData"):
    assert not hasattr(metricraft, retired), retired

class Transport:
    def get(self, url, params=None):
        assert params["query"] == "sum(up)"
        assert url == expected_url
        return {"status": "success", "data": {"resultType": "vector", "result": []}}
    def close(self):
        pass

class AsyncTransport:
    async def get(self, url, params=None):
        return Transport().get(url, params)
    async def aclose(self):
        pass

options = HttpClientOptions(client=Transport(), async_client=AsyncTransport())
configs = [
    (PrometheusConfig("http://prometheus.invalid", http_options=options),
     "http://prometheus.invalid/api/v1/query"),
    (VMSingleConfig("http://single.invalid", http_options=options),
     "http://single.invalid/prometheus/api/v1/query"),
    (VMClusterConfig(vmselect_url="http://select.invalid", vminsert_url="http://insert.invalid",
                     vmstorage_url="http://storage.invalid", account_id=42, http_options=options),
     "http://select.invalid/select/42/prometheus/api/v1/query"),
]
async def check_async(config):
    async with DatabaseClient(config) as client:
        assert (await client.query_async("sum(up)")).is_success

for config, expected_url in configs:
    with DatabaseClient(config) as client:
        assert client.query("sum(up)").is_success
    asyncio.run(check_async(config))

assert "metricraft._native" not in sys.modules
assert not any(name.startswith("metricraft._legacy") for name in sys.modules)
print("Installed SDK: sync/async HTTP works for all three configurations without native code or plugins.")
'''


BUILDER_SMOKE = '''
from metricraft import QueryBuilder as Q
from metricraft import ParseError, ast
assert Q.parse('sum(up)').build('promql') == 'sum (up)'
original = Q.parse('up > 10')
edited = original.replace_at([1], Q.from_scalar(20), 'promql')
assert edited.build('promql') == '(up > 20)'
assert original.build('promql') == '(up > 10)'
assert edited.at_path([0]).shares_node(original.children()[0])
assert edited.node_kind() == 'binary' and edited.value_type() == 'instant'
try:
    Q.parse('up + @')
except ParseError as error:
    assert (error.kind, error.start, error.end) == ('syntax', 5, 6)
else:
    raise AssertionError('Installed parser must report structured errors')
alert = Q.parse('WITH (threshold=10) up > threshold', 'metricsql')
revised = alert.replace_at([0], Q.from_scalar(20), 'metricsql')
assert revised.at_path([1]).shares_node(alert.at_path([1]))
assert alert.build('metricsql') == 'WITH (threshold = 10) ((up > threshold))'
assert revised.build('metricsql') == 'WITH (threshold = 20) ((up > threshold))'

masked = Q.parse('flags.total bitand 4')
assert masked.build('promql') == Q.from_metric('flags.total').bitand(4).build('promql')
rule = Q.parse('up > 10 or errors > 10')

def threshold(item):
    return item.node.fields() == ast.Number(10)

assert [m.path for m in rule.find(threshold)] == [(0, 1), (1, 1)]
changed = rule.rewrite(lambda item: Q.from_scalar(20) if threshold(item) else None,
                       'promql', all_matches=True)
assert changed.build('promql').count('> 20') == 2
assert rule.build('promql').count('> 10') == 2
assert changed.at_path([0, 0]).shares_node(rule.at_path([0, 0]))
assert '20' in revised.resolve().build()

base = Q.from_metric('up').where_eq('job', 'api')
assert Q.__module__ == 'metricraft.builder.query_builder'
assert not hasattr(base, '__dict__')
assert base.sum().build('promql') == 'sum (up{job="api"})'
assert base.sum().by('job').build('promql') == 'sum by (job) (up{job="api"})'
assert base.build('promql') == 'up{job="api"}'
extension = base.default(0)
assert 'default' in extension.build('metricsql')
try:
    extension.build('promql')
except ValueError:
    pass
else:
    raise AssertionError('Dialect validation did not run in packaged native core')
template = Q.template('x', body=Q.reference('x').rate('5m'))
assert Q.template_call('f', base).with_(f=template).build().startswith('WITH (f(x) = rate(x[5m]))')
assert base.range(Q.step().max_of(60)).rate().build(
    'promql', features=('promql-duration-expr',))
assert base.histogram_quantiles('phi', 0.5).build(
    'promql', experimental_functions=True).startswith('histogram_quantiles(up')
assert base.rollup_candlestick('5m').build().startswith('rollup_candlestick(')
assert base.range_normalize().build().startswith('range_normalize(')
print('Installed builder validates extended syntax, dialects and immutable query semantics.')
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dist", type=Path)
    parser.add_argument("--native-library", type=Path)
    parser.add_argument("--require-bundled-native", action="store_true")
    parser.add_argument("--require-free-threaded", action="store_true",
                        help="Require a free-threaded interpreter and keep the GIL disabled")
    parser.add_argument("--typing", action="store_true",
                        help="Check installed public types (requires mypy in this interpreter)")
    args = parser.parse_args()
    guard = ""
    if args.require_free_threaded:
        if sysconfig.get_config_var("Py_GIL_DISABLED") != 1 or getattr(sys, "_is_gil_enabled", lambda: True)():
            raise SystemExit("This check requires free-threaded CPython with the GIL disabled")
        guard = ('\nimport sys, sysconfig\n'
                 'assert sysconfig.get_config_var("Py_GIL_DISABLED") == 1\n'
                 'assert not sys._is_gil_enabled(), "Installed SDK enabled the GIL"\n')
    dist = args.dist.resolve()
    wheels = list(dist.glob("metricraft-*.whl"))
    if len(wheels) != 1:
        raise SystemExit("Expected exactly one metricraft wheel in " + str(dist))
    wheel = wheels[0]
    with zipfile.ZipFile(wheel) as archive:
        names = archive.namelist()
        root = Path(__file__).resolve().parents[1]
        for notice in ("LICENSE", "NOTICE"):
            candidates = [name for name in names
                          if ".dist-info/" in name and name.endswith("/" + notice)]
            assert len(candidates) == 1, "Missing or ambiguous packaged " + notice
            expected = (root / notice).read_text(encoding="utf-8")
            assert archive.read(candidates[0]).decode("utf-8").replace("\r\n", "\n") == expected
            assert (root / "python/metricraft" / notice).read_text(encoding="utf-8") == expected
        assert not any(name.startswith(("metricraft_vm/", "metricraft/_legacy/")) for name in names)
        assert "metricraft/client/db_client.py" in names
        assert "metricraft/client/_resources.py" in names
        assert "metricraft/client/_base.py" not in names
        assert "metricraft/config/prometheus.py" in names
        assert "metricraft/builder/query_builder.py" in names
        assert "metricraft/py.typed" in names
        assert "metricraft/builder/aggregation.py" in names
        for module in ("templates", "transforms", "extended_rollups"):
            assert "metricraft/builder/" + module + ".py" in names
        assert "metricraft/models/query_result.py" in names
        assert "metricraft/models/ingestion.py" in names
        assert "metricraft/models/metadata.py" in names
        assert "metricraft/models/types.py" in names
        assert "metricraft/models/base.py" not in names
        assert "metricraft/exceptions/builder.py" not in names
        assert "metricraft/exceptions/utils.py" not in names
        assert "metricraft/query.py" not in names
        assert not any(name.startswith("metricraft/models/families/") for name in names)
    # Keep installation artifacts beside the caller-selected distribution directory.
    with tempfile.TemporaryDirectory(prefix="package-check-", dir=dist.parent) as work:
        work = Path(work)
        venv.EnvBuilder(with_pip=True).create(work / "venv")
        python = work / "venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
        python_command = [str(python), "-I", "-B"]
        if args.require_free_threaded:
            # Isolated mode ignores PYTHON_GIL, so set the mode explicitly.
            python_command += ["-X", "gil=0"]
        env = os.environ.copy()
        env.pop("PYTHONPATH", None)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        env["METRICRAFT_NATIVE_LIB"] = str(work / "missing-native-library")
        subprocess.run([str(python), "-I", "-m", "pip", "install", "--no-deps", "--no-index", str(wheel)],
                       env=env, cwd=work, check=True)
        subprocess.run(python_command + ["-c", guard + SMOKE + guard], env=env, cwd=work, check=True)
        if args.require_bundled_native:
            env.pop("METRICRAFT_NATIVE_LIB", None)
            env.pop("CARGO_TARGET_DIR", None)
            subprocess.run(python_command + ["-c", guard + '''
from pathlib import Path
from metricraft import QueryBuilder as Q
from metricraft import _native
import metricraft
assert Path(_native.lib._name).resolve().parent == Path(metricraft.__file__).resolve().parent / 'native'
''' + BUILDER_SMOKE + guard], env=env, cwd=work, check=True)
            # Run the downloadable examples exactly as a wheel user would, with
            # neither the repository nor a developer's native path on sys.path.
            for name in ("01_configurable_query", "02_saved_query", "03_language_extensions"):
                example = work / (name + ".py")
                example.write_bytes((root / "docs/examples" / name / "main.py").read_bytes())
                code = guard + "\nimport runpy\nrunpy.run_path(" + repr(str(example)) + ", run_name='__main__')\n" + guard
                subprocess.run(python_command + ["-c", code],
                               env=env, cwd=work, check=True)
        if args.typing:
            from check_python_typing import check
            check(python, work, env)
        if args.native_library:
            env["METRICRAFT_NATIVE_LIB"] = str(args.native_library.resolve())
            subprocess.run(python_command + ["-c", guard + BUILDER_SMOKE + guard],
                           env=env, cwd=work, check=True)


if __name__ == "__main__":
    main()
