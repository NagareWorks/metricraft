import { sample, labels } from "./samples.js";
export * from "./client.js";
import init, { NativeSession } from "./builder.js";
import { QueryBuilder, encode } from "./dsl.js";
export { QueryBuilder };

export type Dialect = "promql" | "metricsql";

export interface Edit {
  readonly path: readonly number[];
  readonly replacement: Query;
}

export type Validation = "strict" | "source";
export interface NodeFilter {
  readonly kind?: string;
  readonly valueType?: "instant" | "scalar" | "range" | "string" | "tuple";
  readonly name?: string;
  readonly within?: readonly number[];
}
/** An original AST path (root = []) or a half-open UTF-8 byte span in saved text. */
export type Diagnostic = {
  readonly code: string;
  readonly severity: "error" | "warning";
  readonly reason: string;
} & (
  | { readonly path: readonly number[]; readonly span?: never }
  | { readonly span: readonly [number, number]; readonly path?: never }
);
export interface RuleEdit {
  readonly group: number;
  readonly rule: number;
  readonly replacement: Query;
}

export interface RuleChange {
  readonly group: number;
  readonly rule: number;
  readonly kind: "alert" | "record";
  readonly name: string;
  readonly before: string;
  readonly after: string;
}

export interface RulePreview {
  readonly source: string;
  readonly changes: readonly RuleChange[];
}

export interface RuleFile {
  readonly path: string;
  readonly groups: readonly RuleGroup[];
}

export interface RuleGroup {
  readonly name: string;
  readonly rules: readonly Rule[];
}

export interface Rule {
  readonly kind: "alert" | "record";
  readonly name: string;
  readonly expr: string;
  readonly diagnostics: readonly Diagnostic[];
}

export interface PositionMap {
  readonly source: string;
  readonly positions: readonly {
    kind: string;
    offset_bytes: number;
    length_bytes: number;
  }[];
}

function sourceMode(validation: Validation | undefined) {
  if (validation === undefined || validation === "strict") return false;
  if (validation !== "source")
    throw new TypeError("Expected strict or source validation");
  return true;
}

function filterJSON(filter: NodeFilter) {
  if (!filter || typeof filter !== "object")
    throw new TypeError("Expected a node filter");
  const proto = Object.getPrototypeOf(filter);
  if (
    (proto !== Object.prototype && proto !== null) ||
    Reflect.ownKeys(filter).some(
      (k) =>
        typeof k !== "string" ||
        !["kind", "name", "valueType", "within"].includes(k),
    )
  )
    throw new TypeError("Expected a node filter");
  const { kind, name, valueType, within } = filter;
  const path: number[] = [];
  if (within !== undefined) appendPath(path, within);
  for (const s of [kind, name, valueType])
    if (
      s !== undefined &&
      (typeof s !== "string" ||
        s.length > 1048576 ||
        /[\uD800-\uDFFF]/u.test(s))
    )
      throw new TypeError("Invalid node filter");
  if (
    valueType !== undefined &&
    !["instant", "scalar", "range", "string", "tuple"].includes(valueType)
  )
    throw new TypeError("Unknown value type");
  return JSON.stringify({ kind, name, valueType, within: path });
}

export interface Query {
  nodeKind(): string;
  valueType(): string;
  children(): readonly Query[];
  fields(): Readonly<Record<string, unknown>>;
  diagnose(): readonly Diagnostic[];
  analyze(): Readonly<Record<string, unknown>>;
  toDebugJSON(): string;
  positions(source?: string): PositionMap;
  validate(): string;
  find(filter: NodeFilter): readonly (readonly number[])[];
  rewrite(
    filter: NodeFilter,
    replacement: Query,
    allMatches?: boolean,
    validation?: Validation,
  ): Query;
  replaceAt(
    path: readonly number[],
    replacement: Query,
    validation?: Validation,
  ): Query;
  renderSource(): string;
  resolve(): Query;
  build(): string;
  atPath(path: readonly number[]): Query;
  sharesNode(other: Query): boolean;
  replaceMany(edits: readonly Edit[], validation?: Validation): Query;
  free(): void;
}

export interface Session {
  inspectRules(path: string, source: string): RuleFile;
  previewRules(path: string, source: string, edits: readonly RuleEdit[]): RulePreview;
  diagnose(text: string): readonly Diagnostic[];
  parse(text: string): Query;
  parseSource(text: string): Query;
  compile(builder: QueryBuilder): Query;
  close(): void;
}

