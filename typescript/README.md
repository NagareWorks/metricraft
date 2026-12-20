# MetriCraft for TypeScript

Install the ESM package with `npm install @metricraft/sdk`. It includes TypeScript declarations and WebAssembly for Node and browsers.

## Build from source

Use Node 24, npm, Python 3, stable Rust, the `wasm32-unknown-unknown` target and
`cargo install wasm-bindgen-cli --version 0.2.122 --locked`. In `typescript/` run
`npm ci`, `npm run build` and `npm pack`. Install the resulting file from your app
with `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`.

## Build a range query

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

The builder records immutable steps. Reuse a branch with
`requests.div(2).add(requests).gt(1)`. Each distinct step is encoded once per
compile, including shared branches. One WASM operation builds the Rust graph
and returns its handle and rendered text. The client reuses that text.
A compiled query supports the same edits as a parsed one.

## Call a function or aggregation

Pass arguments in query order. Strings become quoted literals. Use a builder for each
expression. This example calculates the 95th percentile of request durations per job.

```ts
import { open, QueryBuilder as Q } from "@metricraft/sdk";

const buckets = Q.fromMetric("http_request_duration_seconds_bucket");
const rates = Q.function("rate", buckets.range("5m"));
const grouped = Q.aggregate("sum", rates).by("job", "le");
const latency = Q.function("histogram_quantile", 0.95, grouped);
const session = await open("promql");
try {
  console.log(session.compile(latency).build());
} finally {
  session.close();
}
```

The Rust core checks names, argument types, arity and dialect when you compile.
For experimental PromQL, pass the server's enabled features to
`open("promql", { features: ["promql-experimental-functions"] })`.
The same settings apply to parsing and editing for the lifetime of the session.

## Edit a saved query

```ts
import { open, instantQuery } from "@metricraft/sdk";

const session = await open("promql");
try {
  const original = session.parse('sum by (job) (mc_temperature{job="api"}) * 2 > 50');
  const edited = original.replaceMany([
    { path: [0, 1], replacement: session.parse("3") },
    { path: [1], replacement: session.parse("75") },
  ]);
  const saved = edited.build();
  console.log(saved);
  const query = session.parse(saved);
  console.log(await instantQuery("http://127.0.0.1:9090/api/v1/query", query));
} finally {
  session.close();
}
```

For MetricsQL use `open("metricsql")`. With
`WITH (factor=2, floor=50) sum by (job) (mc_temperature{job="api"}) * factor > floor`
the two binding values are at `[0]` and `[1]`. Paths are zero-based and sorted
lexicographically against the original tree. The shorthand functions `instantQuery` and `queryRange` accept float vectors and
float matrices respectively.

## Find matching nodes and query the result

Use `find` to inspect every matching path. If the replacement is the same at
each location, `rewrite` does the search and edit in one Rust call. Pass
`true` to replace all outermost matches. Use `replaceMany` for distinct
replacements. Unchanged branches retain their original Rust allocations.

```ts
import { createClient, open } from "@metricraft/sdk";

const session = await open("promql");
const client = createClient({ dialect: "promql", url: "http://127.0.0.1:9090" });
try {
  const original = session.parse("sum(up) + count(up)");
  const filter = { kind: "selector", name: "up" };
  console.log(original.find(filter)); // [[0, 0], [1, 0]]
  const updated = original.rewrite(filter, session.parse('up{job="api"}'), true);
  console.log(updated.build(), original.build());
  const { data } = await client.query(updated);
  console.log(data.resultType, data.result);
} finally {
  client.close();
  session.close();
}
```

The async client accepts a live handle or saved text. It preserves scalar,
string, vector and matrix results, including native histogram samples. Use
`queryRange(query, start, end, { step: "1m" })` for a matrix. With no bounds,
it requests the past hour. For a relative or server-local end string, specify
the start as well. Inspect `isPartial` and `warnings` on the response.

Read metadata with `client.labels()`, `client.labelValues("job")` or
`client.series('up{job="api"}')`. VictoriaMetrics also accepts
`client.insert({ query: "worker_count", times: [new Date()], values: [3] })`.
For a cluster, set `url` to vmselect, `accountId` to the tenant number
and `insertUrl` to vminsert for writes. The client sends saved query text
unchanged. Only use trusted text or construct expressions through the SDK.

Keep each session short. All handles stay live until you call `free()` on them
or `close()` on the session. Handles belong to one session. A failed batch
leaves both the original and the replacements usable.

For native browser ESM, serve the installed `dist/` directory over HTTP with
the WASM file beside the JS files. Map `@metricraft/sdk` to the served
`index.js` URL with an import map. Use a same-origin endpoint or enable CORS
on the test backend.

## Verify the package

- `npm run test:pack` packs once, installs offline into two clean apps, checks
  their TypeScript and exercises the public export in Node and headless Chrome.
  Set `CHROME_PATH` if Chrome is outside the default installation.
- `npm test` runs the same checks with isolated loopback servers and the
  repository's test samples. Install the project's Python development dependencies,
  put Prometheus and promtool 3.17.0 on PATH, and point `VICTORIA_METRICS` at
  VictoriaMetrics 1.158.0 (default `victoria-metrics-prod`). Each backend should
  return 60 for the saved rule and 90 after both edits.
  Each range response must contain only api (3/s) and web (5/s), with 61
  samples per job at identical one-minute timestamps.
- For the full local matrix, put Bun and Deno on PATH and run
  `node node_modules/playwright-core/cli.js install firefox webkit`, then
  `npm run test:matrix`. This installs the same archive into six clean apps
  for Node, Bun, Chrome, Deno, Firefox and WebKit. Deno is a smoke target.
- The harness counts WASM function calls for each phase separately, including
  the binding helpers for memory and stack management. It does not read the UI.
- With the documentation preview running, use `node tests/docs.mjs http://127.0.0.1:4321/metricraft/` to check SDK navigation and legacy links in Chrome.
