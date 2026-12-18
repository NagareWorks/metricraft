# Browser query handles

This is the documentation site's WASM interface. Build it with `npm run wasm`
from `website/`. The generated `playground-wasm/query.js` and `builder.js` share
one module and the existing Rust expression graph. Load these files from the
same deployment as `_bindings.js` and `builder_bg.wasm`. Both entry points
share an initializer. Await it before using handles.

```js
import init, { Query, ParseError } from "./playground-wasm/query.js";

await init();
const rule = Query.parse("sum(rate(requests_total[5m])) > 100");
try {
  const threshold = rule.atPath([1]);
  try {
    console.log(JSON.parse(threshold.fieldsJson()).value); // 100
  } finally {
    threshold.free();
  }
} finally {
  rule.free();
}
```

Every returned query owns a handle. Call `free()` on each, including every
item from `children()`. Freeing twice is safe. A child survives its parent.
`sharesNode(other)` checks native identity. An empty path shares the root.
Paths are arrays of up to 1024 zero-based unsigned 32-bit integers.

- `nodeKind()`, `valueType()`, `templateRole()` and `referenceName()` read
  local metadata. The last method requires a template reference.
- `fieldsJson({maxItems, maxOutputBytes})` returns schema 1 JSON for one node.
  Defaults are 10,000 items and 1 MiB. Preserve the JSON string when exact
  64-bit integers matter. Invalid UTF-8 matcher bytes use hex fields.
- `Query.parse(text, options)` defaults to PromQL. Pass `mode: "metricsql"`
  for MetricsQL. `validation: "source"` opens editable MetricsQL with the
  [same deferred checks](../../docs/query-parsing.md) as Python. Use
  `renderSource()` to inspect it. `build()` always checks strictly and
  defaults to MetricsQL. `resolve()` explicitly expands MetricsQL WITH.
- Parse options include `maxInputBytes` (1 MiB), `maxTokens` (100,000),
  `maxDepth` (64, maximum 128) and `maxWork` (1,000,000). Resolution
  also accepts `maxWork`. All budgets are positive wasm32 integers.
- Parse, build, source rendering and resolution accept `maxOutputBytes`
  (1 MiB), `maxExpandedNodes` (100,000), `experimentalFunctions` (false)
  and `features` (an array of the same Prometheus flags as in Python).
  Pass options again on each operation. Handles never store policy.
- `ParseError` carries `kind`, `message`, `start` and `end`. Offsets are
  UTF-8 bytes with an exclusive end. A JavaScript string index counts UTF-16
  code units. Other operations throw ordinary errors.
