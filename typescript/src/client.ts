import type { Dialect, Query, Sample, Series } from "./index.js";
import { isFloat, labels, sample } from "./samples.js";

export type Timestamp = number | Date | string;

export interface ClientConfig {
  readonly dialect: Dialect;
  readonly url: string | URL;
  readonly insertUrl?: string | URL;
  readonly accountId?: number;
  readonly defaultStep?: number | string;
  readonly timeoutMs?: number;
  readonly maxResponseBytes?: number;
  readonly headers?: RequestInit["headers"];
  readonly fetch?: typeof fetch;
}

export interface QueryOptions {
  readonly timeout?: string;
  readonly step?: number | string;
  readonly limit?: number;
  readonly accountId?: number;
  readonly signal?: AbortSignal;
  readonly customParams?: Readonly<Record<string, string | readonly string[]>>;
  readonly extraLabel?:
    | string
    | readonly string[]
    | Readonly<Record<string, string>>;
  readonly extraFilters?: string | readonly string[];
  readonly roundDigits?: number;
  readonly nocache?: boolean;
  readonly trace?: boolean;
}

export interface Histogram {
  readonly count: string;
  readonly sum: string;
  readonly buckets?: readonly (readonly [number, string, string, string])[];
}

export type QueryData =
  | { resultType: "scalar" | "string"; result: [number, string] }
  | {
      resultType: "vector";
      result: (
        | Sample
        | { metric: Record<string, string>; histogram: [number, Histogram] }
      )[];
    }
  | {
      resultType: "matrix";
      result: (
        | Series
        | {
            metric: Record<string, string>;
            values?: [number, string][];
            histograms: [number, Histogram][];
          }
      )[];
    };

export interface QueryResult {
  readonly status: "success";
  readonly data: QueryData;
  readonly warnings?: readonly string[];
  readonly infos?: readonly string[];
  readonly isPartial?: boolean;
  readonly stats?: Readonly<Record<string, unknown>>;
  readonly trace?: unknown;
}

export type SelectorInput = Query | string | readonly (Query | string)[];
export interface MetadataOptions {
  readonly start?: Timestamp;
  readonly end?: Timestamp;
  readonly limit?: number;
  readonly accountId?: number;
  readonly signal?: AbortSignal;
  readonly customParams?: Readonly<Record<string, string | readonly string[]>>;
}
export interface MetadataResult<T> {
  readonly status: "success";
  readonly data: readonly T[];
  readonly warnings?: readonly string[];
  readonly isPartial?: boolean;
}
export interface InsertData {
  readonly query: string;
  readonly times: readonly (Timestamp | null)[];
  readonly values: readonly (number | string)[];
}
export interface InsertOptions {
  readonly accountId?: number;
  readonly signal?: AbortSignal;
  readonly customParams?: Readonly<Record<string, string | readonly string[]>>;
}
export interface DatabaseClient {
  labels(
    match?: SelectorInput,
    options?: MetadataOptions,
  ): Promise<MetadataResult<string>>;
  labelValues(
    label: string,
    match?: SelectorInput,
    options?: MetadataOptions,
  ): Promise<MetadataResult<string>>;
  series(
    match: SelectorInput,
    options?: MetadataOptions,
  ): Promise<MetadataResult<Record<string, string>>>;
  health(): Promise<boolean>;
  insert(
    data: InsertData | readonly InsertData[],
    options?: InsertOptions,
  ): Promise<void>;
  query(
    query: Query | string,
    time?: Timestamp,
    options?: QueryOptions,
  ): Promise<QueryResult>;
  queryRange(
    query: Query | string,
    start?: Timestamp,
    end?: Timestamp,
    options?: QueryOptions,
  ): Promise<QueryResult>;
  close(): void;
  isClosed(): boolean;
}

export class BackendError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly errorType?: string | undefined,
  ) {
    super(message);
    this.name = "BackendError";
  }
}

