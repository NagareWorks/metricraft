import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import init, { ParseError, Query } from "../public/playground-wasm/query.js";

import initBuilder, { initSync } from "../public/playground-wasm/builder.js";

const bytes = readFileSync(
  new URL("../public/playground-wasm/builder_bg.wasm", import.meta.url),
);
await assert.rejects(init({ module_or_path: new Uint8Array(1) }));
const first = init({ module_or_path: bytes });
const second = initBuilder({ module_or_path: bytes });
assert.throws(() => initSync({ module: bytes }), /in progress/);
const instance = await Promise.race([first, second]);
const early = Query.parse("up");
await Promise.all([first, second]);

test("both entry points share an instance even after failed initialization", () => {
  assert.equal(first, second);
  assert.equal(instance, initSync({ module: bytes }));
  assert.equal(early.build(), "up");
  early.free();
});

const prom = { mode: "promql" };
const vm = { mode: "metricsql" };
const source = { ...vm, validation: "source" };

test("real WASM owners survive parent disposal without copying the graph", () => {
  const root = Query.parse(
    'sum by(job)(rate(requests_total{job="api"}[5m])) > 100',
  );
  const [left, right] = root.children();
  const alias = root.atPath([0]);
  const selector = root.atPath([0, 0, 0, 0]);
  assert.equal(root.nodeKind(), "binary");
  assert.equal(root.valueType(), "instant");
  assert.equal(JSON.parse(root.fieldsJson({ maxItems: 1 })).operator, ">");
  assert.equal(JSON.parse(right.fieldsJson()).value, 100);
  assert.equal(JSON.parse(selector.fieldsJson()).matchers[0].value, "api");
  assert.throws(() => selector.fieldsJson({ maxItems: 1 }), /max_items/);
  assert.throws(
    () => selector.fieldsJson({ maxOutputBytes: 1 }),
    /max_output_bytes/,
  );
  assert.equal(left.sharesNode(alias), true);
  assert.equal(left.sharesNode(right), false);
  root.free();
  root.free();
  assert.throws(() => root.children(), /freed/);
  assert.throws(() => alias.sharesNode(root), /freed/);
  assert.match(left.build(prom), /requests_total/);
  for (const handle of [alias, left, right, selector]) handle.free();
});

test("WITH source, strict validation and explicit resolution use the same Rust graph", () => {
  const invalid = "topk(3,up,down)";
  assert.throws(() => Query.parse(invalid, vm), ParseError);
  const draft = Query.parse(invalid, source);
  assert.match(draft.renderSource(), /topk/);
  assert.throws(() => draft.build());
  draft.free();

  const query = Query.parse("WITH (x=up) x+x", vm);
  const reference = query.atPath([1, 0]);
  assert.equal(query.templateRole(), "with");
  assert.equal(reference.referenceName(), "x");
  assert.equal(reference.templateRole(), "value");
  assert.throws(() => query.resolve({ maxWork: 1 }));
  const resolved = query.resolve();
  query.free();
  assert.equal(resolved.build(), "(up + up)");
  const [a, b] = resolved.children();
  assert.ok(a.sharesNode(b));
  for (const node of [a, b, resolved, reference]) node.free();
});

test("parse errors preserve UTF-8 byte ranges and options cannot silently coerce", () => {
  const prefix = 'up{job="北京"} + ';
  assert.throws(
    () => Query.parse(prefix + ")"),
    (e) =>
      e instanceof ParseError &&
      e.kind === "syntax" &&
      e.start === Buffer.byteLength(prefix) &&
      e.end === e.start + 1,
  );
  assert.throws(
    () => Query.parse("abc\ud800", { maxInputBytes: 2 }),
    (e) => e instanceof ParseError && e.kind === "limit",
  );
  for (const text of [null, true, {}, "\ud800"])
    assert.throws(() => Query.parse(text), TypeError);
  assert.throws(() => Query.parse("up\0 + 1"), ParseError);
  for (const opts of [
    { mode: "sql" },
    { validation: "source" },
    { features: "bad" },
    { features: ["bad"] },
    { maxTokens: 0 },
    { maxWork: true },
    { maxInputBytes: 2 ** 32 },
    { maxDepth: 1.5 },
    { unknown: 0 },
  ])
    assert.throws(() => Query.parse("up", opts));
  for (const opts of [
    { maxInputBytes: 2 },
    { maxTokens: 1 },
    { maxDepth: 129 },
    { maxWork: 1 },
    { maxOutputBytes: 1 },
    { maxExpandedNodes: 1 },
  ])
    assert.throws(
      () => Query.parse("up + 1", opts),
      (e) => e instanceof ParseError && e.kind === "limit",
    );
  const query = Query.parse("up");
  for (const path of [
    [-1],
    [false],
    [1.1],
    [2 ** 32],
    Array(1025).fill(0),
    [0],
  ])
    assert.throws(() => query.atPath(path));
  assert.equal(query.build(), "up");
  query.free();
});

test("experimental features must be explicitly enabled on each operation", () => {
  const rule = "up + fill_left(0) down";
  const opts = { ...prom, features: ["promql-binop-fill-modifiers"] };
  assert.throws(() => Query.parse(rule), ParseError);
  const query = Query.parse(rule, opts);
  assert.throws(() => query.build(prom));
  assert.match(query.build(opts), /fill_left/);
  query.free();
});
