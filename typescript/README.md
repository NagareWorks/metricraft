# MetriCraft for TypeScript

Local ESM preview for Node and browsers. This package is private and has no registry release.

Use Node 24, npm, Python 3, stable Rust, the `wasm32-unknown-unknown` target and
`cargo install wasm-bindgen-cli --version 0.2.122 --locked`. In `typescript/` run
`npm ci`, `npm run build` and `npm pack`. Install the resulting file from your app
with `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`.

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
lexicographically against the original tree. The SDK accepts a complete query
in the default grammar. Only float instant-vector responses are supported.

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
- The harness counts WASM function calls for each phase separately, including
  the binding helpers for memory and stack management. It does not read the UI.
- With the documentation preview running, use `node tests/docs.mjs http://127.0.0.1:4321/metricraft/` to check SDK navigation and legacy links in Chrome.
