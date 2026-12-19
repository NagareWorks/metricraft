# TypeScript API

**Local preview.** Build the tarball in this checkout. It includes the WASM binary. The SDK is not published on npm.

```sh
cd typescript
npm ci
npm run build
npm pack
```

In your app, run `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`. See the [build requirements](../typescript/README.md) for the Rust and Node tools. Use ESM. Serve the package's JS and WASM files together over HTTP in a browser.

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
