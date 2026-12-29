import {
  open,
  instantQuery,
  BackendError,
  createClient,
  ParseError,
  QueryBuilder as Q,
  queryRange,
  type Series,
} from "@metricraft/sdk";
import type {
  Dialect,
  Diagnostic,
  RuleFile,
  RulePreview,
  RuleEdit,
  Edit,
  NodeFilter,
  Query,
  Sample,
  Session,
} from "@metricraft/sdk";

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

async function operatorChecks(
  session: Session,
  dialect: Dialect,
  endpoint?: string,
  time?: number,
) {
  const sample = Q.fromMetric("mc_temperature");
  const api = sample.whereEq("job", "api").sum({ by: ["job"] });
  const worker = sample.whereEq("job", "worker").sum({ by: ["job"] });
  const left = api.sub(5).mul(2).ne(0).bool();
  const branch = session.compile(left);
  check(
    session.parse(branch.build()).build() === branch.build(),
    "binary roundtrip",
  );
  const ratio = api.div(worker);
  const pending = ratio.groupLeft("team");
  rejects(() => session.compile(pending));
  rejects(() => session.compile(ratio.groupRight().sum()));
  const before = session.compile(pending.on("job")).build();
  const after = session.compile(ratio.on("job").groupLeft("team")).build();
  check(
    before === after && session.parse(before).build() === before,
    "join order",
  );
  if (dialect === "metricsql") {
    const all = ratio.groupRightAll();
    rejects(() => session.compile(all));
    rejects(() => session.compile(ratio.groupLeftAll("src_")));
    const complete = session.compile(all.ignoring("zone")).build();
    check(session.parse(complete).build() === complete, "wildcard join");
  }
  const joined = api.add(worker).on("job");
  const filled = joined.fillLeft(0).fillRight(-1);
  rejects(() => session.compile(api.add(2).bool()));
  rejects(() => session.compile(api.add(worker).on("job").ignoring("env")));
  rejects(() => session.compile(api.between(1, 0)));
  const comparison = session.compile(
    api.gt(worker).bool().on("job").groupLeft("team"),
  );
  check(
    comparison.build().includes("> bool on (job) group_left (team)"),
    comparison.build(),
  );
  if (dialect === "promql") {
    rejects(() => session.compile(filled));
    rejects(() => session.compile(api.default(10)));
    check(session.compile(api.bitAnd(1)).build().includes("bitand"), "bitand");
  } else {
    rejects(() => session.compile(api.bitOr(1)));
    check(
      session
        .compile(api.eq(Q.fromTuple(30, 10)).fill(1))
        .build()
        .includes("=="),
      "tuple filter",
    );
  }
  const enabled =
    dialect === "promql"
      ? await open("promql", { features: ["promql-binop-fill-modifiers"] })
      : session;
  try {
    const q = measure("fill", "nativesession_compile", () =>
      enabled.compile(filled),
    );
    check(enabled.parse(q.build()).build() === q.build(), "fill roundtrip");
    check(!q.diagnose().length && !enabled.diagnose(q.build()).length, "fill enabled");
    check(!session.compile(joined).build().includes("fill"), "source changed");
    check(
      enabled.compile(Q.fromNumericLiteral("0x10")).build() === "16",
      "hexadecimal scalar",
    );
    check(
      enabled.compile(Q.fromNumericLiteral("2MiB")).build() === "2097152",
      "binary size",
    );
    rejects(() => enabled.compile(Q.fromNumericLiteral("0x10 + 2")));
    rejects(() => enabled.compile(api.or(worker).fill(0)));
    rejects(() => enabled.compile(filled.fill(0)));
    if (endpoint) {
      const rows = await instantQuery(endpoint, q, time);
      check(
        rows.length === 2 &&
          rows.some(
            (r) => r.metric.job === "api" && Number(r.value[1]) === 29,
          ) &&
          rows.some(
            (r) => r.metric.job === "worker" && Number(r.value[1]) === 10,
          ),
        "fill results",
      );
    }
  } finally {
    if (enabled !== session) enabled.close();
  }
}
function syntaxChecks(s: Session, dialect: Dialect) {
  const a = Q.fromMetric("a");
  const when = new Date(10000);
  const shared = a.offset("1m").at(when);
  when.setTime(20000);
  rejects(() => a.at(new Date(NaN)), TypeError);
  check(s.compile(shared).build().includes("@ 10"), "timestamp");
  rejects(() => s.compile(shared.at(20)));
  rejects(() => s.compile(a.where("job", "+" as "=", "x")));
  for (const bad of ["", "-", "2m) or up"])
    rejects(() => s.compile(a.offset(bad)));
  const offset = s.compile(a.offset("-5m")).build();
  check(s.parse(offset).build() === offset, "negative offset");
  for (const signed of ["+1", "-+1", "--0"]) {
    if (dialect === "metricsql") rejects(() => s.compile(a.offset(signed)));
    else s.parse(s.compile(a.offset(signed)).build());
  }
  s.parse(s.compile(a.offset("1e-3")).build());
  if (dialect === "promql") {
    const q = s.compile(
      a.rate(Q.function("max_of", Q.function("step"), 60).mul(2)),
    );
    check(s.parse(q.build()).build() === q.build(), "computed duration");
    check(
      s.compile(a.range().anchored().rate()).build().includes("anchored"),
      "range modifier",
    );
    rejects(() => s.compile(a.with({ x: a })));
    rejects(() => s.compile(a.subquery()));
    const negative = Q.fromScalar(1).sub(2);
    for (const invalid of [
      Q.fromScalar(0).parenthesize(),
      negative,
      Q.function("min_of", negative, 1),
    ]) {
      rejects(() => s.compile(a.range(invalid)));
      rejects(() => s.compile(a.subquery(invalid)));
      rejects(() => s.compile(a.subquery("5m", invalid)));
    }
    const positive = s.compile(a.range(negative.add(2))).build();
    check(s.parse(positive).build() === positive, "positive total");
    check(s.parse("a[(0)]").build() === "a[(0)]", "saved duration");
  } else {
    const conditions = Q.fromLabels({ job: "api" }).orSelector(
      Q.fromLabels({ job: "worker" }),
    );
    check(
      s.compile(conditions).build().includes(" or "),
      "selector alternatives",
    );
    const bind = Q.fromMetric("up")
      .whereEq("job", Q.reference("prefix", "string").add("pi"))
      .with({ prefix: "a" });
    check(
      s.parse(s.compile(bind).build()).build() === s.compile(bind).build(),
      "string matcher",
    );
    const params = ["x"];
    const template = Q.template(params, Q.reference("x").rate("5m"));
    const args = [a];
    const bindings = { f: template };
    const draft = Q.templateCall("f", args).with(bindings);
    args.length = 0;
    params[0] = "mutated";
    bindings.f = a;
    const q = measure("WITH", "nativesession_compile", () => s.compile(draft));
    check(q.build() === "WITH (f(x) = rate(x[5m])) (f(a))", q.build());
    check(s.parse(q.build()).build() === q.build(), "WITH roundtrip");
    rejects(() => s.compile(Q.reference("unknown")));
    rejects(() => s.compile(Q.templateCall("f").with({ f: template })));
    rejects(() => s.compile(a.with({ "n) or a": a })));
    const f = Q.template(["x"], Q.reference("x", "string").add("pi"));
    rejects(() => s.compile(Q.templateCall("f", [1], "string").with({ f })));
    const grouped = Q.reference("label", "string").parenthesize();
    rejects(() => s.compile(a.whereEq("job", grouped).with({ label: "a" })));
    rejects(() =>
      s.compile(a.whereNe("job", grouped.add("pi")).with({ label: "a" })),
    );
    const label = Q.templateCall("f", ["a"], "string");
    rejects(() => s.compile(a.whereEq("job", label).with({ f })));
    rejects(() => s.compile(a.whereNe("job", label.add("x")).with({ f })));
    const aliased = s
      .compile(
        a.whereEq("job", Q.reference("label", "string")).with({ f, label }),
      )
      .build();
    check(
      s.parse(aliased).build() === aliased,
      "template result as a bound value",
    );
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

async function inspection(s: Session, other: Session, mode: Dialect) {
  const parsed = ["up", "down"].map(s.parse);
  check(
    parsed.map((q) => q.build()).join() === "up,down",
    "unbound unary parse",
  );
  for (const q of parsed) q.free();
  const shared = Q.fromMetric("up");
  const tree = s.compile(shared.add(shared).add(Q.fromMetric("tail")));
  const original = tree.build();
  const anchored = shared.anchored();
  if (mode === "promql") {
    const instant = s.compile(anchored);
    check(
      instant.build() === s.parse("up anchored").build() &&
        instant.valueType() === "instant",
      "instant anchored",
    );
    check(
      instant.replaceAt([0], s.parse("other")).build() === "other anchored",
      "anchored edit",
    );
    rejects(() => s.compile(shared.sum().anchored()));
  } else rejects(() => s.compile(anchored));
  const leaf = s.parse("ok");
  const filter = {
    kind: "selector",
    name: "up",
    valueType: "instant",
  } as const;
  const paths = measure("find", "nativesession_find", () => tree.find(filter));
  check(
    JSON.stringify(paths) === "[[0,0],[0,1]]",
    "search lost a shared occurrence",
  );
  check(
    JSON.stringify(tree.find({ ...filter, within: [0, 1] })) === "[[0,1]]",
    "relative path",
  );
  const children = measure("children", "nativesession_children", () =>
    tree.children(),
  );
  check(
    children.length === 2 && children[1].fields().metric === "tail",
    "children",
  );
  check(
    children[0].nodeKind() === "binary" &&
      children[0].valueType() === "instant",
    "kind",
  );
  check(children[0].atPath([0]).sharesNode(children[0].atPath([1])), "shared");
  check(
    JSON.parse(tree.toDebugJSON()).nodes.length === 4 && tree.analyze().metrics,
    "diagnostics",
  );
  const { source, positions } = tree.positions(original);
  rejects(() => tree.positions(original + " "), RangeError);
  check(tree.validate() === "" && leaf.validate() === "", "valid expression");
  if (mode === "promql") {
    const compatible = await open("promql", {
      features: [
        "promql-unquoted-utf8-names",
        "promql-extended-range-selectors",
        "promql-duration-expr",
      ],
    });
    try {
      for (const text of [
        '温度{区域="east"}',
        "rate(up[1m] anchored)",
        "up[step() * 2]",
      ]) {
        check(
          compatible.parse(text).build() === s.parse(text).build(),
          "legacy features changed " + text,
        );
      }
    } finally {
      compatible.close();
    }
  }
  check(source === original && positions.length === 5, "positions");
  const first = tree.rewrite(filter, leaf);
  const all = measure("rewrite", "nativesession_rewrite", () =>
    tree.rewrite(filter, leaf, true),
  );
  check(first.atPath(paths[1]).sharesNode(tree.atPath(paths[1])), "first only");
  check(first.build() === tree.replaceAt(paths[0], leaf).build(), "one path");
  check(
    all.atPath([1]).sharesNode(children[1]) &&
      paths.every((p) => all.atPath(p).sharesNode(leaf)),
    "sharing",
  );
  check(
    tree.rewrite({ kind: "binary" }, leaf, true).sharesNode(leaf),
    "nested edit overlap",
  );
  check(tree.rewrite({ name: "missing" }, leaf).sharesNode(tree), "no-op");
  check(s.parse(all.build()).build() === all.build(), "render after rewrite");
  const number = s.parse("4");
  rejects(() => tree.rewrite(filter, number, true));
  rejects(() => tree.rewrite(filter, other.parse("x")), TypeError);
  rejects(() => tree.find({ within: [10] }));
  // @ts-expect-error an unrecognized property cannot silently rewrite the root
  rejects(() => tree.rewrite({ metric: "up" }, leaf), TypeError);
  for (const bad of [
    new Map([["name", "up"]]),
    new Date(),
    { [Symbol()]: "up" },
  ]) {
    rejects(() => tree.find(bad as NodeFilter), TypeError);
    rejects(() => tree.rewrite(bad as NodeFilter, leaf), TypeError);
  }
  const record = Object.assign(Object.create(null), filter);
  check(tree.find(record).length === 2, "plain dictionary");
  check(
    tree.build() === original && number.build() === "4",
    "failed rewrite changed input",
  );
  for (const child of children) child.free();
  rejects(() => children[0].find({}));
  rejects(() => children[0].validate());
  const sourceQuery = "WITH (x=up) x";
  if (mode === "metricsql") {
    const q = s.parseSource(sourceQuery);
    const reference = q.atPath([1]);
    check(
      reference.validate().includes("unbound template reference"),
      "detached reference",
    );
    rejects(() => reference.build());
    check(
      q.renderSource().includes("WITH") && q.resolve().build().includes("up"),
      "resolve template",
    );
    const updated = q.rewrite(filter, leaf, false, "source");
    check(
      updated.resolve().build().includes("ok") &&
        q.renderSource().includes("up"),
      "edit template",
    );
  } else {
    rejects(() => tree.renderSource());
    rejects(() => tree.resolve());
    rejects(() => s.parseSource(sourceQuery));
  }
  const small = await open(mode, { maxWork: 3, maxInputBytes: 8 });
  try {
    rejects(() => small.parse("very_long_name"), ParseError);
    check(small.diagnose("very_long_name")[0]?.code === "query.limit", "text limit");
    rejects(() => small.diagnose("\ud800"), TypeError);
    const wide = small.compile(
      Q.function("label_join", shared, "dst", ",", ...Array(2048).fill("src")),
    );
    check(
      wide.find({ within: [2050], name: "missing" }).length === 0,
      "indexed within",
    );
    rejects(() => wide.find({ name: "missing" }), Error, "maxWork");
    check(wide.atPath([2050]).valueType() === "string", "last argument");
    const bounded = small.compile(shared.add(shared));
    rejects(() => bounded.find(filter), Error, "maxWork");
    rejects(
      () => bounded.rewrite(filter, small.compile(shared), true),
      Error,
      "maxWork",
    );
    check(!!bounded.build(), "search error consumed input");
  } finally {
    small.close();
  }
  await open(mode, { maxDepth: 129 }).then(
    () => {
      throw new Error("depth");
    },
    (e) => check(e instanceof RangeError, "limit"),
  );
}

async function metadataChecks(
  endpoint: string,
  dialect: Dialect,
  time: number,
  session: Session,
  isolated: boolean,
) {
  const url = new URL(endpoint).origin;
  const client = createClient({ url, dialect });
  const handle = session.parse('mc_temperature{job="api"}');
  const opts = { start: new Date((time - 600) * 1000), end: time };
  try {
    if (isolated) {
      for (const [label, expected] of [
        ["http/request", "slash"],
        ["U__http_2f_request", "literal"],
        ["l_雪", "unicode"],
        ["..", "dots"],
      ]) {
        const result = await client.labelValues(label, "mc_label_values", opts);
        check(
          result.data.length === 1 && result.data[0] === expected,
          "label route " + dialect + " " + label,
        );
      }
    }
    const names = await client.labels(handle, opts);
    const values = await client.labelValues(
      "job",
      [handle, 'mc_temperature{job="worker"}'],
      opts,
    );
    const series = await client.series([handle], opts);
    check(
      names.data.includes("job") &&
        values.data.includes("api") &&
        series.data.length > 0 &&
        series.data.every((s) => s.job === "api"),
      "metadata",
    );
    if (
      isolated &&
      typeof window === "undefined" &&
      new URL(url).hostname === "127.0.0.1"
    ) {
      check(await client.health(), "health " + dialect);
      console.log("health", dialect, "ok");
      const sample = {
        query: 'mc_m3_insert{src="' + crypto.randomUUID() + '"}',
        times: [time - 60, time * 1000],
        values: [7, 9],
      };
      if (dialect === "metricsql") {
        await client.insert([sample]);
        await fetch(url + "/internal/force_flush", { method: "POST" }).then(
          (r) => {
            check(r.ok, "fixture flush");
          },
        );
        const readback = await client.queryRange(
          sample.query,
          time - 60,
          time,
          { step: 60, nocache: true },
        );
        check(
          readback.data.resultType === "matrix" &&
            readback.data.result.length === 1 &&
            "values" in readback.data.result[0] &&
            JSON.stringify(readback.data.result[0].values) ===
              JSON.stringify([
                [time - 60, "7"],
                [time, "9"],
              ]),
          "insert readback " + JSON.stringify(readback.data),
        );
        console.log("insert readback", dialect, 7, 9);
      } else {
        await client.insert(sample).then(
          () => {
            throw new Error("Prometheus insert");
          },
          (e) => check(e instanceof TypeError, "unsupported insert"),
        );
      }
    }
    console.log(
      "metadata",
      dialect,
      names.data.length,
      values.data.length,
      series.data.length,
    );
  } finally {
    handle.free();
    client.close();
  }
}
async function insertChecks() {
  let sent = 0;
  const cluster = createClient({
    url: "https://example.invalid/select",
    insertUrl: "https://example.invalid/write",
    accountId: 0,
    dialect: "metricsql",
    fetch: async (target, init) => {
      sent++;
      check(
        new URL(String(target)).pathname ===
          "/write/insert/1/prometheus/api/v1/import/prometheus",
        "insert route",
      );
      check(
        init?.method === "POST" &&
          init.redirect === "error" &&
          init.body ===
            "up 1 1500\nup 2\nup 3 1001\nup 4 1767225600000\nup 5 1780000000000\nup 6 10000000000000\nup 7 10000000000\nup 8 1767225600000\nup 9 1700000000123\nup 10 0\nup 11 10000000000001\nup 12 10000000000001\nup 13 9007199254740991\n",
        "insert body " + init?.body,
      );
      return new Response(null, { status: 204 });
    },
  });
  try {
    await cluster.insert(
      {
        query: "up",
        times: [
          1.5,
          null,
          1.001,
          "2026-01-01T00:00:00Z",
          "1780000000.00099999",
          "1e10",
          "10000000000.00000001",
          "2026-01-01T08:00:00+08:00",
          "1.700000000123e9",
          new Date(0),
          10_000_000_000_001,
          "10000000000001",
          Number.MAX_SAFE_INTEGER,
        ],
        values: ["1", 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
      },
      { accountId: 1 },
    );
    for (const sample of [
      { query: "z\nnew", times: [0], values: [0] },
      { query: "up", times: [], values: [] },
      { query: "up", times: [0], values: ["1\nnext 3"] },
      { query: "up", times: [0], values: [1, 2] },
      ...[
        "not a time",
        "2026-02-29T00:00:00Z",
        "01/02/03",
        "2026-01-01T08:00:00",
        "0x10",
        "Infinity",
        "1e40",
        Number.MAX_SAFE_INTEGER + 1,
        "9007199254740992",
        new Date(NaN),
      ].map((timestamp) => ({ query: "up", times: [timestamp], values: [1] })),
    ])
      await cluster.insert(sample).then(
        () => {
          throw new Error("invalid dataset");
        },
        (e) =>
          check(e instanceof TypeError || e instanceof RangeError, String(e)),
      );
    check(sent === 1, "invalid insert reached HTTP");
  } finally {
    cluster.close();
  }
}
async function clientChecks(
  endpoint: string,
  dialect: Dialect,
  time: number,
  root: Query,
  scalar: Query,
  times: TimeCase[],
) {
  const url = new URL(endpoint).origin;
  const client = createClient({ dialect, url });
  try {
    for (const test of times) {
      // Prometheus also has wire-only cases outside its int64 nanosecond grid.
      if (test.dialect !== dialect || Math.abs(Number(test.start)) > 9223372036)
        continue;
      const end = test.end;
      const startMs = Math.round(Number(test.start) * 1000);
      const { data } = await client.queryRange("vector(1)", undefined, end);
      check(
        data.resultType === "matrix" &&
          data.result.length === 1 &&
          data.result[0].values?.length === 61 &&
          data.result[0].values.every(
            ([t], i) => t === (startMs + i * 60000) / 1000,
          ),
        "early epoch window " + end,
      );
    }
    const { data } = await client.query(scalar, new Date(time * 1000));
    if (dialect === "promql") {
      check(
        data.resultType === "scalar" &&
          data.result[0] === time &&
          data.result[1] === "75",
        "scalar",
      );
      const text = await client.query('"hello"', time);
      check(
        text.data.resultType === "string" && text.data.result[1] === "hello",
        "string",
      );
    } else
      check(
        data.resultType === "vector" &&
          "value" in data.result[0] &&
          data.result[0].value[1] === "75",
        "vector",
      );
    const instant = await client.query(root, time * 1000);
    check(
      instant.data.resultType === "vector" &&
        instant.data.result[0].metric.job === "api",
      "client vector",
    );
    const range = await client.queryRange("vector(1)", undefined, time);
    check(
      range.data.resultType === "matrix" &&
        "values" in range.data.result[0] &&
        range.data.result[0].values?.length === 61 &&
        range.data.result[0].values[0][0] === time - 3600 &&
        range.data.result[0].values[60][1] === "1",
      "client matrix",
    );
    if (dialect === "metricsql") {
      for (const end of [
        String(time * 1000),
        new Date(time * 1000).toISOString(),
      ]) {
        const result = await client.queryRange("vector(1)", undefined, end);
        check(
          result.data.resultType === "matrix" &&
            "values" in result.data.result[0] &&
            result.data.result[0].values?.length === 61 &&
            result.data.result[0].values[0][0] === time - 3600,
          "default start for " + end,
        );
      }
      for (const [start, end] of [
        ["2023-11-14T22:13:20.002Z", 1700000000.002],
        [1700000000.011, "2023-11-14T22:13:20.011Z"],
      ] as const) {
        const { data } = await client.queryRange("vector(1)", start, end);
        check(
          data.resultType === "matrix" && data.result[0].values?.length === 1,
          "equal bounds in mixed timestamp formats",
        );
      }
      const mixed = await client.queryRange(
        "vector(1)",
        String((time - 60) * 1000),
        time,
      );
      check(
        mixed.data.resultType === "matrix" &&
          "values" in mixed.data.result[0] &&
          mixed.data.result[0].values?.length === 2,
        "mixed units",
      );
    }
    await client.query("bad(").then(
      () => {
        throw new Error("malformed query succeeded");
      },
      (e) =>
        check(
          e instanceof BackendError && e.status >= 400,
          "backend error " + e,
        ),
    );
    console.log(
      "async",
      dialect,
      data.resultType,
      range.data.result[0].values.length,
    );
  } finally {
    client.close();
  }
  client.close();
  check(client.isClosed(), "closed");
  await client.query(root).then(
    () => {
      throw new Error("closed client");
    },
    (e) => check(String(e).includes("closed"), "closed"),
  );
}

async function responseBudgetChecks(url: string) {
  const dialect = "promql";
  for (const maxResponseBytes of [0, -1, 1.5, Infinity])
    rejects(() => createClient({ url, dialect, maxResponseBytes }), RangeError);
  for (const status of [200, 502]) {
    let cancelled = false;
    let pulls = 0;
    const client = createClient({
      url,
      dialect,
      maxResponseBytes: 64,
      fetch: async () =>
        new Response(
          new ReadableStream<Uint8Array>({
            pull(controller) {
              if (++pulls > 12) controller.close();
              else controller.enqueue(new Uint8Array(40));
            },
            cancel() {
              cancelled = true;
            },
          }),
          { status },
        ),
    });
    try {
      await client.query("up").then(
        () => {
          throw new Error("expected response limit");
        },
        (e) =>
          check(
            e instanceof RangeError && cancelled && pulls < 12,
            "stream budget " + status,
          ),
      );
    } finally {
      client.close();
    }
  }
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      status: "success",
      warnings: ["中"],
      data: {
        resultType: "matrix",
        result: [
          {
            metric: {},
            values: [
              [1, "1"],
              [3, "3"],
            ],
            histograms: [[2, { count: "1", sum: "1" }]],
          },
        ],
      },
    }),
  );
  const split = bytes.indexOf(0xe4) + 1;
  const exact = createClient({
    url,
    dialect,
    maxResponseBytes: bytes.length,
    fetch: async () =>
      new Response(
        new ReadableStream({
          start(c) {
            c.enqueue(bytes.slice(0, split));
            c.enqueue(bytes.slice(split));
            c.close();
          },
        }),
      ),
  });
  try {
    const reply = await exact.queryRange("up", 1, 3);
    check(reply.warnings?.[0] === "中", "split UTF-8 at exact byte limit");
  } finally {
    exact.close();
  }
}

