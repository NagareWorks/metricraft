# Run a query on your server

Use `query()` to show the current value on a status page. Use `query_range()` to draw a chart. Both accept the saved query string directly, so a service that only reads queries can run without loading the Rust builder.

The examples use a local Prometheus server. If you don’t have one handy, start with the [offline SQLite example](examples/02_saved_query/README.md).

<a id="choose-an-endpoint"></a>

## Choose the server

Create the configuration that matches your deployment. These examples use the default local ports. Creating a configuration makes no HTTP request.

```python
from metricraft import (
    DatabaseClient, HttpClientOptions, PrometheusConfig,
    VMSingleConfig, VMClusterConfig,
)

prometheus = PrometheusConfig("http://localhost:9090")
single = VMSingleConfig("http://localhost:8428")
cluster = VMClusterConfig(
    vminsert_url="http://localhost:8480",
    vmselect_url="http://localhost:8481",
    vmstorage_url="http://localhost:8482",
    account_id=0,
)
```

Pass `single` instead of `prometheus` for single-node VictoriaMetrics. For a cluster, use `cluster`. The client adds the tenant to the query and insert paths. Only `VMClusterConfig` lets you override `account_id` on a request. The client’s VictoriaMetrics write methods require VictoriaMetrics.

When you pass a Python `QueryBuilder` to a query or metadata method, the client builds it for the configured backend. A MetricsQL-only expression such as `up default 0` fails before a Prometheus request. A PromQL-only expression such as `histogram_count(up)` fails before a VictoriaMetrics request. Both clients send saved strings unchanged. The [TypeScript client](typescript.md) renders live handles using their session's dialect.

<a id="instant-and-range-queries"></a>

## Check the latest value or plot an hour

Here `up` is the query. The first call asks for its latest value. The second evaluates it every minute from 00:00 to 01:00 UTC. Replace the dates with a period for which your server has data.

```python
with DatabaseClient(prometheus) as client:
    instant = client.query("up")
    history = client.query_range(
        "up",
        start="2026-01-01T00:00:00Z",
        end="2026-01-01T01:00:00Z",
        step="1m",
    )
    print(instant.is_success, history.is_success)
```

`True True` means both calls succeeded. Either result can still be empty. Check your time range, metric name and label values before investigating the network. For repeatable results, use Unix timestamps or RFC 3339 strings. VictoriaMetrics also accepts relative times.

For instant, range and metadata requests, numeric times are Unix seconds (milliseconds above `1e10`). On VictoriaMetrics, `time=2024` means 2,024 seconds after the Unix epoch, while `time="2024"` selects the start of the calendar year. Use strings for relative times. Numeric VictoriaMetrics timestamps must fall between `0` and `9223372036.854` seconds.

Omitting `start` selects the hour before `end`. For a relative or ambiguous VictoriaMetrics end such as `"now-1h"` or `"2024"`, supply both bounds. For example, `start="now-2h", end="now-1h"` selects the previous hour with a one-hour delay.

```mermaid
flowchart TB
  accTitle: Client configuration, transport and results
  accDescr: Configuration chooses routing. Sync or async client calls send query text and return a result model after backend evaluation.
config["Backend configuration"] --> client["DatabaseClient"]
  query["Query string"] --> client
  client --> sync["Synchronous request"]
  client --> async["Asynchronous request"]
  sync --> server[("Configured backend")]
  async --> server
  server --> result["MetricsQueryResult"]
```

<a id="asynchronous-calls"></a>

## Call from an async application

In an async handler, await `query_async()` or `query_range_async()`. The following script starts its own event loop. If your application already runs one, call `await read()` there instead of starting a second loop.

```python
import asyncio
from metricraft import DatabaseClient, PrometheusConfig

async def read():
    async with DatabaseClient(PrometheusConfig("http://localhost:9090")) as client:
        result = await client.query_async("up")
        print(result.is_success)

asyncio.run(read())
```

`async with` waits for cleanup. If you keep a client around for multiple requests, wait for them to finish before calling `await client.aclose()`.

<a id="handle-results-and-failures"></a>

## Tell an empty result from a failure

- Check `is_success` on `MetricsQueryResult`. A successful result includes the result type and data. If the server reports an error, inspect its error details.
- HTTP, timeout and connection failures can raise `MCHTTPError`, `TimeoutError` or `ConnectionError`. Import the exceptions from `metricraft`.
- If you are unsure which labels exist, try `series()`, `labels()` or `label_values()`. Each has an async counterpart.

Before running stored text, check that the caller can access the selected data. The client sends the string unchanged. Your application decides who may edit, store and run it.

<a id="configure-transport-behavior"></a>

## Set connection and read timeouts

```python
options = HttpClientOptions(timeout=(5.0, 30.0))
config = PrometheusConfig("http://localhost:9090", http_options=options)
```

This allows 5 seconds to connect and 30 seconds to read. To limit how long the server evaluates a query, pass `timeout="30s"` to the query method. Configure headers with `HttpClientOptions`. Keep credentials in your application’s secret store and out of saved queries.

<a id="replace-the-http-transport"></a>

## Use an existing HTTP client

If you already have a connection pool, authentication, tracing or retries, wrap them in an adapter. Pass the adapter or a factory to `HttpClientOptions`. You can import all four types below from `metricraft`. An instance takes priority over the corresponding factory.

