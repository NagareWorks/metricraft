// Extract declarations from the Go AST. No native SDK or server is needed.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { categories, params, purpose } from "./go-descriptions.mjs";

const entries = JSON.parse(
  execFileSync("go", ["run", "scripts/go-api.go"], {
    cwd: fileURLToPath(new URL("../", import.meta.url)),
    encoding: "utf8",
  }),
);
const exported = new Map();
for (const entry of entries) {
  const key =
    entry.Group === "metricraft" ? entry.Name : entry.Group + "." + entry.Name;
  assert.ok(!exported.has(key), "Duplicate Go declaration: " + key);
  exported.set(key, entry);
}
const names = Object.values(categories)
  .flatMap((keys) => keys.split(" "))
  .sort();
assert.deepEqual(
  names,
  [...exported.keys()].sort(),
  "Check Go categories against the exported declarations",
);
assert.deepEqual(
  names,
  Object.keys(purpose).sort(),
  "Check Go descriptions against the exported declarations",
);

const examples = {
  Metric: 'mc.Metric("http_requests_total").Match("job", "=", "api")',
  Selector: 'mc.Selector().Match("job", "=~", "api|web")',
  "Builder.Build":
    'text, err := mc.Metric("up").GT(mc.Number(0)).Build(mc.PromQL)',
  "Builder.Rate": 'mc.Metric("requests_total").Range("5m").Rate()',
  "Builder.Subquery": 'mc.Metric("up").Sum().Subquery("1h", "5m")',
  "Builder.At": 'mc.Metric("up").At("end").Offset("1m")',
  "Builder.Binary": 'mc.Metric("up").Binary("!=", mc.Number(0)).Bool()',
  "Builder.On": 'mc.Metric("errors").Div(mc.Metric("requests")).On("job")',
  "Builder.Sum": 'mc.Metric("up").Sum().By("job")',
  Aggregate: 'mc.Aggregate("topk", mc.Number(5), mc.Metric("up"))',
  Call: 'mc.Call("clamp_min", mc.Metric("queue_depth"), mc.Number(0))',
  "Builder.With":
    'mc.Ref("x", mc.Instant).With(mc.Binding{Name: "x", Body: mc.Metric("up")})',
  "Query.Find": 'paths, err := q.Find(mc.Filter{Kind: "selector", Name: "up"})',
  "Query.ReplaceAt": "updated, err := q.ReplaceAt(mc.Path{1}, threshold)",
};
const notes = {
  "Builder.Fill": [
    "For PromQL, enable Options.BinaryFillModifiers and the server feature. MetricsQL supports Fill without this flag.",
    "使用 PromQL 时，需要开启 Options.BinaryFillModifiers 和服务器上的对应特性。MetricsQL 可以直接使用 Fill。",
  ],
};
for (const [index, locale] of ["en", "zh"].entries()) {
  const groups = new Map();
  const local = (pair, key) => {
    assert.ok(pair?.[index], "Missing Go description: " + key);
    return pair[index];
  };
  for (const [category, keys] of Object.entries(categories)) {
    for (const key of keys.split(" ")) {
      const e = exported.get(key);
      const doc = purpose[key];
      const summary = Array.isArray(doc)
        ? local(doc, key)
        : index
          ? doc
          : e.Doc.trim().replaceAll("\n", " ");
      assert.ok(summary, "Missing Go summary: " + key);
      const parameters = (e.Members ?? []).map(
        ({ Name: name, Type: type }) => ({
          name,
          type,
          display: name,
          default: null,
          description: local(
            params[key + "." + name] ?? params[name],
            key + "." + name,
          ),
        }),
      );
      if (!groups.has(e.Group)) groups.set(e.Group, []);
      groups.get(e.Group).push({
        name: e.Name,
        id: "go-" + key.toLowerCase().replace(".", "-"),
        category,
        parameters,
        fields: e.Fields,
        signature: e.Signature,
        purpose: summary,
        source: e.Source,
        line: e.Line,
        returns: e.Result,
        badges: category === "templates" ? ["vm_only"] : [],
        notes: notes[key]?.[index] ?? "",
        example: examples[key] ?? "",
      });
    }
  }
  writeFileSync(
    new URL("../.generated/go." + locale + ".json", import.meta.url),
    JSON.stringify([...groups].map(([name, methods]) => ({ name, methods }))),
  );
}
console.log("Checked " + entries.length + " Go API entries in both languages.");
