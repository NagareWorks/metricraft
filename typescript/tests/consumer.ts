import { open, instantQuery, ParseError } from "@metricraft/sdk";
import type { Dialect, Edit, Query, Sample, Session } from "@metricraft/sdk";

function check(ok: unknown, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

function rejects(
  fn: () => unknown,
  kind: new (...args: never[]) => Error = Error,
) {
  try {
    fn();
  } catch (error) {
    check(error instanceof kind, String(error));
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
    other.close();
    session.close();
    session.close();
    rejects(() => root.build());
    rejects(() => session.parse(saved));
    root.free();
  }
}
