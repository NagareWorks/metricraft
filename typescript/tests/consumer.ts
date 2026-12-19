import {
  open,
  instantQuery,
  ParseError,
  QueryBuilder as Q,
  queryRange,
  type Series,
} from "@metricraft/sdk";
import type { Dialect, Edit, Query, Sample, Session } from "@metricraft/sdk";

function check(ok: unknown, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

function rejects(
  fn: () => unknown,
  kind: new (...args: never[]) => Error = Error,
  message?: string,
) {
  try {
    fn();
  } catch (error) {
    check(error instanceof kind, String(error));
    if (message) check(error.message.includes(message), error.message);
    return;
  }
  throw new Error("Expected rejection");
}

// Count calls into the actual binary, including separate wasm-bindgen memory helpers.
const calls: string[] = [];
for (const api of ["instantiate", "instantiateStreaming"] as const) {
  const instantiate = WebAssembly[api].bind(WebAssembly);
  Object.assign(WebAssembly, {
    [api]: async (source: any, imports: WebAssembly.Imports) => {
      const { module, instance } = (await instantiate(
        source,
        imports,
      )) as WebAssembly.WebAssemblyInstantiatedSource;
      const exports = { ...instance.exports };
      for (const [name, fn] of Object.entries(exports)) {
        if (typeof fn === "function")
          exports[name] = (...args: unknown[]) => {
            calls.push(name);
            return fn(...args);
          };
      }
      return { module, instance: { exports } };
    },
  });
}

function measure<T>(phase: string, expected: string, fn: () => T) {
  calls.length = 0;
  const value = fn();
  const sdk = calls.filter((name) => !name.startsWith("__"));
  check(sdk.join() === expected, phase + ": " + calls);
  console.log(phase, sdk.join(), "glue:", calls.length - sdk.length);
  return value;
}

// Exercise error responses separately from the live backend fixtures.
async function responseChecks(query: Query) {
  const fetch = globalThis.fetch;
  const send = () =>
    instantQuery("https://example.invalid/api/v1/query", query);
  try {
    const vector = (value: string) =>
      Response.json({
        status: "success",
        data: {
          resultType: "vector",
          result: [{ metric: {}, value: [123, value] }],
        },
      });
    for (const value of ["NaN", "+Inf", "-Inf", "-1.23e+4"]) {
      globalThis.fetch = async () => vector(value);
      check((await send())[0].value[1] === value, "float changed");
    }
    for (const value of ["", " ", "1x", "not-a-number", "0x10", "1e999"]) {
      globalThis.fetch = async () => vector(value);
      await send().then(
        () => {
          throw new Error("bad sample accepted");
        },
        (e) => check(e instanceof TypeError, String(e)),
      );
    }
    const range = () =>
      queryRange("https://example.invalid/api/v1/query_range", query);
    const matrix = (values: unknown, histograms?: unknown) =>
      Response.json({
        status: "success",
        data: {
          resultType: "matrix",
          result: [{ metric: {}, values, histograms }],
        },
      });
    const before = Math.floor(Date.now() / 1000);
    globalThis.fetch = async (input) => {
      const params = new URL(String(input)).searchParams;
      const end = Number(params.get("end"));
      check(
        end >= before &&
          end <= Math.floor(Date.now() / 1000) &&
          Number(params.get("start")) === end - 3600 &&
          params.get("step") === "1m" &&
          params.get("query") === query.build(),
        "range defaults",
      );
      return matrix([[end, "NaN"]]);
    };
    check((await range())[0].values[0][1] === "NaN", "range float changed");
    for (const response of [
      matrix([
        [123, "1"],
        [122, "2"],
      ]),
      matrix([[123, "bad"]]),
      matrix([[123, 3]]),
      matrix([[123, "1"]], [[124, { count: "1", sum: "2", buckets: [] }]]),
    ]) {
      globalThis.fetch = async () => response;
      await range().then(
        () => {
          throw new Error("bad matrix accepted");
        },
        (e) => check(e instanceof TypeError, String(e)),
      );
    }
    let cancelled = false;
    globalThis.fetch = async () =>
      new Response(
        new ReadableStream({
          cancel() {
            cancelled = true;
          },
        }),
        { status: 503 },
      );
    await send().then(
      () => {
        throw new Error("HTTP failure accepted");
      },
      (e) =>
        check(String(e).includes("503") && cancelled, "response not cancelled"),
    );
  } finally {
    globalThis.fetch = fetch;
  }
}

async function catalogChecks(
  session: Session,
  dialect: Dialect,
  endpoint?: string,
  time?: number,
) {
  const labels = { job: "api" };
  const selected = Q.fromMetric("mc_temperature").whereEq("job", "api");
  const group = Q.aggregate("avg", selected).by("job");
  const query = measure("catalog", "nativesession_compile", () =>
    session.compile(Q.function("clamp_max", group, 12)),
  );
  check(
    query.build() === 'clamp_max(avg by (job) (mc_temperature{job="api"}), 12)',
    query.build(),
  );
  check(
    session.parse(query.build()).build() === query.build(),
    "catalog round trip",
  );
  const unnamed = Q.fromLabels(labels);
  labels.job = "changed";
  check(
    session.compile(unnamed).build() === '{job="api"}',
    "label input mutated",
  );
  check(
    session
      .compile(Q.function("increase", selected.range("5m")))
      .build()
      .includes("[5m]"),
    "range",
  );
  check(
    session.compile(Q.fromDuration("5m")).build() === "300",
    "duration seconds",
  );
  check(
    session.compile(Q.fromNumericLiteral("2Ki")).build() === "2048",
    "size literal",
  );
  check(
    session
      .compile(Q.function("vector", Q.fromNumericLiteral("NaN")))
      .build() === "vector(NaN)",
    "NaN literal",
  );
  const repeated = Q.fromString("a".repeat(4096));
  rejects(
    () =>
      session.compile(
        Q.function(
          "label_join",
          selected,
          "dst",
          "",
          ...Array(4096).fill(repeated),
        ),
      ),
    Error,
    "Argument scan limit",
  );
  const literal = 'x\\"} or up';
  const expr = Q.function(
    "label_replace",
    selected,
    "dst",
    literal,
    "job",
    "(.*)",
  );
  const text = session.compile(expr).build();
  check(session.parse(text).build() === text, "string literal escaped");
  rejects(() => session.compile(Q.function("rate) or up", selected)));
  rejects(() => session.compile(Q.function("rate")));
  rejects(() => session.compile(Q.aggregate("rate", selected)));
  rejects(() => session.compile(group.without("zone")));
  rejects(() => session.compile(Q.aggregate("topk", "raw", selected)));
  rejects(() => session.compile(Q.fromNumericLiteral("1 + up")));
  // @ts-expect-error Accept expressions and literal data only.
  rejects(() => Q.function("time", true), TypeError);
  if (dialect === "metricsql") {
    check(
      session
        .compile(Q.aggregate("sum", selected, selected).without("instance"))
        .build()
        .includes("without (instance)"),
      "multi-input aggregate",
    );
    const tuple = Q.fromTuple(0.5, 0.9);
    check(session.compile(tuple).build().includes("0.9"), "scalar tuple");
    rejects(() => session.compile(Q.function("histogram_count", selected)));
  } else {
    rejects(() => session.compile(Q.aggregate("sum", selected, selected)));
    rejects(() =>
      session.compile(Q.function("increase", "mc_temperature[5m]")),
    );
    rejects(() => session.compile(Q.function("alias", selected, "other")));
    const root = Q.aggregate("limitk", 1, selected);
    rejects(() => session.compile(root));
    const features = ["promql-experimental-functions"] as const;
    const enabled = await open("promql", { features });
    try {
      const hist = enabled.compile(
        Q.function("histogram_quantiles", selected, "phi", 0.95),
      );
      const replacement = enabled.compile(Q.fromMetric("other"));
      for (const candidate of [hist, enabled.parse(hist.build())]) {
        check(
          candidate.atPath([2]).build().startsWith("mc_temperature"),
          "quantiles source path",
        );
        const updated = candidate.replaceMany([{ path: [2], replacement }]);
        check(
          updated.build().startsWith("histogram_quantiles(other,"),
          "quantiles edit",
        );
      }
      const original = enabled.compile(root);
      const reopened = enabled.parse(original.build());
      const edited = reopened.replaceMany([
        { path: [0], replacement: enabled.compile(Q.fromScalar(2)) },
      ]);
      check(
        edited.build().includes("limitk (2,") &&
          original.build().includes("limitk (1,"),
        "feature-aware edit",
      );
      rejects(() => session.parse(original.build()), ParseError);
    } finally {
      enabled.close();
    }
  }
  if (endpoint) {
    const rows = await instantQuery(endpoint, query, time);
    check(
      rows.length === 1 &&
        rows[0].metric.job === "api" &&
        rows[0].value[0] === time &&
        Number(rows[0].value[1]) === 12,
      JSON.stringify(rows),
    );
    console.log(
      "catalog result",
      dialect,
      rows[0].metric.job,
      rows[0].value[1],
    );
  }
}

async function rangeChecks(
  session: Session,
  dialect: Dialect,
  endpoint?: string,
  time?: number,
) {
  const by = ["job"];
  const metric = Q.fromMetric("http_requests_total");
  const filtered = metric.whereEq("env", "prod").whereRegex("job", "api|web");
  const rate = measure("chain", "", () => filtered.rate("5m").sum({ by }));
  by[0] = "instance";
  const query = measure("compile", "nativesession_compile", () =>
    session.compile(rate),
  );
  const text = measure("compiled render", "", () => query.build());
  check(
    text ===
      'sum by (job) (rate(http_requests_total{env="prod",job=~"api|web"}[5m]))',
    text,
  );
  check(session.parse(text).build() === text, "parsed form diverged");
  const combined = measure("shared compile", "nativesession_compile", () =>
    session.compile(rate.div(2).add(rate).gt(1)),
  );
  const changed = combined.replaceMany([
    { path: [1], replacement: session.parse("2") },
  ]);
  check(
    changed.atPath([0]).sharesNode(combined.atPath([0])) &&
      changed.build() !== combined.build(),
    "compiled query edit",
  );
  check(
    session.compile(metric.div(-0)).build().endsWith(" / -0)"),
    "negative zero",
  );
  const invalidRegex = session.compile(metric.whereRegex("job", "["));
  rejects(() => session.parse(invalidRegex.build()), ParseError);
  check(
    combined.atPath([0, 0, 0]).sharesNode(combined.atPath([0, 1])),
    "shared input copied",
  );
  check(
    session.compile(metric).build() === "http_requests_total",
    "selector changed",
  );
  check(
    session
      .compile(metric.whereNe("env", null).whereNotRegex("job", "worker"))
      .build() === 'http_requests_total{env!="",job!~"worker"}',
    "negative matchers",
  );
  check(
    session.compile(metric.sum()).build() === "sum (http_requests_total)",
    "ungrouped sum",
  );
  check(
    session
      .compile(metric.sum({ without: ["instance"] }))
      .build()
      .includes("without (instance)"),
    "without",
  );
  if (dialect === "promql") rejects(() => session.compile(metric.rate()));
  else
    check(
      session.compile(metric.rate()).build() === "rate(http_requests_total)",
      "implicit window",
    );
  const escaped = session.compile(Q.fromMetric("a) or up")).build();
  check(
    escaped === '{__name__="a) or up"}' &&
      session.parse(escaped).build() === escaped,
    "unsafe metric name",
  );
  rejects(() => session.compile(filtered.rate("5m] or up")));
  rejects(() => session.compile(metric.whereEq("", "a")));
  rejects(() => session.compile(filtered.rate("5m").whereEq("site", "west")));
  rejects(() => session.compile(metric.sum({ by: ["job", "job"] })));
  rejects(() => metric.add(Infinity), TypeError);
  // @ts-expect-error Grouping modes are mutually exclusive.
  rejects(() => metric.sum({ by: ["a"], without: ["b"] }), TypeError);
  if (dialect === "promql") {
    let expensive = Q.fromMetric("a".repeat(500_000));
    for (let i = 0; i < 50; i++) expensive = expensive.whereEq("x", "y");
    rejects(() => session.compile(expensive), Error, "Metric scan limit");
    const labels = Array.from({ length: 2500 }, (_, i) => "l" + i);
    rejects(
      () => session.compile(metric.sum({ by: labels })),
      Error,
      "Grouping work limit",
    );
  }
  check(query.build() === text, "failure changed compiled handle");
  if (endpoint && time !== undefined) {
    const url = endpoint + "_range";
    calls.length = 0;
    const rows: Series[] = await queryRange(url, query, undefined, time);
    check(!calls.length, "request re-rendered the compiled query");
    check(rows.length === 2, "expected two jobs: " + JSON.stringify(rows));
    for (const [job, expected] of [
      ["api", 3],
      ["web", 5],
    ] as const) {
      const row = rows.find((s) => s.metric.job === job);
      check(
        row && Object.keys(row.metric).length === 1 && row.values.length === 61,
        JSON.stringify(row),
      );
      for (const [index, [t, value]] of row.values.entries())
        check(
          t === time - 3600 + index * 60 && Number(value) === expected,
          JSON.stringify([job, index, t, value]),
        );
    }
    console.log(
      "range",
      dialect,
      time - 3600,
      time,
      "61 points per job, api=3 web=5",
    );
    const single = await queryRange(url, query, time, time, 60);
    check(
      single.length === 2 &&
        single.every((s) => s.values.length === 1 && s.values[0][0] === time),
      "inclusive boundary",
    );
    for (const [start, step] of [
      [time + 1, 60],
      [time, 0],
      [time, NaN],
    ]) {
      await queryRange(url, query, start, time, step).then(
        () => {
          throw new Error("bad interval accepted");
        },
        (e) => check(e instanceof RangeError, String(e)),
      );
    }
    await queryRange(endpoint, query, time, time, 60).then(
      () => {
        throw new Error("vector accepted as matrix");
      },
      (e) => check(e instanceof TypeError, String(e)),
    );
  }
  query.free();
  rejects(() => query.build());
  return combined;
}

export async function run(prom?: string, vm?: string, time?: number) {
  // @ts-expect-error A dialect is mandatory.
  await open().then(
    () => {
      throw new Error("Missing dialect accepted");
    },
    (e) => check(e instanceof TypeError, "dialect"),
  );
  for (const dialect of [
    "promql",
    "metricsql",
  ] as const satisfies readonly Dialect[]) {
    const session: Session = await open(dialect);
    const other = await open(dialect);
    const isVM = dialect === "metricsql";
    const sum = 'sum by (job) (mc_temperature{job="api"})';
    const saved = isVM
      ? "WITH (factor=2, floor=50) " + sum + " * factor > floor"
      : sum + " * 2 > 50";
    const first = isVM ? [0] : [0, 1];
    const shared = isVM ? [2] : [0, 0];
    const root: Query = measure("parse", "nativesession_parse", () =>
      session.parse(saved),
    );
    const [factor, floor] = measure(
      "prepare",
      "nativesession_parse,nativesession_parse",
      () => [session.parse("3"), session.parse("75")],
    );
    const edits: Edit[] = [
      { path: first, replacement: factor },
      { path: [1], replacement: floor },
    ];
    const before = root.build();
    const edited = measure("edit", "nativesession_replace_many", () =>
      root.replaceMany(edits),
    );
    measure(
      "inspect",
      "nativesession_at_path,nativesession_at_path,nativesession_shares_node",
      () =>
        check(
          edited.atPath(shared).sharesNode(root.atPath(shared)),
          "untouched branch copied",
        ),
    );
    const text = measure("render", "nativesession_build", () => edited.build());
    const reopened = measure("reopen", "nativesession_parse", () =>
      session.parse(text),
    );
    check(
      reopened.build() === text &&
        reopened.atPath(first).build() === "3" &&
        reopened.atPath([1]).build() === "75",
      text,
    );
    check(edited.atPath(first).sharesNode(factor), "replacement copied");
    for (const path of [first, [], [99], [-1], [0.5], [2 ** 32]]) {
      rejects(() => root.replaceMany([edits[0], { path, replacement: floor }]));
    }
    rejects(() => root.replaceMany([...edits].reverse()));
    rejects(
      () => root.replaceMany([{ path: [], replacement: other.parse("2") }]),
      TypeError,
    );
    rejects(() => session.parse("sum("), ParseError);
    rejects(() => session.parse("x".repeat(1_048_576) + "\ud800"), ParseError);
    rejects(() =>
      root.replaceMany([{ path: [], replacement: factor }, edits[1]]),
    );
    check(root.replaceMany([]).sharesNode(root), "empty edit copied root");
    rejects(() => session.parse("\ud800"), TypeError);
    rejects(
      // @ts-expect-error A replacement must be a live handle.
      () => root.replaceMany([{ path: [1], replacement: "2" }]),
      TypeError,
    );
    check(
      root.build() === before &&
        factor.build() === "3" &&
        floor.build() === "75",
      "failure changed input",
    );
    factor.free();
    factor.free();
    rejects(() => root.replaceMany(edits));
    check(edited.build() === text, "free invalidated output");
    const endpoint = isVM ? vm : prom;
    if (endpoint) {
      for (const [query, expected] of [
        [root, "60"],
        [reopened, "90"],
      ] as const) {
        const result: Sample[] = await instantQuery(endpoint, query, time);
        check(
          result.length === 1 &&
            result[0].metric.job === "api" &&
            result[0].value[0] === time &&
            result[0].value[1] === expected,
          JSON.stringify(result),
        );
        console.log(dialect, query.build(), JSON.stringify(result));
      }
      // VictoriaMetrics returns a one-sample vector for this scalar expression.
      if (isVM)
        check(
          (await instantQuery(endpoint, floor, time))[0].value[1] === "75",
          "VM vector",
        );
      else
        await instantQuery(endpoint, floor, time).then(
          () => {
            throw new Error("scalar accepted");
          },
          (e) => check(e instanceof TypeError, String(e)),
        );
    }
    if (!isVM) await responseChecks(root);
    await catalogChecks(session, dialect, endpoint, time);
    const compiled = await rangeChecks(session, dialect, endpoint, time);
    other.close();
    session.close();
    session.close();
    rejects(() => root.build());
    rejects(() => compiled.build());
    rejects(() => session.parse(saved));
    rejects(() => session.compile(Q.fromMetric("cpu")));
    root.free();
  }
}