export class ParseError extends SyntaxError {
  constructor(
    message: string,
    readonly kind: string,
    readonly start: number,
    readonly end: number,
  ) {
    super(message);
    this.name = "ParseError";
  }
}

// Reject invalid JS values before Uint32Array can truncate or wrap them.
function appendPath(words: number[], path: readonly number[]) {
  if (!Array.isArray(path)) throw new TypeError("Expected a path array");
  const depth = path.length;
  if (depth > 1024) throw new RangeError("Path exceeds 1024 steps");
  for (let i = 0; i < depth; i++) {
    const index = path[i];
    if (!Number.isInteger(index) || index < 0 || index > 0xffffffff)
      throw new RangeError("Expected an unsigned 32-bit child index");
    words.push(index);
  }
}

let loading: Promise<unknown> | undefined;
async function load() {
  const url = new URL("./builder_bg.wasm", import.meta.url);
  if (url.protocol === "file:") {
    const { readFile } = await import("node:fs/promises");
    return init({ module_or_path: await readFile(url) });
  }
  return init({ module_or_path: url });
}

export type Feature =
  | "promql-experimental-functions"
  | "promql-duration-expr"
  | "promql-extended-range-selectors"
  | "promql-unquoted-utf8-names"
  | "promql-binop-fill-modifiers";

export interface SessionOptions {
  readonly maxInputBytes?: number;
  readonly maxTokens?: number;
  readonly maxDepth?: number;
  readonly maxWork?: number;
  readonly maxExpandedNodes?: number;
  readonly maxOutputBytes?: number;
  readonly features?: readonly Feature[];
}

function optionsJSON(options: SessionOptions | undefined): string {
  if (
    options !== undefined &&
    (options === null || typeof options !== "object" || Array.isArray(options))
  )
    throw new TypeError("Expected session options");
  const features = options?.features;
  if (features !== undefined && !Array.isArray(features))
    throw new TypeError("Expected a feature list");
  let flags = 0;
  for (const f of features ?? []) {
    switch (f) {
      case "promql-experimental-functions":
        flags |= 1;
        break;
      case "promql-duration-expr":
        flags |= 2;
        break;
      case "promql-extended-range-selectors":
        flags |= 4;
        break;
      case "promql-unquoted-utf8-names":
        flags |= 16;
        break;
      case "promql-binop-fill-modifiers":
        flags |= 8;
        break;
      default:
        throw new TypeError("Unknown query feature");
    }
  }
  const limits = {
    maxInputBytes: 1048576,
    maxTokens: 100000,
    maxDepth: 128,
    maxWork: 1000000,
    maxExpandedNodes: 100000,
    maxOutputBytes: 1048576,
  };
  const values: Record<string, number> = { flags };
  for (const key of Object.keys(limits) as (keyof typeof limits)[]) {
    const value = options?.[key];
    if (value === undefined) continue;
    if (!Number.isInteger(value) || value < 1 || value > limits[key])
      throw new RangeError("Invalid " + key);
    values[key] = value;
  }
  return JSON.stringify(values);
}

