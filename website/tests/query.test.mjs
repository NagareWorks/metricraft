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

test("edits retain borrowed leaves and share untouched ancestors' siblings", () => {
  const rule = Query.parse("up > 100");
  const left = rule.atPath([0]);
  const limit = Query.parse("250");
  const revised = rule.replaceAt([1], limit, prom);
  const [retained, inserted] = revised.children();
  assert.ok(left.sharesNode(retained));
  assert.ok(limit.sharesNode(inserted));
  const same = rule.replaceAt([0], left, prom);
  const empty = rule.replaceMany([], prom);
  assert.ok(same.sharesNode(rule) && empty.sharesNode(rule));
  const root = rule.replaceMany([{ path: [], replacement: limit }], prom);
  assert.ok(root.sharesNode(limit));
  assert.throws(() => rule.replaceAt([0], limit, prom));
  assert.throws(() =>
    rule.replaceAt([1], limit, { ...prom, maxOutputBytes: 2 }),
  );
  assert.equal(rule.build(prom), "(up > 100)");
  for (const q of [left, limit, root, retained, inserted, same, empty, rule])
    q.free();
  assert.throws(() => revised.replaceAt([0], left), /freed/);
  assert.equal(revised.build(prom), "(up > 250)");
  revised.free();
});

test("ordered edits target original occurrences and preserve all inputs on failure", () => {
  const root = Query.parse("up + down");
  const replacement = Query.parse("other");
  const edit = (...path) => ({ path, replacement });
  const both = [edit(0), edit(1)];
  for (const edits of [
    [edit(1), edit(0)],
    [edit(0), edit(0)],
    [edit(), edit(1)],
    [edit(0), edit(0, 0)],
    [edit(0), edit(2)],
    [edit(0), edit(-1)],
    [edit(0), edit(true)],
    [edit(0), {}],
  ])
    assert.throws(() => root.replaceMany(edits, prom));
  assert.throws(() => root.replaceMany(both, { maxWork: 3 }), /max_work/);
  assert.throws(
    () => root.replaceMany(both, { maxExpandedNodes: 1 }),
    /max_expanded_nodes/,
  );
  assert.throws(
    () => root.replaceMany(both, { maxOutputBytes: 1 }),
    /max_output_bytes/,
  );
  const out = root.replaceMany(both, { ...prom, maxWork: 4 });
  assert.equal(root.build(prom), "(up + down)");
  assert.equal(replacement.build(prom), "other");
  root.free();
  replacement.free();
  assert.equal(out.build(prom), "(other + other)");
  const [a, b] = out.children();
  assert.ok(a.sharesNode(b));
  for (const q of [out, a, b]) q.free();
});

test("edits validate the final dialect and preserve deferred source checks", () => {
  const q = Query.parse("topk(3,up,down)", source);
  const replacement = Query.parse("other");
  const edits = [{ path: [1], replacement }];
  assert.throws(() => q.replaceMany([], vm));
  assert.throws(() => q.replaceMany(edits, vm));
  const single = q.replaceAt([1], replacement, source);
  const batch = q.replaceMany(edits, source);
  assert.match(batch.renderSource(), /other/);
  assert.equal(batch.renderSource(), single.renderSource());
  assert.throws(() => batch.build(vm));
  const flags = { ...prom, features: ["promql-binop-fill-modifiers"] };
  const experimental = Query.parse("up + fill(0) down", flags);
  assert.throws(() => experimental.replaceMany(edits, prom));
  const enabled = experimental.replaceMany(edits, flags);
  assert.match(enabled.build(flags), /other/);
  for (const x of [q, replacement, single, batch, experimental, enabled])
    x.free();
});

test("batch edits require explicit WITH references", () => {
  const root = Query.parse("WITH (x=up) x+down", vm);
  const metric = Query.parse("x");
  const ref = root.atPath([1, 0]);
  const path = [1, 1];
  assert.throws(() => root.replaceMany([{ path, replacement: metric }], vm));
  const edited = root.replaceMany([{ path, replacement: ref }], vm);
  const result = edited.resolve();
  assert.equal(result.build(vm), "(up + up)");
  for (const q of [root, metric, ref, edited, result]) q.free();
});