| Option | Type | When to use it |
| --- | --- | --- |
| `client` | `SyncHTTPTransport` | Use this instance for synchronous calls. |
| `async_client` | `AsyncHTTPTransport` | Use this instance for asynchronous calls. |
| `client_factory` | `SyncHTTPTransportFactory` | Construct the sync transport if `client` is absent. |
| `async_client_factory` | `AsyncHTTPTransportFactory` | Construct the async transport if `async_client` is absent. |

```mermaid
flowchart TB
  accTitle: Replaceable HTTP transports
  accDescr: Each slot selects an injected instance, a factory result, or the default transport. The default async bridge borrows the selected sync transport.
  options["HttpClientOptions"] --> sync["Sync: instance → factory → default"]
  options --> async["Async: instance → factory → default bridge"]
  sync --> adapter["Your adapter or built-in transport"]
  async --> adapter
  adapter --> backend[("Prometheus / VictoriaMetrics")]
  sync -. "borrowed by default bridge" .-> async
```

<a id="implement-an-adapter"></a>

### Implement get and post

Implement the methods below with the same parameter names. Python’s `Protocol` checks the shape, so there is no base class to inherit or registry to update. For async I/O, use `async def` for both methods. This example delegates to the built-in client. Replace the calls to `self.inner` with your library’s equivalents.

```python
from typing import Optional
from metricraft import DatabaseClient, HttpClientOptions, PrometheusConfig, SyncHTTPTransport
from metricraft.client import SyncHTTPClient
from metricraft.transports import HTTPBody, HTTPHeaders, HTTPParams, HTTPResponse, HTTPTimeout

class AppTransport:
    def __init__(self, inner: SyncHTTPClient):
        self.inner = inner

    def get(self, url: str, params: Optional[HTTPParams] = None, *,
            headers: Optional[HTTPHeaders] = None,
            timeout: Optional[HTTPTimeout] = None) -> HTTPResponse:
        return self.inner.get(url, params, headers=headers, timeout=timeout)

    def post(self, url: str, data: HTTPBody = None,
             params: Optional[HTTPParams] = None, *,
             headers: Optional[HTTPHeaders] = None,
             timeout: Optional[HTTPTimeout] = None,
             content_type: Optional[str] = None) -> HTTPResponse:
        return self.inner.post(url, data, params, headers=headers,
                               timeout=timeout, content_type=content_type)

    def get_text(self, url: str) -> str:
        return self.inner.get_text(url)

    def close(self) -> None:
        self.inner.close()

transport: SyncHTTPTransport = AppTransport(SyncHTTPClient(timeout=(5, 30)))
config = PrometheusConfig(
    "http://localhost:9090", http_options=HttpClientOptions(client=transport),
)
with DatabaseClient(config) as client:
    result = client.query("up")
```

Decode the response JSON into an `HTTPResponse` dictionary before returning. Check the types of nested values before reading them because they are typed as `object`. For writes, `post` also needs to accept text and bytes. Map network errors to the three SDK exceptions above if callers rely on them.

For plain-text health checks, optionally provide `get_text(url) -> str`. Otherwise the client uses `get()`. The default async bridge uses `request()` when available and falls back to `get()` and `post()`.

<a id="construct-transports-with-factories"></a>

### Create a transport from configuration

An existing instance uses its own headers, timeouts, authentication and retry policy. To apply SDK settings, read them in a factory. Both factories run during client creation and take `http_options` and `connection_info` as keyword arguments. The async factory is a regular function that also receives `sync_client` and returns an async transport.

```python
from typing import Mapping
from metricraft import AsyncHTTPTransport, SyncHTTPTransport
from metricraft.client import AsyncHTTPClient

def make_sync(*, http_options: Mapping[str, object],
              connection_info: Mapping[str, object]) -> SyncHTTPTransport:
    settings = HttpClientOptions.from_mapping(http_options)
    return AppTransport(SyncHTTPClient(
        timeout=settings.timeout, default_headers=settings.default_headers,
    ))

def make_async(*, http_options: Mapping[str, object],
               connection_info: Mapping[str, object],
               sync_client: SyncHTTPTransport) -> AsyncHTTPTransport:
    return AsyncHTTPClient(sync_client=sync_client)

options = HttpClientOptions(
    timeout=(5, 30), default_headers={"X-Application": "dashboard"},
    client_factory=make_sync, async_client_factory=make_async,
)
config = PrometheusConfig("http://localhost:9090", http_options=options)
```

Pass `config` to `DatabaseClient`. Without an async instance or factory, the client runs synchronous calls in a thread pool. For native async I/O supply an async transport directly or return one from the factory.

<a id="own-transport-lifetime"></a>

### Close the client and keep shared pools alive

`DatabaseClient` cleans up the transports it selected, including instances you supplied. `with` performs synchronous cleanup. A sync transport can implement `close()`. An async transport can implement `aclose()`, `close()` or both. Use `async with` or `await client.aclose()` when cleanup needs to be awaited. The client awaits `aclose()` when present and then closes the sync transport.

The built-in async bridge borrows the synchronous transport and any external executor. The client closes the sync transport. Your application closes the external executor and any shared pools. Keep shared pools open in the adapter’s cleanup hook. If several calls can overlap, make the adapter thread-safe, including with free-threaded Python and the default async bridge.
