import init, { NativeSession } from "./builder.js";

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

/** Start a short-lived editing session with an explicit, fixed dialect. */
export async function open(dialect: Dialect): Promise<Session> {
  if (dialect !== "promql" && dialect !== "metricsql")
    throw new TypeError("Expected promql or metricsql");
  await (loading ??= load().catch((error) => {
    loading = undefined;
    throw error;
  }));

  let store: NativeSession | undefined = new NativeSession(
    dialect === "metricsql",
  );
  function live() {
    if (!store) throw new Error("Session closed");
    return store;
  }

  // The private field brand belongs to this session, even for two sessions
  // of the same dialect. IDs never escape through the public interface.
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
      return live().build(Handle.#read(this));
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
    close() {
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
  const response = await fetch(url);
  if (!response.ok) {
    await response.body?.cancel().catch(() => {});
    throw new Error("Query failed: HTTP " + response.status);
  }
  const { status, data, error } = await response.json();
  if (status !== "success") throw new Error(error || "Backend query failed");
  if (data?.resultType !== "vector" || !Array.isArray(data.result))
    throw new TypeError("Expected an instant vector");
  for (const { metric, value } of data.result) {
    if (
      !metric ||
      typeof metric !== "object" ||
      Array.isArray(metric) ||
      !Object.values(metric).every((v) => typeof v === "string") ||
      !Array.isArray(value) ||
      value.length !== 2 ||
      !Number.isFinite(value[0]) ||
      !isFloat(value[1])
    )
      throw new TypeError("Expected float vector samples");
  }
  return data.result;
}
