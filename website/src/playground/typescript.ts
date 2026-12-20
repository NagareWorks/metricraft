import type { Plan } from "./model.ts";

// This is the public ESM API. Keep the snippet valid as both JavaScript and TypeScript.
export function typescriptCode(plan: Plan) {
  const quote = (s: string) => JSON.stringify(s);
  const methods = {
    "=": "whereEq",
    "!=": "whereNe",
    "=~": "whereRegex",
    "!~": "whereNotRegex",
  };
  const lines = [
    'import { open, QueryBuilder as Q } from "@metricraft/sdk";',
    "",
    'const session = await open("promql");',
    "try {",
    "  const metric = Q.fromMetric(" + quote(plan.metric) + ")",
  ];
  for (const { label, op, value } of plan.matchers) {
    lines.push(`    .${methods[op]}(${quote(label)}, ${quote(value)})`);
  }
  let expression = "metric";
  const window = quote(plan.window + "s");
  if (plan.rollup === "rate") lines.push(`    .rate(${window})`);
  else if (plan.rollup !== "none") {
    lines.push(`    .range(${window})`);
    expression = `Q.function("${plan.rollup}", metric)`;
  }
  lines[lines.length - 1] += ";";
  if (plan.aggregate !== "none") {
    const labels = plan.labels.map(quote).join(", ");
    if (plan.aggregate === "sum") {
      const group =
        plan.grouping === "none" ? "" : `{ ${plan.grouping}: [${labels}] }`;
      expression += `.sum(${group})`;
    } else {
      expression = `Q.aggregate("${plan.aggregate}", ${expression})`;
      if (plan.grouping !== "none")
        expression += `.${plan.grouping}(${labels})`;
    }
  }
  const ops = {
    "+": "add",
    "-": "sub",
    "*": "mul",
    "/": "div",
    "%": "mod",
    "**": "pow",
  };
  if (plan.arithmetic === "negate" || plan.arithmetic === "positive")
    expression += plan.arithmetic === "negate" ? ".negative()" : ".positive()";
  else if (plan.arithmetic !== "none") {
    const op = ops[plan.arithmetic];
    expression =
      plan.scalarSide === "left"
        ? `Q.fromScalar(${plan.operand}).${op}(${expression})`
        : `${expression}.${op}(${plan.operand})`;
  }
  const cmp = {
    ">": "gt",
    ">=": "ge",
    "<": "lt",
    "<=": "le",
    "==": "eq",
    "!=": "ne",
  };
  if (plan.comparison !== "none")
    expression += `.${cmp[plan.comparison]}(${plan.threshold})`;
  lines.push(
    `  const query = session.compile(${expression});`,
    "  console.log(query.build());",
    "} finally {",
    "  session.close();",
    "}",
  );
  return lines.join("\n");
}
