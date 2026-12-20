# Your first query

How many requests per second does each production service handle? Build the
query locally, then try it on sample data in the [playground](playground.md).
You can do both without a running Prometheus server.

<a id="install-from-pypi"></a>

[Get the SDK](install.md) before you start.

## Compose a query

### Python

Save this as `first_query.py`.

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total").where_eq("environment", "production")
per_service = requests.rate("5m").sum().by("service")
text = per_service.build("promql")
print(text)
```

Run `uv run python first_query.py`. If you used pip, run `python first_query.py`.

<a id="typescript-javascript"></a>

### TypeScript / JavaScript

Save this as `first_query.mjs` and run `node first_query.mjs`. The same code works in a TypeScript project.

```ts
import { open, QueryBuilder as Q } from "@metricraft/sdk";

const session = await open("promql");
try {
  const requests = Q.fromMetric("http_requests_total")
    .whereEq("environment", "production");
  const perService = requests.rate("5m").sum({ by: ["service"] });
  console.log(session.compile(perService).build());
} finally {
  session.close();
}
```

### Output

```promql
sum by (service) (rate(http_requests_total{environment="production"}[5m]))
```

`rate("5m")` calculates a per-second rate for each counter over five minutes.
`sum().by("service")` adds up the rates of instances that belong to the same
service. In TypeScript, `.sum({ by: ["service"] })` performs the same grouping. The order matters because counters on different instances can reset
at different times.

In Python, `build("promql")` checks the expression for Prometheus and returns a string.
For VictoriaMetrics, use `build("metricsql")`. Calling `build()` without a
mode selects MetricsQL.

<a id="try-the-query"></a>

## Try a threshold

Copy the printed query into **Open a saved query** in the [playground](playground.md).
Click **Load into form**, then **Run query**. With the default samples at
600 seconds, `api` handles about 4.78 requests per second and `worker` handles 1.

To show only services above 2 requests per second, add this line to the Python script. In JS or TS, replace `session.compile(perService)` with `session.compile(perService.gt(2))`.

```python
print((per_service > 2).build("promql"))
```

Load the filtered query into the form and run it. Only `api` remains.

```promql
(sum by (service) (rate(http_requests_total{environment="production"}[5m])) > 2)
```

The original `per_service` (or `perService`) still includes both services. You can use it for a
chart and keep the filtered expression for an alert.

## Execute with the client

For JavaScript and TypeScript, see [a range query with the SDK](typescript.md).

If Prometheus is running at `http://localhost:9090`, append this code to
`first_query.py` to run the original query against your own data.

```python
from metricraft import DatabaseClient, PrometheusConfig

with DatabaseClient(PrometheusConfig("http://localhost:9090")) as client:
    result = client.query(text)
    print(result.is_success)
```

A successful request can return no series. Check that the server has
`http_requests_total` samples with `environment="production"` and that the
selected counters have enough samples in the last five minutes.

You can also pass `client.query()` a string read from your own storage.
The client sends it as supplied. See [saved queries](examples/02_saved_query/README.md)
for a SQLite example and [the client guide](client-guide.md) for async calls.

<a id="where-to-go-next"></a>

## Next steps

- [Reuse a query](concepts.md) for a chart and an alert.
- [Build queries](building-queries.md) with filters, grouping and vector matching.
- [Use form values](examples/01_configurable_query/README.md) in a Python application.
- [Check language support](language-support.md) before you use experimental syntax.

<a id="check-which-package-is-loaded"></a>

## Installation details

### Precompiled platforms

Precompiled wheels include the Rust library. Choose the row that matches your
**Python interpreter**, which can differ from the host machine.

| System | Python architecture | Minimum runtime |
| --- | --- | --- |
| Windows | x86_64 (64-bit) | Windows with 64-bit Python |
| Linux | x86_64 | glibc 2.28 or newer |
| macOS | x86_64 (Intel) | macOS 11 or newer |
| macOS | arm64 (Apple Silicon) | macOS 11 or newer |

To require a wheel, use `python -m pip install --only-binary=:all: metricraft`.
If pip finds no match, check your Python version, architecture and package index.
Linux ARM64, Alpine/musl and 32-bit Windows have no precompiled wheels.
[Building from source](../CONTRIBUTING.md#set-up) requires Rust and a C linker.

### Free-threaded CPython

CI covers CPython 3.8–3.15 and installed wheels on 3.14 and 3.15. The same
platform wheel also works on 3.14t and 3.15t. To check whether the GIL is
disabled in one of those interpreters, run this command.

```sh
python -c "import sys, sysconfig; print(sysconfig.get_config_var('Py_GIL_DISABLED'), sys._is_gil_enabled())"
```

`1 False` means free threading is active. You can share immutable expressions
across threads. Configure a shared client before use, make sure any custom
transport and callbacks are thread-safe, and let pending requests finish
before closing it.