interface TimeCase {
  dialect: Dialect;
  time: string | number;
  wire: string;
  end: string | number;
  until: string;
  start: string;
}

async function checkClientDialect(session: Session, source: Dialect) {
  const query = session.parse(
    source === "metricsql" ? "up default 0" : "histogram_count(up)",
  );
  const text = query.build();
  const requests: URLSearchParams[] = [];
  const client = createClient({
    url: "https://example.invalid",
    dialect: source === "metricsql" ? "promql" : "metricsql",
    fetch: async (input) => {
      const url = new URL(String(input));
      requests.push(url.searchParams);
      const data = url.pathname.endsWith("/series")
        ? []
        : { resultType: "vector", result: [] };
      return Response.json({ status: "success", data });
    },
  });
  try {
    // Live handles render in the source session. Saved text passes through verbatim.
    await client.query(query);
    await client.series([query, " up "]);
    await client.query(" " + text);
    check(requests[0].get("query") === text, "session dialect");
    const selectors = requests[1].getAll("match[]");
    check(selectors[0] === text && selectors[1] === " up ", "selectors");
    check(requests[2].get("query") === " " + text, "saved text");
  } finally {
    client.close();
    query.free();
  }
}

async function transportChecks(cases: TimeCase[]) {
  const prom = createClient({
    dialect: "promql",
    url: "https://example.invalid",
    fetch: async () => {
      throw new Error("Reversed Prometheus bounds reached HTTP");
    },
  });
  try {
    await prom.queryRange("up", "2024-01-01T00:00:00.0015Z", 1704067200.0009).then(
      () => { throw new Error("Reversed Prometheus bounds accepted"); },
      (e) => check(e instanceof RangeError, String(e)),
    );
  } finally {
    prom.close();
  }
  for (const { dialect, time, wire, end, until, start } of cases) {
    const probe = createClient({
      url: "https://example.invalid",
      dialect,
      fetch: async (input) => {
        const { pathname, searchParams: p } = new URL(String(input));
        const metadata = pathname.endsWith("/labels");
        if (pathname.endsWith("/query")) {
          check(p.get("time") === wire, "instant " + time);
        } else {
          check(p.get("start") === (metadata ? wire : start), "start " + end);
          check(p.get("end") === until, "end " + end);
        }
        const data = metadata ? [] : { resultType: "matrix", result: [] };
        return Response.json({ status: "success", data });
      },
    });
    try {
      await probe.query("up", time);
      await probe.queryRange("up", undefined, end);
      await probe.labels(undefined, { start: time, end });
    } finally {
      probe.close();
    }
  }
  const url = "https://example.invalid/prefix/";
  await responseBudgetChecks(url);
  rejects(() => createClient({ dialect: "promql", url: url + "?" }), TypeError);
  let target: URL | undefined;
  const headers = new Headers({ "X-Test": "v1" });
  const client = createClient({
    url,
    dialect: "metricsql",
    headers,
    accountId: 2,
    fetch: async (input, init) => {
      target = new URL(String(input));
      check(
        new Headers(init?.headers).get("X-Test") === "v1",
        "headers changed",
      );
      return Response.json({
        status: "success",
        data: {
          resultType: "vector",
          result: [
            {
              metric: {},
              histogram: [
                1,
                { count: "1", sum: "2", buckets: [[0, "1", "2", "1"]] },
              ],
            },
          ],
        },
        warnings: ["sample warning"],
        stats: { seriesFetched: "1" },
        isPartial: true,
      });
    },
  });
  headers.set("X-Test", "v2");
  const source = 'a{job="a&b"}';
  const reply = await client.query(source, 12, {
    accountId: 3,
    extraLabel: { env: "prod" },
    extraFilters: ["x", "y"],
    trace: true,
    nocache: true,
    roundDigits: 2,
    limit: 1,
    customParams: { x: ["y", "z"] },
  });
  check(
    reply.isPartial &&
      reply.stats?.seriesFetched === "1" &&
      reply.warnings?.[0] === "sample warning",
    "metadata",
  );
  check(
    target?.pathname === "/prefix/select/3/prometheus/api/v1/query",
    "cluster route",
  );
  const params = target.searchParams;
  check(
    params.get("query") === source &&
      params.getAll("extra_filters[]").join() === "x,y" &&
      params.getAll("x").join() === "y,z" &&
      params.get("extra_label") === "env=prod" &&
      params.get("round_digits") === "2",
    "params",
  );
  for (const p of [
    client.query(source, undefined, { accountId: -1 }),
    client.query(source, undefined, { customParams: { query: "overridden" } }),
    client.queryRange(source, 10, 1),
    client.query(source, 9_500_000_000),
    client.query(source, new Date(9_500_000_000_000)),
    client.queryRange(source, undefined, 9_500_000_000),
    client.queryRange(source, undefined, new Date(9_500_000_000_000)),
    client.queryRange(source, -1, 1000),
    client.queryRange(source, undefined, "now"),
    client.queryRange(source, undefined, "2026-01-01T12:00:00"),
    client.queryRange(source, undefined, "2026"),
    client.queryRange(source, 1, 5, { step: 0 }),
  ]) {
    await p.then(
      () => {
        throw new Error("invalid input");
      },
      (e) => check(e instanceof RangeError || e instanceof TypeError, "input"),
    );
  }
  client.close();
  for (const data of [
    { resultType: "scalar", result: [1, "bad"] },
    {
      resultType: "matrix",
      result: [
        {
          metric: {},
          values: [
            [1, "1"],
            [3, "2"],
          ],
          histograms: [
            [2, { count: "1", sum: "1" }],
            [3, { count: "1", sum: "2" }],
          ],
        },
      ],
    },
    {
      resultType: "matrix",
      result: [
        {
          metric: {},
          values: [
            [2, "2"],
            [1, "1"],
          ],
        },
      ],
    },
    { resultType: "vector", result: [{ metric: {}, histogram: [1, {}] }] },
  ]) {
    const invalid = createClient({
      dialect: "promql",
      url,
      fetch: async () => Response.json({ status: "success", data }),
    });
    await invalid.query("a").then(
      () => {
        throw new Error("invalid response");
      },
      (e) => check(e instanceof TypeError, "shape"),
    );
    invalid.close();
  }
  const hanging: typeof fetch = (_req, init) =>
    new Promise((_resolve, reject) =>
      init?.signal?.addEventListener("abort", () =>
        reject(init.signal?.reason),
      ),
    );
  for (const mode of ["abort", "timeout", "close"]) {
    const ctrl = new AbortController();
    const pending = createClient({
      dialect: "promql",
      url,
      fetch: hanging,
      timeoutMs: mode === "timeout" ? 10 : 2000,
    });
    const call = pending.query("a", undefined, { signal: ctrl.signal });
    if (mode === "close") pending.close();
    if (mode === "abort") ctrl.abort();
    await call.then(
      () => {
        throw new Error("cancelled");
      },
      (e) =>
        check(
          e.name === (mode === "timeout" ? "TimeoutError" : "AbortError"),
          "cancel " + e,
        ),
    );
    pending.close();
  }
}
interface SharedQuery {
  dialect: Dialect;
  input: string;
  output?: string;
  error?: string;
  start?: number;
  end?: number;
}

