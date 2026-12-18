import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import init, { Query, ParseError } from "../public/playground-wasm/query.js";

await init({
  module_or_path: readFileSync(
    new URL("../public/playground-wasm/builder_bg.wasm", import.meta.url),
  ),
});

const cases = [
  ["promql", "sum(rate(requests_total[5m])) > 100", [1], "250"],
  ["promql", 'up{job="北京"} + )'],
  ["promql", "up > 0", [1], "down"],
  ["metricsql", "WITH (x=up) x + x", [0], "down"],
  ["metricsql", "WITH (x=up) down", [1], "x"],
  ["metricsql", "topk(3,up,down)"],
];
const python = spawnSync(
  process.env.PYTHON || "python",
  [
    "-X",
    "utf8",
    "-c",
    `
import json, sys
from metricraft import QueryBuilder as Q, ParseError

def evaluate(mode, text, path=None, value=None):
    try:
        root = Q.parse(text, mode)
    except ParseError as exc:
        return [exc.kind, exc.start, exc.end]
    replacement = Q.parse(value, mode)
    def render(edit):
        try:
            return edit().build(mode)
        except ValueError:
            return None
    return [
        render(lambda: root.replace_at(path, replacement, mode)),
        render(lambda: root.rewrite(lambda occ: replacement if list(occ.path) == path else None, mode)),
        root.build(mode),
    ]

json.dump([evaluate(*case) for case in json.load(sys.stdin)], sys.stdout)
`,
  ],
  { input: JSON.stringify(cases), encoding: "utf8" },
);
if (python.status !== 0) throw new Error(python.stderr || String(python.error));

function evaluate([mode, text, path, value]) {
  const options = { mode };
  let root;
  try {
    root = Query.parse(text, options);
  } catch (e) {
    if (e instanceof ParseError) return [e.kind, e.start, e.end];
    throw e;
  }
  const replacement = Query.parse(value, options);
  function render(edit) {
    let edited;
    try {
      edited = edit();
      return edited.build(options);
    } catch (e) {
      if (e.constructor !== Error) throw e;
      return null;
    } finally {
      edited?.free();
    }
  }
  try {
    return [
      render(() => root.replaceAt(path, replacement, options)),
      render(() => root.replaceMany([{ path, replacement }], options)),
      root.build(options),
    ];
  } finally {
    root.free();
    replacement.free();
  }
}

assert.deepEqual(cases.map(evaluate), JSON.parse(python.stdout));
console.log(
  "Python and WASM parsing and edits agree on",
  cases.length,
  "cases",
);
