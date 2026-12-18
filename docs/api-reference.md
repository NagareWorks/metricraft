# Python API

Use `QueryBuilder` to produce a string. Give that string to `DatabaseClient` when you want to send a request. You can import both classes and the connection settings directly from `metricraft`.

Already have a query to edit? `QueryBuilder.parse()` is available in the 0.4.0rc0 release candidate. Use `uv add "metricraft==0.4.0rc0"` to try the [parser examples](query-parsing.md). The stable 0.3.0 package supports building and running queries.

<a id="main-entry-points"></a>

## Which class do I need?

| Entry point | Purpose |
| --- | --- |
| `QueryBuilder` | Factories, immutable composition and `.build(mode)` |
| `DatabaseClient` | Query, metadata and VictoriaMetrics ingestion requests |
| `PrometheusConfig` | Standard Prometheus endpoints |
| `VMSingleConfig` | VictoriaMetrics single-node endpoints |
| `VMClusterConfig` | VictoriaMetrics cluster endpoints and tenant selection |
| `HttpClientOptions` | Timeouts, headers and custom transports |
| `register_config`, `get_config`, `set_default_instance` | Optional named configuration registry |
| `MetricsQueryResult`, `MetricsInsertData`, `TimeValue` | Client result, ingestion and time contracts |

<a id="reading-the-reference"></a>

## How to read a method entry

Expand a method to see its Python signature, what each argument means and what the call returns. The declaration link opens the source. The docs build checks the signatures and flags missing descriptions.

Look for three markers when choosing a language. `vm_only` means MetricsQL, `prom_only` means PromQL and `prom_experimental` requires an explicit opt-in. A method shared by both languages can still accept different arguments. Rust checks the whole expression when you call `build`. See [language support](language-support.md).

A recommended range tells you what makes sense for a query. For example, use `0.95` for the 95th percentile. A server may define a result for values outside `[0, 1]`, so a recommended range alone doesn’t tell you whether the SDK will reject a value.

<a id="python-type-hints"></a>

## What do the type names mean?

MetriCraft ships type hints and a `py.typed` marker. Your editor can follow a chain of `QueryBuilder` calls through to `build()`, which returns `str`. A comparison such as `rate > 2` creates a new expression and leaves `rate` intact. A query returns `MetricsQueryResult`, including when you await it. Metadata calls return their own result types. Configuration objects have their own rules for updates.

| Type | Accepted Python values |
| --- | --- |
| `Number` | `int` or `float` (runtime checks reject booleans) |
| `ScalarInput` | A number or `QueryBuilder` expression |
| `StringInput` | A string or a string-valued expression |
| `QueryInput` | A number, string or `QueryBuilder` expression |
| `Window` | A duration string or duration expression |
| `BuildMode` | `QueryMode` or the literal `"promql"` / `"metricsql"` |
| `MatchInput` | A selector string, `QueryBuilder`, or a sequence (such as a list or tuple) containing either |

A type checker can tell you that an argument accepts `QueryBuilder`. Rust still has to check that the expression represents the expected kind of value, such as a scalar. We run mypy and Pyright against installed wheels. Some dynamic values, including diagnostics, use `Any`.

HTTP adapters receive read-only mappings. Check the types of decoded `object` values before using them. See [HTTP adapters](client-guide.md#replace-the-http-transport).

For complete examples see [building queries](building-queries.md) and [running queries](client-guide.md). You can also read the [builder](../python/metricraft/src/metricraft/builder/query_builder.py) and [client](../python/metricraft/src/metricraft/client/db_client.py) source.