function checkSharedQuery(session: Session, test: SharedQuery) {
  let query: Query;
  try {
    query = session.parse(test.input);
  } catch (e) {
    check(
      e instanceof ParseError &&
        e.kind === test.error &&
        e.start === test.start &&
        e.end === test.end,
      "unexpected rejection of " + test.input,
    );
    return;
  }
  try {
    check(query.build() === test.output, "unexpected output for " + test.input);
  } finally {
    query.free();
  }
}

interface DiagnosticCase {
  dialect: Dialect;
  text: string;
  expected: Omit<Diagnostic, "reason">[];
}

function checkDiagnostics(session: Session, test: DiagnosticCase) {
  const report = measure("diagnose text", "nativesession_diagnose_text", () =>
    session.diagnose(test.text),
  );
  check(report.length === test.expected.length, test.text);
  report.forEach((item, i) => {
    const want = test.expected[i];
    check(
      item.reason && item.code === want.code && item.severity === want.severity &&
        JSON.stringify(item.path) === JSON.stringify(want.path) &&
        JSON.stringify(item.span) === JSON.stringify(want.span),
      test.text,
    );
  });
  if (report[0]?.severity === "error") return;
  const parsed = session.parse(test.text);
  const issues = measure("diagnose AST", "nativesession_diagnose", () =>
    parsed.diagnose(),
  );
  parsed.free();
  check(JSON.stringify(report) === JSON.stringify(issues), test.text);
  rejects(() => parsed.diagnose());
}

