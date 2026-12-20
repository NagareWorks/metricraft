// Check the copied ESM programs against the SDK and the playground's WASM builder.
// CI builds the SDK before running generate-sdk.mjs --check-dist.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { cases } from "../tests/cases.mjs";
import { typescriptCode } from "../src/playground/typescript.ts";
import { open } from "../../typescript/dist/index.js";
import { build_query } from "../../typescript/dist/builder.js";

const sdk = new URL("../../typescript/dist/index.js", import.meta.url).href;
const read = (path) =>
  readFileSync(new URL(path, import.meta.url), "utf8").replaceAll("\r\n", "\n");
const calls = JSON.parse(read("../.generated/sdk.en.json"))
  .flatMap((group) => group.methods)
  .filter((m) => m.example);

// Only run repository-owned snippets and fixtures. Keep the shown import, arguments,
// lifetime and output expression intact apart from redirecting the package and log.
async function example(source) {
  const program =
    "export let output;\n" +
    source
      .replace('"@metricraft/sdk"', JSON.stringify(sdk))
      .replace("console.log(", "output = (");
  const { output } = await import(
    "data:text/javascript;base64," + Buffer.from(program).toString("base64")
  );
  assert.equal(typeof output, "string");
  return output;
}

const session = await open("promql");
try {
  const plans = cases().map((c) => c.plan);
  plans.push({
    ...plans[0],
    matchers: [{ label: "job", op: "=", value: 'x"} or up #\n\\\t中文' }],
  });
  for (const plan of plans) {
    assert.equal(
      await example(typescriptCode(plan)),
      build_query(JSON.stringify(plan)),
      JSON.stringify(plan),
    );
  }
  const first = read("../../docs/getting-started.md").match(
    /```ts\n([\s\S]*?)```/,
  )[1];
  assert.equal(
    await example(first),
    'sum by (service) (rate(http_requests_total{environment="production"}[5m]))',
  );
  console.log(
    `Checked the first query and ${plans.length} TypeScript playground snippets.`,
  );
} finally {
  session.close();
}
for (const name of [
  "hour",
  "minute",
  "year",
  "month",
  "day_of_month",
  "day_of_week",
  "day_of_year",
  "days_in_month",
  "range_normalize",
  "union",
]) {
  const call = calls.find((c) => c.id === "ts-function-" + name);
  assert.ok(call?.parameters[0].default, name);
  const empty = call.example.replace(
    /Q\.function\("[^"]+", .*\);/,
    'Q.function("' + name + '");',
  );
  assert.equal(await example(empty), name + "()");
}
for (const call of calls) {
  try {
    const output = await example(call.example);
    const dialect = call.example.includes('open("metricsql"')
      ? "metricsql"
      : "promql";
    const parser = await open(
      dialect,
      call.example.includes("promql-experimental-functions")
        ? { features: ["promql-experimental-functions"] }
        : {},
    );
    try {
      assert.equal(parser.parse(output).build(), output);
    } finally {
      parser.close();
    }
  } catch (e) {
    throw new Error("Failed SDK example: " + call.id, { cause: e });
  }
}
console.log(`Checked ${calls.length} SDK call examples.`);
