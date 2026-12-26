# metricraft

One SDK for parsing and building PromQL/MetricsQL and making sync or async
Prometheus/VictoriaMetrics HTTP requests. Import `QueryBuilder`, `DatabaseClient`,
`PrometheusConfig`, `VMSingleConfig` and `VMClusterConfig` from `metricraft`.

Requires Python 3.8+. We recommend [uv](https://docs.astral.sh/uv/) to manage
your project's dependencies and environment:

```sh
uv add "metricraft==0.4.0rc1"
```

Or use pip:

```sh
python -m pip install "metricraft==0.4.0rc1"
```

### Query times on VictoriaMetrics

Pass numbers for Unix timestamps and strings for backend time expressions.
For example, `time=2024` selects Unix second 2024, while `time="2024"` selects
the start of the year. Supply both range bounds for relative or ambiguous times.

### Parse and edit queries

Use `fields()`, `find()` and `rewrite()` to inspect a saved rule and change
selected occurrences. MetricsQL source mode lets you repair a query before
resolving its `WITH` bindings. PromQL now supports the three bitwise operators
and unquoted Unicode and dotted names from Prometheus 3.17.

Parsing defaults to PromQL. Building and editing default to MetricsQL.
Pass the dialect explicitly when you open and save a rule.

### Edit a saved alert in 0.4.0rc1

Change the threshold while sharing the original query's left operand.

```python
from metricraft import QueryBuilder as Q

alert = Q.parse("up > 10", mode="promql")
updated = alert.replace_at([1], Q.from_scalar(20), mode="promql")
assert updated.build("promql") == "(up > 20)"
assert alert.build("promql") == "(up > 10)"
assert updated.at_path([0]).shares_node(alert.at_path([0]))
```

Use `mode="metricsql"` for MetricsQL. See the
[parsing guide](https://github.com/NagareWorks/metricraft/blob/v0.4.0rc1/docs/query-parsing.md)
for supported syntax, limits and examples with `WITH` bindings.

### Platform support

Matching wheels support Windows x86_64, Linux x86_64 with glibc 2.28+, and
macOS 11+ on Intel or Apple Silicon. They require no Rust toolchain or source
checkout. See the [installation guide](https://nagareworks.github.io/metricraft/getting-started/)
for a virtual environment setup and an offline first query.

Query construction uses the Rust library bundled in platform wheels. Source
installations compile the included Rust sources and require Rust and a platform C linker.
Client-only use with query strings needs no native library or provider
registration. Applications own query persistence and authorization.

See the [documentation](https://nagareworks.github.io/metricraft/) for
installation and examples, and the [repository](https://github.com/NagareWorks/metricraft)
for contributing guidance.
GitHub Actions tests the SDK against Prometheus 3.17.0 and
VictoriaMetrics 1.158.0. The sdist includes
the Python SDK, both Rust crates and the Cargo lockfile.

Query timestamps preserve fractional seconds. Numeric times are epoch seconds;
values whose magnitude exceeds `1e10` are interpreted as milliseconds. Ingestion
converts numeric or absolute ISO/datetime inputs to exposition milliseconds;
relative time strings are supported only for queries. When a range query uses
a relative `end`, provide `start` explicitly. Custom transports used for
health checks should implement `get_text(url)` for plain-text health responses.

The built-in transport supports separate `(connect, read)` timeout budgets,
including TLS connection setup. A custom urllib opener accepts one timeout;
use equal budgets with it, or supply a custom HTTP client for separate phases.