function checkPreview(session: Session, other: Session, yaml: string): RulePreview {
  const up = session.parse("up");
  check(!("packRules" in up.constructor), "raw native IDs exposed");
  const first: RuleEdit = { group: 0, rule: 0, replacement: up };
  const preview = measure("preview rules", "nativesession_preview_rules", () =>
    session.previewRules("alerts.yml", yaml, [
      { ...first, group: 1 }, { ...first, rule: 2 }, first,
    ]),
  );
  const expected = yaml.replace('up{job="服务"} + )', "up").replace("median(up)", "'up'");
  check(preview.source === expected, "unrelated YAML changed");
  check(preview.changes.length === 2 && preview.changes[0].group === 0 &&
    preview.changes[1].group === 1 && preview.changes[1].before === "median(up)" &&
    preview.changes[1].after === "up", "unexpected diff");
  const foreign = other.parse("up");
  rejects(() => session.previewRules("a", yaml, [first, { ...first, replacement: foreign }]), TypeError);
  foreign.free();
  for (const rule of [0, 99, -1, 0.5, 2 ** 32])
    rejects(() => session.previewRules("a", yaml, [first, { ...first, rule }]));
  check(up.build() === "up", "replacement lost after rejected batch");
  check(!session.previewRules("a", expected, [first]).changes.length, "canonical no-op");
  check(session.previewRules("a", yaml, []).source === yaml, "empty batch");
  up.free();
  rejects(() => session.previewRules("a", yaml, [first]));
  return preview;
}