function object(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v);
}
function histogram(value: unknown) {
  if (
    !Array.isArray(value) ||
    value.length !== 2 ||
    !Number.isFinite(value[0]) ||
    !object(value[1])
  )
    return false;
  const { count, sum, buckets } = value[1];
  return (
    isFloat(count) &&
    isFloat(sum) &&
    (buckets === undefined ||
      (Array.isArray(buckets) &&
        buckets.every(
          (b) =>
            Array.isArray(b) &&
            b.length === 4 &&
            [0, 1, 2, 3].includes(b[0]) &&
            b.slice(1).every(isFloat),
        )))
  );
}
function ordered(
  values: unknown,
  valid: (v: unknown) => boolean,
): values is [number, unknown][] {
  return (
    Array.isArray(values) &&
    values.every((v, i) => valid(v) && (!i || v[0] > values[i - 1][0]))
  );
}
// Each array is strictly ordered. A timestamp must have exactly one sample type.
function disjoint(
  values: [number, unknown][],
  histograms: [number, unknown][],
) {
  let j = 0;
  for (const [time] of values) {
    while (j < histograms.length && histograms[j][0] < time) j++;
    if (j === histograms.length) return true;
    if (histograms[j][0] === time) return false;
  }
  return true;
}
function validData(data: unknown, range: boolean) {
  if (!object(data)) return false;
  const { resultType, result } = data;
  if (range && resultType !== "matrix") return false;
  switch (resultType) {
    case "scalar":
      return sample(result);
    case "string":
      return (
        Array.isArray(result) &&
        result.length === 2 &&
        Number.isFinite(result[0]) &&
        typeof result[1] === "string"
      );
    case "vector":
      return (
        Array.isArray(result) &&
        result.every(
          (v) =>
            object(v) &&
            labels(v.metric) &&
            (v.histogram === undefined
              ? sample(v.value)
              : v.value === undefined && histogram(v.histogram)),
        )
      );
    case "matrix":
      return (
        Array.isArray(result) &&
        result.every(
          (v) =>
            object(v) &&
            labels(v.metric) &&
            (v.values !== undefined || v.histograms !== undefined) &&
            (v.values === undefined || ordered(v.values, sample)) &&
            (v.histograms === undefined || ordered(v.histograms, histogram)) &&
            (v.values === undefined ||
              v.histograms === undefined ||
              disjoint(v.values, v.histograms)),
        )
      );
    default:
      return false;
  }
}