/** Start a short-lived editing session with an explicit, fixed dialect. */
export async function open(
  dialect: Dialect,
  options?: SessionOptions,
): Promise<Session> {
  if (dialect !== "promql" && dialect !== "metricsql")
    throw new TypeError("Expected promql or metricsql");
  const settings = optionsJSON(options);
  await (loading ??= load().catch((error) => {
    loading = undefined;
    throw error;
  }));

  let store: NativeSession | undefined = new NativeSession(
    dialect === "metricsql",
    settings,
  );
  function live() {
    if (!store) throw new Error("Session closed");
    return store;
  }

  // The private field brand belongs to this session, even for two sessions
  // of the same dialect. IDs never escape through the public interface.
  let rendered = new WeakMap<Query, string>();
  const owner = Symbol();
  class Handle implements Query {
    #id: number;

    constructor(key: symbol, id: number) {
      if (key !== owner) throw new TypeError("Use session.parse()");
      this.#id = id;
    }

    static #read(query: Query): number {
      if (!(query instanceof Handle))
        throw new TypeError("Expected a query from this session");
      if (!query.#id) throw new Error("Query freed");
      return query.#id;
    }

    static previewRules(path: string, source: string, edits: readonly RuleEdit[]): RulePreview {
      checkRules(path, source);
      if (!Array.isArray(edits)) throw new TypeError("Expected a rule edit array");
      const count = edits.length;
      if (count > 100_000) throw new RangeError("Too many rule edits");
      const words = new Uint32Array(count * 3);
      for (let i = 0; i < count; i++) {
        const { group, rule, replacement } = edits[i];
        for (const index of [group, rule])
          if (!Number.isInteger(index) || index < 0 || index > 0xffffffff)
            throw new RangeError("Expected an unsigned 32-bit rule index");
        words[3 * i] = group;
        words[3 * i + 1] = rule;
        words[3 * i + 2] = Handle.#read(replacement);
      }
      return JSON.parse(live().preview_rules(path, source, words));
    }

    nodeKind() {
      return live().node_kind(Handle.#read(this));
    }
    valueType() {
      return live().value_type(Handle.#read(this));
    }
    children() {
      return Array.from(
        live().children(Handle.#read(this)),
        (id) => new Handle(owner, id),
      );
    }
    fields() {
      return JSON.parse(live().fields(Handle.#read(this)));
    }
    diagnose(): readonly Diagnostic[] {
      return JSON.parse(live().diagnose(Handle.#read(this)));
    }
    analyze() {
      return JSON.parse(live().inspect(Handle.#read(this), true));
    }
    toDebugJSON() {
      return live().inspect(Handle.#read(this), false);
    }
    positions(source?: string): PositionMap {
      const map: PositionMap = JSON.parse(live().positions(Handle.#read(this)));
      if (source !== undefined && map.source !== source)
        throw new RangeError("Source differs from rendered query");
      return map;
    }
    validate(): string {
      const session = live(),
        id = Handle.#read(this);
      return rendered.has(this) ? "" : session.validate(id);
    }
    find(filter: NodeFilter) {
      const json = filterJSON(filter);
      const flat = live().find(Handle.#read(this), json);
      const paths: number[][] = [];
      for (let i = 0; i < flat.length; ) {
        const count = flat[i++];
        paths.push(Array.from(flat.subarray(i, i + count)));
        i += count;
      }
      return paths;
    }
    rewrite(
      filter: NodeFilter,
      replacement: Query,
      allMatches = false,
      validation?: Validation,
    ): Query {
      if (typeof allMatches !== "boolean")
        throw new TypeError("Expected a boolean");
      const json = filterJSON(filter);
      return new Handle(
        owner,
        live().rewrite(
          Handle.#read(this),
          json,
          Handle.#read(replacement),
          allMatches,
          sourceMode(validation),
        ),
      );
    }
    replaceAt(
      path: readonly number[],
      replacement: Query,
      validation?: Validation,
    ): Query {
      return this.replaceMany([{ path, replacement }], validation);
    }
    renderSource() {
      return live().render_source(Handle.#read(this));
    }
    resolve() {
      return new Handle(owner, live().resolve(Handle.#read(this)));
    }

    build() {
      const session = live();
      const id = Handle.#read(this);
      return rendered.get(this) ?? session.build(id);
    }

    atPath(path: readonly number[]): Query {
      const words: number[] = [];
      appendPath(words, path);
      return new Handle(
        owner,
        live().at_path(Handle.#read(this), new Uint32Array(words)),
      );
    }

    sharesNode(other: Query) {
      return live().shares_node(Handle.#read(this), Handle.#read(other));
    }

    replaceMany(edits: readonly Edit[], validation?: Validation): Query {
      if (!Array.isArray(edits)) throw new TypeError("Expected an edit array");
      const count = edits.length;
      if (count > 100_000) throw new RangeError("Too many edits");
      const words: number[] = [];
      for (let i = 0; i < count; i++) {
        const { path, replacement } = edits[i];
        const header = words.length;
        words.push(Handle.#read(replacement), 0);
        appendPath(words, path);
        words[header + 1] = words.length - header - 2;
        if (words.length - (i + 1) > 1_000_000)
          throw new RangeError("Edit work limit exceeded");
      }
      return new Handle(
        owner,
        live().replace_many(
          Handle.#read(this),
          new Uint32Array(words),
          sourceMode(validation),
        ),
      );
    }

    free() {
      if (this.#id) store?.release(this.#id);
      rendered.delete(this);
      this.#id = 0;
    }
  }

  function checkRules(path: string, source: string) {
    for (const value of [path, source]) {
      if (typeof value !== "string" || /[\uD800-\uDFFF]/u.test(value))
        throw new TypeError("Expected well-formed rule path and YAML strings");
      if (value.length > 8 * 1024 * 1024)
        throw new RangeError("Rule path or YAML exceeds 8 MiB");
    }
  }

  function checkText(text: string) {
    if (typeof text !== "string")
      throw new TypeError("Expected a query string");
    if (text.length > 1_048_576)
      throw new ParseError("Input byte limit exceeded", "limit", 0, 0);
    if (/[\uD800-\uDFFF]/u.test(text))
      throw new TypeError("Expected a well-formed query string");
  }

  function readQuery(text: string, source: boolean) {
    checkText(text);
    try {
      return new Handle(owner, live().parse(text, source));
    } catch (error) {
      if (typeof error !== "string") throw error;
      const { message, kind, start, end } = JSON.parse(error);
      throw new ParseError(message, kind, start, end);
    }
  }
  return {
    inspectRules(path: string, source: string): RuleFile {
      checkRules(path, source);
      return JSON.parse(live().inspect_rules(path, source));
    },
    previewRules: Handle.previewRules,
    diagnose(text: string): readonly Diagnostic[] {
      const session = live();
      // Reject oversized JS strings before allocating a WASM input buffer.
      try {
        checkText(text);
      } catch (error) {
        if (!(error instanceof ParseError)) throw error;
        return [{ code: "query.limit", severity: "error", reason: error.message, span: [0, 0] }];
      }
      return JSON.parse(session.diagnose_text(text));
    },
    parse(text: string) {
      return readQuery(text, false);
    },
    parseSource(text: string) {
      return readQuery(text, true);
    },
    compile(builder: QueryBuilder) {
      const [id, text] = live().compile(encode(builder));
      const handle = new Handle(owner, id);
      rendered.set(handle, text);
      return handle;
    },
    close() {
      rendered = new WeakMap();
      store?.free();
      store = undefined;
    },
  };
}

export interface Sample {
  metric: Record<string, string>;
  value: [number, string];
}

export interface Series {
  metric: Record<string, string>;
  values: [number, string][];
}

async function execute(url: URL, type: "vector" | "matrix") {
  const response = await fetch(url);
  if (!response.ok) {
    await response.body?.cancel().catch(() => {});
    throw new Error("Query failed: HTTP " + response.status);
  }
  const { status, data, error } = await response.json();
  if (status !== "success") throw new Error(error || "Backend query failed");
  if (data?.resultType !== type || !Array.isArray(data.result))
    throw new TypeError(
      type === "vector"
        ? "Expected an instant vector"
        : "Expected a range matrix",
    );
  return data.result;
}

/** Evaluate a float-vector expression at a Prometheus-compatible instant endpoint. */
export async function instantQuery(
  endpoint: string | URL,
  query: Query,
  time?: number,
): Promise<Sample[]> {
  const url = new URL(endpoint);
  url.searchParams.set("query", query.build());
  if (time !== undefined) {
    if (!Number.isFinite(time)) throw new TypeError("Expected Unix seconds");
    url.searchParams.set("time", String(time));
  }
  const result = await execute(url, "vector");
  for (const { metric, value } of result) {
    if (!labels(metric) || !sample(value))
      throw new TypeError("Expected float vector samples");
  }
  return result;
}

/** Evaluate a range of float samples at a Prometheus-compatible query_range endpoint. */
export async function queryRange(
  endpoint: string | URL,
  query: Query,
  start?: number,
  end?: number,
  step?: number | string,
): Promise<Series[]> {
  if (end === undefined) end = Math.floor(Date.now() / 1000);
  if (start === undefined) start = end - 3600;
  if (step === undefined) step = "1m";
  if (!Number.isFinite(start) || !Number.isFinite(end) || start > end)
    throw new RangeError("Expected finite Unix seconds with start <= end");
  if (
    typeof step === "number"
      ? !Number.isFinite(step) || step <= 0
      : typeof step !== "string" || !step.trim()
  )
    throw new RangeError("Expected positive seconds or a step duration");
  const url = new URL(endpoint);
  url.searchParams.set("query", query.build());
  url.searchParams.set("start", String(start));
  url.searchParams.set("end", String(end));
  url.searchParams.set("step", String(step));
  const result = await execute(url, "matrix");
  for (const { metric, values, histograms } of result) {
    if (histograms !== undefined || !labels(metric) || !Array.isArray(values))
      throw new TypeError("Expected float series");
    let previous = -Infinity;
    for (const value of values) {
      if (!sample(value) || value[0] <= previous)
        throw new TypeError("Expected ordered float samples");
      previous = value[0];
    }
  }
  return result;
}