function checkRules(session: Session, dialect: Dialect, yaml: string): RuleFile {
  const file: RuleFile = measure("inspect rules", "nativesession_inspect_rules", () =>
    session.inspectRules("alerts.yml", yaml),
  );
  const [first, second] = file.groups;
  check(file.path === "alerts.yml" && first.name === "服务" && second.name === first.name, "groups");
  const [broken, risky, good] = first.rules;
  check(broken.name === risky.name && broken.kind === "alert" && good.kind === "record", "identity");
  check(broken.diagnostics[0].span?.join() === "19,20", "decoded UTF-8 span");
  check(risky.diagnostics[0].code === "counter.aggregate_before_rate", "warning");
  check(!good.diagnostics.length, "valid sibling");
  check(second.rules[0].diagnostics.length === (dialect === "promql" ? 1 : 0), "rule dialect");
  for (const group of file.groups)
    for (const rule of group.rules)
      check(JSON.stringify(rule.diagnostics) === JSON.stringify(session.diagnose(rule.expr)), rule.name);
  rejects(() => session.inspectRules("bad", "groups: [{name: api}]"));
  rejects(() => session.inspectRules("bad", "\ud800"), TypeError);
  return file;
}

export async function run(
  times: TimeCase[],
  queries: SharedQuery[],
  diagnostics: DiagnosticCase[],
  yaml: string,
  prom?: string,
  vm?: string,
  time?: number,
  isolated = false,
) {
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
    for (const test of queries)
      if (test.dialect === dialect) checkSharedQuery(session, test);
    const file = checkRules(session, dialect, yaml);
    const rulePreview = checkPreview(session, other, yaml);
    for (const test of diagnostics)
      if (test.dialect === dialect) checkDiagnostics(session, test);
    const risky = Q.fromMetric("requests_total").sum().subquery("5m", "1m").rate();
    const built = session.compile(risky.add(risky));
    const findings = built.diagnose();
    check(
      JSON.stringify(findings.map((d) => d.path)) === "[[0],[1]]" &&
        findings.every((d) => d.code === "counter.aggregate_before_rate"),
      "compiled occurrences",
    );
    built.free();
    await checkClientDialect(session, dialect);
    await inspection(session, other, dialect);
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
    if (!isVM) {
      await transportChecks(times);
      await insertChecks();
    }
    const endpoint = isVM ? vm : prom;
    if (endpoint && time !== undefined) {
      await clientChecks(endpoint, dialect, time, root, floor, times);
      await metadataChecks(endpoint, dialect, time, session, isolated);
    }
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
    syntaxChecks(session, dialect);
    await operatorChecks(session, dialect, endpoint, time);
    const compiled = await rangeChecks(session, dialect, endpoint, time);
    other.close();
    session.close();
    rejects(() => session.previewRules("closed", yaml, []));
    check(rulePreview.changes[0].name === "Traffic", "preview survives close");
    rejects(() => session.inspectRules("closed", yaml));
    check(file.groups[0].rules[2].expr === "up", "report survives session close");
    rejects(() => session.diagnose("up"));
    session.close();
    rejects(() => root.build());
    rejects(() => compiled.build());
    rejects(() => session.parse(saved));
    rejects(() => session.compile(Q.fromMetric("cpu")));
    root.free();
  }
}