function timestamp(value: Timestamp) {
  if (typeof value === "string" && value.trim()) return value;
  if (value instanceof Date && Number.isFinite(value.getTime()))
    return String(value.getTime() / 1000);
  if (typeof value !== "number" || !Number.isFinite(value))
    throw new TypeError("Invalid timestamp");
  return String(Math.abs(value) > 1e10 ? value / 1000 : value);
}
// Compute bounds from wire values without applying the browser's time zone.
// VM v1.158.0 lib/timeutil/time.go scales integer epochs by int64 nanosecond
// capacity. A bare four-digit string is a calendar year on that server.
function vmEpochNanos(text: string) {
  const parts = /^\+?(\d+)(?:\.(\d*))?(?:e\+?(\d+))?$/i.exec(text);
  if (!parts || text.length === 4) return NaN;
  const fraction = parts[2] ?? "";
  const digits = (parts[1] + fraction).replace(/^0+/, "");
  if (!digits) return 0;
  const point = digits.length - fraction.length + Number(parts[3] ?? 0);
  if (point > 19) return NaN;
  if (point <= -9) return 0;
  // Compare the integer part exactly. The microsecond cutoff exceeds 2^53.
  const whole =
    point > 0 ? BigInt(digits.slice(0, point).padEnd(point, "0")) : 0n;
  const places =
    whole <= 9223372036n ? 9 :
    whole <= 9223372036854n ? 6 :
    whole <= 9223372036854775n ? 3 : 0;
  const end = point + places;
  const nanos = BigInt(digits.slice(0, end).padEnd(end, "0"));
  return nanos <= 9223372036854775807n ? Number(nanos) : NaN;
}
// Prometheus validates ISO bounds before converting to evaluation milliseconds.
// VM rounds to milliseconds before both validation and evaluation.
function absoluteNanos(text: string, dialect: Dialect): bigint | undefined {
  const seconds = Number(text);
  let vmNanos: number;
  if (!Number.isFinite(seconds)) {
    if (dialect === "metricsql")
      text = text.replace(/^(\d{4}-\d\d-\d\d)(Z|[+-]\d\d:\d\d)$/, "$1T00:00:00$2");
    if (!/^\d{4}-\d{2}-\d{2}T.*(?:Z|[+-]\d{2}:\d{2})$/i.test(text)) return;
    const fraction = /[.,](\d+)/.exec(text);
    const whole = Date.parse(text.replace(/[.,]\d+/, ""));
    if (!Number.isFinite(whole)) return;
    const nanos = BigInt((fraction?.[1] ?? "").slice(0, 9).padEnd(9, "0"));
    const total = BigInt(whole) * 1000000n + nanos;
    if (dialect === "promql") return total;
    if (total > 9223372036854775807n || total < 0n) return;
    vmNanos = Number(total);
  } else if (dialect === "promql") {
    // Prometheus parseTime splits float64 seconds and rounds ties away from zero.
    const whole = Math.trunc(seconds);
    const part = Math.round(Math.abs(seconds - whole) * 1000);
    return (BigInt(whole) * 1000n + BigInt(Math.sign(seconds) * part)) * 1000000n;
  } else {
    vmNanos = vmEpochNanos(text);
  }
  if (!Number.isFinite(vmNanos)) return;
  return BigInt(Math.min(Math.round(vmNanos / 1e6), 9223372036854)) * 1000000n;
}
function encodeSeconds(text: string, dialect: Dialect) {
  if (dialect !== "metricsql") return text;
  const seconds = Number(text);
  // VM treats negatives as relative and rescales large numbers to smaller units.
  if (seconds < 0 || seconds > 9_223_372_036.854)
    throw new RangeError(
      "Timestamp outside VictoriaMetrics Unix seconds range",
    );
  // Leave millisecond rounding to VM. Avoid negative exponents for tiny
  // values that JavaScript prints as 1e-7 and VM can mistake for a date.
  if (seconds < 1e-6) return "0";
  // VM tries to parse any four characters (even 1.25) as a calendar year.
  if (text.length === 4) return text + (text.includes(".") ? "0" : ".0");
  return text;
}
function wireTime(value: Timestamp, dialect: Dialect) {
  const text = timestamp(value);
  return typeof value === "string" ? text : encodeSeconds(text, dialect);
}
function step(value: number | string) {
  if (
    typeof value === "number"
      ? !Number.isFinite(value) || value <= 0
      : typeof value !== "string" || !value.trim()
  )
    throw new RangeError("Expected positive seconds or a step duration");
  return String(value);
}
function natural(value: number) {
  if (!Number.isSafeInteger(value) || value < 0)
    throw new RangeError("Expected a nonnegative integer");
  return String(value);
}
function repeated(url: URL, key: string, value: string | readonly string[]) {
  for (const entry of typeof value === "string" ? [value] : value)
    url.searchParams.append(key, entry);
}
function parameters(url: URL, opts: QueryOptions) {
  const {
    timeout,
    limit,
    extraLabel,
    extraFilters,
    roundDigits,
    nocache,
    trace,
    customParams,
  } = opts;
  const p = url.searchParams;
  if (timeout !== undefined) p.set("timeout", timeout);
  if (limit !== undefined) p.set("limit", natural(limit));
  if (roundDigits !== undefined) {
    if (!Number.isSafeInteger(roundDigits))
      throw new RangeError("Expected integer digits");
    p.set("round_digits", String(roundDigits));
  }
  if (nocache) p.set("nocache", "1");
  if (trace) p.set("trace", "1");
  if (extraLabel !== undefined)
    repeated(
      url,
      "extra_label",
      object(extraLabel)
        ? Object.entries(extraLabel).map(([k, v]) => k + "=" + v)
        : extraLabel,
    );
  if (extraFilters !== undefined)
    repeated(url, "extra_filters[]", extraFilters);
  for (const [key, value] of Object.entries(customParams ?? {})) {
    if (p.has(key)) throw new TypeError("Duplicate request parameter: " + key);
    repeated(url, key, value);
  }
}
function endpoint(value: string | URL) {
  const url = new URL(value);
  if (
    !["https:", "http:"].includes(url.protocol) ||
    /[?#]/.test(url.href) ||
    url.username ||
    url.password
  )
    throw new TypeError(
      "Expected an HTTP(S) base URL without credentials, query or fragment",
    );
  return url.href.replace(/\/+$/, "");
}

// Both label-values APIs decode Prometheus value escaping after URL routing.
// A literal U__ prefix must itself be escaped, even for legacy names.
function labelSegment(label: string) {
  if (typeof label !== "string" || !label)
    throw new TypeError("Expected a label name");
  if (/^[a-zA-Z_][a-zA-Z0-9_]*$/.test(label) && !label.startsWith("U__"))
    return label;
  let encoded = "U__";
  for (const char of label) {
    const code = char.codePointAt(0)!;
    if (char === "_") encoded += "__";
    // Six-digit code points exceed the upstream unescaper's hex limit.
    else if (
      code >= 0x100000 ||
      /[a-zA-Z]/.test(char) ||
      (encoded.length > 3 && /[0-9]/.test(char))
    )
      encoded += char;
    else if (code >= 0xd800 && code <= 0xdfff)
      throw new TypeError("Invalid Unicode label name");
    else encoded += "_" + code.toString(16) + "_";
  }
  return encodeURIComponent(encoded);
}

function milliseconds(value: Timestamp) {
  if (value instanceof Date) return value.getTime();
  if (typeof value !== "number" && typeof value !== "string")
    throw new TypeError("Expected a timestamp");
  const text = String(value).trim();
  if (isFloat(text) && Number.isFinite(Number(text))) {
    // Move the decimal point before truncating. Converting the input to a
    // double first can round a sub-millisecond fraction into the next sample.
    const [mantissa, exponent = "0"] = text.replace(/^[+-]/, "").split(/e/i);
    const [whole, fraction = ""] = mantissa.split(".");
    const digits = (whole + fraction).replace(/^0+/, "");
    if (!digits) return 0;
    const point = digits.length - fraction.length + Number(exponent);
    // Python treats magnitudes strictly greater than 10^10 as milliseconds.
    const seconds = point < 11 || (point === 11 && /^10*$/.test(digits));
    const end = point + (seconds ? 3 : 0);
    if (end <= 0) return 0;
    if (end > 16) throw new RangeError("Unsafe millisecond timestamp");
    const ms = Number(digits.slice(0, end).padEnd(end, "0"));
    return text.startsWith("-") ? -ms : ms;
  }

  // Date.parse also accepts local formats and normalizes invalid days.
  const iso =
    /^(\d{4}-\d{2}-\d{2})(?:T(?:[01]\d|2[0-3]):[0-5]\d(?::[0-5]\d(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2}))?$/;
  const date = iso.exec(text)?.[1];
  if (date) {
    const day = new Date(date);
    if (Number.isFinite(day.getTime()) && day.toISOString().startsWith(date))
      return Date.parse(text);
  }
  throw new RangeError("Expected epoch time, ISO date or zoned ISO timestamp");
}

function exposition(data: InsertData | readonly InsertData[]) {
  const batch: readonly InsertData[] = Array.isArray(data)
    ? data
    : [data as InsertData];
  if (!batch.length) throw new RangeError("Expected one or more datasets");
  const lines: string[] = [];
  for (const { query, times, values } of batch) {
    if (typeof query !== "string" || !query.trim() || /[\r\n]/.test(query))
      throw new TypeError("Expected one metric with labels");
    if (
      !Array.isArray(times) ||
      !Array.isArray(values) ||
      !times.length ||
      times.length !== values.length
    )
      throw new RangeError(
        "Expected matching nonempty timestamp and value arrays",
      );
    for (let i = 0; i < times.length; i++) {
      const value = values[i],
        time = times[i];
      if (typeof value === "number" ? !Number.isFinite(value) : !isFloat(value))
        throw new TypeError("Invalid insert value");
      let line = query + " " + value;
      if (time !== null) {
        const ms = milliseconds(time);
        if (!Number.isSafeInteger(ms))
          throw new RangeError("Expected an absolute timestamp");
        line += " " + ms;
      }
      lines.push(line);
    }
  }
  return lines.join("\n") + "\n";
}

async function readBody(
  response: Response,
  limit: number,
  signal: AbortSignal,
) {
  if (!response.body) return "";
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  const cancel = () => {
    void reader.cancel(signal.reason).catch(() => {});
  };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    if (signal.aborted) cancel();
    signal.throwIfAborted();
    let text = "";
    let remaining = limit;
    while (true) {
      const { done, value } = await reader.read();
      signal.throwIfAborted();
      if (done) return text + decoder.decode();
      remaining -= value.byteLength;
      if (remaining < 0) {
        cancel();
        throw new RangeError("Response exceeds maxResponseBytes");
      }
      text += decoder.decode(value, { stream: true });
    }
  } finally {
    signal.removeEventListener("abort", cancel);
    reader.releaseLock();
  }
}

