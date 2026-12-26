# TypeScript API

[Install the SDK](install.md) for TypeScript or JavaScript. Both use `@metricraft/sdk`.

## Which entry point do I need?

| Entry point | Purpose |
| --- | --- |
| `QueryBuilder` (imported as `Q`) | Compose an immutable expression. Each call returns a new builder. |
| `open("promql")` or `open("metricsql")` | Load WebAssembly and choose a dialect. Close the session in `finally`. |
| `session.compile()` and `session.parse()` | Turn a builder or a saved string into an editable `Query`. |
| `Query` | Find nodes, replace branches and render the result with `build()`. Free an individual handle with `free()` or close its session. |
| `instantQuery()` and `queryRange()` | Send one request to an explicit endpoint. |
| `createClient()` | Reuse connection settings for queries, metadata and writes. Close the client when finished. |

Choose the same dialect for `open()` and `createClient()`. For queries and metadata, a live `Query` renders in its original session. The client sends that text even if the target uses the other dialect. For example, a MetricsQL handle for `up default 0` reaches a Prometheus server unchanged and can fail there. Saved strings also pass through unchanged. To check a rule for another backend, parse it in a session for that backend first.

## How to read a call

A method such as `.rate("5m")` is part of the SDK. For a query-language function such as `increase`, use `Q.function("increase", metric.range("5m"))`. For an aggregation such as `topk`, use `Q.aggregate("topk", 5, metric)`. The tables show the argument order for each operation. `?` marks an optional argument and `...` means separate positional arguments. The session checks types, dialect and enabled features at compile time. See [language support](language-support.md).

## Run a range query

Group production traffic by job. Each minute in the last hour, compute the five-minute request rate for each instance, then sum those rates. Set the URL to your Prometheus-compatible range endpoint.

```ts
import { open, QueryBuilder as Q, queryRange } from "@metricraft/sdk";

const requests = Q.fromMetric("http_requests_total")
  .whereEq("env", "prod")
  .whereRegex("job", "api|web")
  .rate("5m")
  .sum({ by: ["job"] });

const session = await open("promql");
try {
  const query = session.compile(requests);
  console.log(query.build());
  const url = "http://127.0.0.1:9090/api/v1/query_range";
  console.log(await queryRange(url, query));
} finally {
  session.close();
}
```
