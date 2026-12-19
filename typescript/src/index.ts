import init, { NativeSession } from "./builder.js";
import { QueryBuilder, encode } from "./dsl.js";
export { QueryBuilder };

export type Dialect = "promql" | "metricsql";

export interface Edit {
  readonly path: readonly number[];
  readonly replacement: Query;
}

export interface Query {
  build(): string;
  atPath(path: readonly number[]): Query;
  sharesNode(other: Query): boolean;
  replaceMany(edits: readonly Edit[]): Query;
  free(): void;
}

export interface Session {
  parse(text: string): Query;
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
  | "promql-binop-fill-modifiers";

export interface SessionOptions {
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
      case "promql-binop-fill-modifiers":
        flags |= 8;
        break;
      default:
        throw new TypeError("Unknown query feature");
    }
  }
  return JSON.stringify({ flags });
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

    replaceMany(edits: readonly Edit[]): Query {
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
        live().replace_many(Handle.#read(this), new Uint32Array(words)),
      );
    }

    free() {
      if (this.#id) store?.release(this.#id);
      rendered.delete(this);
      this.#id = 0;
    }
  }

  return {
    parse(text: string) {
      if (typeof text !== "string")
        throw new TypeError("Expected a query string");
      if (text.length > 1_048_576)
        throw new ParseError("Input byte limit exceeded", "limit", 0, 0);
      if (/[\uD800-\uDFFF]/u.test(text))
        throw new TypeError("Expected a well-formed query string");
      try {
        return new Handle(owner, live().parse(text));
      } catch (error) {
        if (typeof error !== "string") throw error;
        const { message, kind, start, end } = JSON.parse(error);
        throw new ParseError(message, kind, start, end);
      }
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

function isFloat(value: unknown) {
  if (typeof value !== "string") return false;
  if (["NaN", "+Inf", "-Inf", "Inf"].includes(value)) return true;
  return (
    /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(value) &&
    Number.isFinite(Number(value))
  );
}

export interface Series {
  metric: Record<string, string>;
  values: [number, string][];
}

function labels(metric: unknown) {
  return (
    !!metric &&
    typeof metric === "object" &&
    !Array.isArray(metric) &&
    Object.values(metric).every((v) => typeof v === "string")
  );
}
function sample(value: unknown) {
  return (
    Array.isArray(value) &&
    value.length === 2 &&
    Number.isFinite(value[0]) &&
    isFloat(value[1])
  );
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
