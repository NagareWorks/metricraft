// Browser interface to the generated bindings. No parsing or rendering in JS.
import { NativeEdits, NativeQuery } from "./builder.js";
export { default, initSync } from "./builder.js";

const flags = new Map([
  ["promql-experimental-functions", 1],
  ["promql-duration-expr", 2],
  ["promql-extended-range-selectors", 4],
  ["promql-binop-fill-modifiers", 8],
  ["promql-unquoted-utf8-names", 16],
]);
const buildKeys = [
  "features",
  "experimentalFunctions",
  "maxOutputBytes",
  "maxExpandedNodes",
];
const parseKeys = [
  ...buildKeys,
  "mode",
  "validation",
  "maxInputBytes",
  "maxTokens",
  "maxDepth",
  "maxWork",
];

function unsigned(value, name, min = 1) {
  if (!Number.isInteger(value) || value < min || value > 0xffffffff)
    throw new RangeError(`${name} must be an integer in ${min}..4294967295`);
  return value;
}

function options(input, keys, defaultMode = "metricsql") {
  if (
    !input ||
    typeof input !== "object" ||
    ![Object.prototype, null].includes(Object.getPrototypeOf(input))
  )
    throw new TypeError("Expected an options object");
  const out = Object.create(null);
  let mode = defaultMode,
    validation = "strict",
    bits = 0;
  for (const [key, value] of Object.entries(input)) {
    if (!keys.includes(key)) throw new TypeError("Unexpected option: " + key);
    if (key === "mode") mode = value;
    else if (key === "validation") validation = value;
    else if (key === "experimentalFunctions") {
      if (typeof value !== "boolean")
        throw new TypeError("experimentalFunctions must be a boolean");
      if (value) bits |= 1;
    } else if (key === "features") {
      if (!Array.isArray(value))
        throw new TypeError("features must be an array");
      for (const feature of value) {
        if (!flags.has(feature)) throw new TypeError("Unknown query feature");
        bits |= flags.get(feature);
      }
    } else out[key] = unsigned(value, key);
  }
  if (mode !== "promql" && mode !== "metricsql")
    throw new TypeError("Unknown query mode");
  if (validation !== "strict" && validation !== "source")
    throw new TypeError("Unknown validation mode");
  if (validation === "source" && mode !== "metricsql")
    throw new TypeError("Source validation requires MetricsQL");
  return {
    vm: mode === "metricsql",
    source: validation === "source",
    limits: out,
    json: JSON.stringify({ ...out, flags: bits }),
  };
}

function indexes(path) {
  if (!Array.isArray(path)) throw new TypeError("Expected a path array");
  if (path.length > 1024) throw new RangeError("AST path exceeds 1024 steps");
  const result = new Uint32Array(path.length);
  for (let i = 0; i < result.length; ++i)
    result[i] = unsigned(path[i], "child index", 0);
  return result;
}

export class ParseError extends Error {
  constructor({ message, kind, start, end }) {
    super(message);
    this.name = "ParseError";
    this.kind = kind;
    this.start = start;
    this.end = end;
  }
}

const owned = Symbol("owned");

export class Query {
  #node;

  constructor(key, node) {
    if (key !== owned) throw new TypeError("Use Query.parse()");
    this.#node = node;
  }

  static parse(text, input = {}) {
    if (typeof text !== "string")
      throw new TypeError("Expected a query string");
    const { vm, source, limits, json } = options(input, parseKeys, "promql");
    // Reject oversized strings before copying into WASM. Rust checks exact UTF-8 bytes.
    if (text.length > (limits.maxInputBytes ?? 1048576))
      throw new ParseError({
        kind: "limit",
        start: 0,
        end: 0,
        message: "input byte limit exceeded at bytes 0..0",
      });
    if (/[\uD800-\uDFFF]/u.test(text))
      throw new TypeError("Expected a well-formed Unicode query string");
    try {
      return new Query(owned, NativeQuery.parse(text, vm, source, json));
    } catch (error) {
      if (typeof error === "string") throw new ParseError(JSON.parse(error));
      throw error;
    }
  }

  #live() {
    if (!this.#node) throw new Error("Query has been freed");
    return this.#node;
  }

  free() {
    this.#node?.free();
    this.#node = undefined;
  }

  nodeKind() {
    return this.#live().node_kind();
  }
  valueType() {
    return this.#live().value_type();
  }
  templateRole() {
    return this.#live().template_role();
  }
  referenceName() {
    return JSON.parse(this.#live().reference_name_json());
  }
  fieldsJson(input = {}) {
    const { limits } = options(input, ["maxOutputBytes", "maxItems"]);
    return this.#live().fields_json(
      limits.maxOutputBytes ?? 1048576,
      limits.maxItems ?? 10000,
    );
  }
  children() {
    return this.#live()
      .children()
      .map((node) => new Query(owned, node));
  }
  atPath(path) {
    const checked = indexes(path);
    return new Query(owned, this.#live().at_path(checked));
  }
  replaceAt(path, replacement, input = {}) {
    const { vm, source, json } = options(input, [
      ...buildKeys,
      "mode",
      "validation",
    ]);
    const checked = indexes(path);
    return new Query(
      owned,
      this.#live().replace_at(checked, replacement.#live(), vm, source, json),
    );
  }

  replaceMany(edits, input = {}) {
    if (!Array.isArray(edits))
      throw new TypeError("Expected an array of edits");
    const { vm, source, json } = options(input, [
      ...buildKeys,
      "mode",
      "validation",
      "maxWork",
    ]);
    this.#live();
    const count = edits.length;
    const batch = NativeEdits.create(json);
    try {
      for (let i = 0; i < count; ++i) {
        const { path, replacement } = edits[i];
        batch.add(indexes(path), replacement.#live());
      }
      return new Query(owned, batch.apply(this.#live(), vm, source));
    } finally {
      batch.free();
    }
  }

  sharesNode(other) {
    return this.#live().shares_node(other.#live());
  }
  build(input = {}) {
    const { vm, json } = options(input, [...buildKeys, "mode"]);
    return this.#live().build(vm, json);
  }
  renderSource(input = {}) {
    const { json } = options(input, buildKeys);
    return this.#live().render_source(json);
  }
  resolve(input = {}) {
    const { json } = options(input, [...buildKeys, "maxWork"]);
    return new Query(owned, this.#live().resolve(json));
  }
}
