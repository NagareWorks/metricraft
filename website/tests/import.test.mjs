import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { RE2JS } from "re2js";
import init, { ParseError, Query } from "../public/playground-wasm/query.js";
import { build_query } from "../public/playground-wasm/builder.js";
import { importQuery } from "../src/playground/import.ts";
import { fixture, initialPlan } from "../src/playground/model.ts";
import { evaluate } from "../src/playground/evaluate.ts";
import { cases } from "./cases.mjs";

await init({
  module_or_path: readFileSync(
    new URL("../public/playground-wasm/builder_bg.wasm", import.meta.url),
  ),
});
const load = (text, mode = "promql") =>
  importQuery(text, mode, Query.parse, build_query);
const render = (plan) => build_query(JSON.stringify(plan));

test("all playground examples can be reopened without changing the query", () => {
  for (const { plan } of cases()) {
    const text = render(plan);
    const loaded = load(text);
    assert.ok(loaded, text);
    assert.equal(render(loaded), text);
  }
});

test("only windows normalize, even when the same duration appears in a label", () => {
  const plan = load(
    'sum without(instance) (rate(requests_total{region!~"us|eu",job="5m30s"}[5m30s])) * 100 > -2',
  );
  assert.equal(plan.window, 330);
  assert.equal(plan.grouping, "without");
  assert.deepEqual(plan.labels, ["instance"]);
  assert.deepEqual(plan.matchers, [
    { op: "!~", label: "region", value: "us|eu" },
    { op: "=", label: "job", value: "5m30s" },
  ]);
  assert.equal(plan.threshold, -2);
  assert.equal(load("rate(x[1h])").window, 3600);
  assert.equal(load("increase(x[15000ms])").window, 15);
});

test("valid queries outside form controls stay in the source editor", () => {
  for (const text of [
    "up + down",
    "up > bool 2",
    "sum(rate(x[1m] offset 1m))",
    "up @ 10",
    "up + on(job) down",
    "abs(up)",
    "up > NaN",
    "up > -0",
    "2 ^ up",
    "rate(up[500ms])",
    "rate(up[61m])",
    'up{job="line\\nbreak"}',
    'up{job="\\xff"}',
    'up{job="' + "x".repeat(257) + '"}',
    "up{" +
      Array.from({ length: 13 }, (_, i) => "a" + i + '="b"').join(",") +
      "}",
    "up" + " + 1".repeat(12),
  ])
    assert.equal(load(text), undefined, text);
  assert.equal(load("WITH (x=up) x + x", "metricsql"), undefined);
  assert.equal(load("up", "metricsql"), undefined);
  assert.equal(
    importQuery("up", "promql", Query.parse, () => "down"),
    undefined,
  );
});

test("syntax and budget errors are distinct from unsupported form shapes", () => {
  assert.throws(
    () => load('up{job="北京"} + )'),
    (e) => e instanceof ParseError && e.kind === "syntax",
  );
  assert.throws(
    () => load("a".repeat(16385)),
    (e) => e instanceof ParseError && e.kind === "limit",
  );
});

test("over-limit filters stay in source without compiling any local regexes", (t) => {
  const selector = (n) =>
    "up{" +
    Array.from({ length: n }, (_, i) => "a" + i + '=~"api.*"').join(",") +
    "}";
  const compile = t.mock.method(RE2JS, "compile");
  assert.equal(
    importQuery(selector(13), "promql", Query.parse, () =>
      assert.fail("over-limit plan reached builder"),
    ),
    undefined,
  );
  assert.equal(compile.mock.callCount(), 0);
  assert.equal(load(selector(12)).matchers.length, 12);
  assert.equal(compile.mock.callCount(), 12);
});

test("the first query reopens with the documented sample results", () => {
  const query = (page) => {
    const markdown = readFileSync(
      new URL(`../../docs/${page}.md`, import.meta.url),
      "utf8",
    );
    return markdown.match(/\x60{3}promql\r?\n([^\r\n]+)/)[1];
  };
  const text = query("getting-started");
  assert.equal(query("playground"), text);
  const plan = load(text);
  const samples = fixture();
  assert.deepEqual(
    evaluate(plan, samples, 600),
    evaluate(initialPlan, samples, 600),
  );
  const filtered = { ...plan, comparison: ">", threshold: 2 };
  const [api, worker] = evaluate(plan, samples, 600);
  assert.equal(worker.value, 1);
  assert.equal(api.value.toFixed(2), "4.78");
  assert.deepEqual(evaluate(filtered, samples, 600), [api]);
  assert.equal(evaluate({ ...filtered, window: 60 }, samples, 600)[0].value, 5);
});