export function createClient(config: ClientConfig): DatabaseClient {
  const {
    dialect,
    accountId,
    timeoutMs = 30000,
    maxResponseBytes = 16 * 1024 * 1024,
    fetch: transport = globalThis.fetch,
  } = config;
  if (dialect !== "metricsql" && dialect !== "promql")
    throw new TypeError("Unknown dialect");
  const base = endpoint(config.url);
  if (config.insertUrl !== undefined && accountId === undefined)
    throw new TypeError("insertUrl requires a VM cluster account");
  const insertBase =
    config.insertUrl === undefined ? undefined : endpoint(config.insertUrl);
  if (typeof transport !== "function") throw new TypeError("Expected fetch");
  const headers = new Headers(config.headers);
  const defaultStep = step(config.defaultStep ?? "1m");
  if (accountId !== undefined) {
    if (dialect !== "metricsql")
      throw new TypeError("Only VM clusters use accountId");
    natural(accountId);
  }
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 2147483647)
    throw new RangeError("Invalid timeoutMs");
  if (!Number.isSafeInteger(maxResponseBytes) || maxResponseBytes < 1)
    throw new RangeError("Invalid maxResponseBytes");
  const pending = new Set<AbortController>();
  let closed = false;
  function route(id?: number, writing = false) {
    if (id !== undefined && accountId === undefined)
      throw new TypeError("Expected a cluster configuration");
    return accountId === undefined
      ? base
      : (writing ? insertBase : base) +
          (writing ? "/insert/" : "/select/") +
          natural(id === undefined ? accountId : id) +
          "/prometheus";
  }
  async function exchange(url: URL, signal?: AbortSignal, payload?: string) {
    if (closed) throw new Error("Client closed");
    signal?.throwIfAborted();
    const ctrl = new AbortController();
    const cancel = () => ctrl.abort(signal?.reason);
    signal?.addEventListener("abort", cancel, { once: true });
    const timer = setTimeout(
      () => ctrl.abort(new DOMException("Request timed out", "TimeoutError")),
      timeoutMs,
    );
    pending.add(ctrl);
    try {
      const outgoing = new Headers(headers);
      if (payload !== undefined) outgoing.set("Content-Type", "text/plain");
      const response = await transport(url, {
        ...(payload === undefined
          ? {}
          : { method: "POST", body: payload, redirect: "error" as const }),
        headers: outgoing,
        signal: ctrl.signal,
      });
      const text = await readBody(response, maxResponseBytes, ctrl.signal);
      ctrl.signal.throwIfAborted();
      return { text, response };
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
      pending.delete(ctrl);
    }
  }
  async function request(url: URL, signal?: AbortSignal) {
    const { response, text } = await exchange(url, signal);
    let body: unknown;
    try {
      body = JSON.parse(text);
    } catch {
      if (response.ok) throw new TypeError("Expected a JSON response");
    }
    if (!response.ok || (object(body) && body.status === "error")) {
      const error = object(body) ? body : {};
      throw new BackendError(
        typeof error.error === "string"
          ? error.error
          : "HTTP " + response.status,
        response.status,
        typeof error.errorType === "string" ? error.errorType : undefined,
      );
    }
    if (
      !object(body) ||
      body.status !== "success" ||
      [body.infos, body.warnings].some(
        (a) =>
          a !== undefined &&
          (!Array.isArray(a) || a.some((v) => typeof v !== "string")),
      ) ||
      (body.isPartial !== undefined && typeof body.isPartial !== "boolean") ||
      (body.stats !== undefined && !object(body.stats))
    )
      throw new TypeError("Invalid backend response");
    return body;
  }
  async function read(
    query: Query | string,
    range: boolean,
    times: Record<string, string>,
    options: QueryOptions,
  ) {
    const url = new URL(
      route(options.accountId) + "/api/v1/" + (range ? "query_range" : "query"),
    );
    url.searchParams.set(
      "query",
      typeof query === "string" ? query : query.build(),
    );
    for (const [key, t] of Object.entries(times)) url.searchParams.set(key, t);
    if (range || options.step !== undefined)
      url.searchParams.set(
        "step",
        options.step === undefined ? defaultStep : step(options.step),
      );
    parameters(url, options);
    const reply = await request(url, options.signal);
    if (!validData(reply.data, range))
      throw new TypeError("Invalid query result");
    return reply as unknown as QueryResult;
  }
  async function metadata<T>(
    path: string,
    match: SelectorInput | undefined,
    options: MetadataOptions,
    verify: (item: unknown) => boolean,
  ) {
    const url = new URL(route(options.accountId) + "/api/v1/" + path);
    if (match !== undefined) {
      const filters = Array.isArray(match) ? match : [match];
      if (!filters.length)
        throw new RangeError("Expected at least one selector");
      for (const query of filters) {
        const text = typeof query === "string" ? query : query.build();
        if (!text.trim()) throw new TypeError("Empty selector");
        url.searchParams.append("match[]", text);
      }
    }
    for (const key of ["start", "end"] as const) {
      const value = options[key];
      if (value !== undefined)
        url.searchParams.set(key, wireTime(value, dialect));
    }
    parameters(url, options);
    const reply = await request(url, options.signal);
    if (!Array.isArray(reply.data) || !reply.data.every(verify))
      throw new TypeError("Invalid metadata");
    return reply as unknown as MetadataResult<T>;
  }
  return {
    async labels(match, options = {}) {
      return metadata<string>(
        "labels",
        match,
        options,
        (v) => typeof v === "string",
      );
    },
    async labelValues(label, match, options = {}) {
      return metadata<string>(
        "label/" + labelSegment(label) + "/values",
        match,
        options,
        (v) => typeof v === "string",
      );
    },
    async series(match, options = {}) {
      if (match === undefined) throw new TypeError("Expected a selector");
      return metadata<Record<string, string>>("series", match, options, labels);
    },
    async health() {
      try {
        const { text, response } = await exchange(
          new URL(base + (dialect === "promql" ? "/-/healthy" : "/health")),
        );
        if (!response.ok) return false;
        if (["OK", "Prometheus Server is Healthy."].includes(text.trim()))
          return true;
        return JSON.parse(text)?.status === "ok";
      } catch {
        return false;
      }
    },
    async insert(data, options = {}) {
      if (dialect !== "metricsql")
        throw new TypeError("Insertion requires VictoriaMetrics");
      if (accountId !== undefined && !insertBase)
        throw new TypeError("A cluster requires insertUrl");
      const url = new URL(
        route(options.accountId, true) + "/api/v1/import/prometheus",
      );
      parameters(url, options);
      const { response, text } = await exchange(
        url,
        options.signal,
        exposition(data),
      );
      if (!response.ok)
        throw new BackendError(
          text || "HTTP " + response.status,
          response.status,
        );
    },
    async query(query, time, options = {}) {
      return read(
        query,
        false,
        time === undefined ? {} : { time: wireTime(time, dialect) },
        options,
      );
    },
    async queryRange(
      query,
      start,
      end = Math.floor(Date.now() / 1000),
      options = {},
    ) {
      const until = wireTime(end, dialect);
      const endNs = absoluteNanos(until, dialect);
      let from: string;
      if (start === undefined) {
        if (endNs === undefined)
          throw new RangeError("Specify start for a relative or ambiguous end");
        const startMs = Number(endNs / 1000000n - 3600000n);
        from = encodeSeconds(String(startMs / 1000), dialect);
      } else {
        from = wireTime(start, dialect);
        const startNs = absoluteNanos(from, dialect);
        if (startNs !== undefined && endNs !== undefined && startNs > endNs)
          throw new RangeError("Start exceeds end");
      }
      return read(query, true, { start: from, end: until }, options);
    },
    isClosed() {
      return closed;
    },
    close() {
      closed = true;
      for (const ctrl of pending) ctrl.abort();
    },
  };
}
