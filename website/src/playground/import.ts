import { compileMatchers } from "./matchers.ts";
import { initialPlan, maxFilters, type Plan } from "./model.ts";

export type Dialect = "promql" | "metricsql";
interface Handle {
  fieldsJson(): string;
  children(): Handle[];
  free(): void;
}
export type Parse = (
  text: string,
  options: { mode: Dialect; maxInputBytes: number },
) => Handle;

const sourceOnly = Symbol("source only");
function requireForm(condition: unknown): asserts condition {
  if (!condition) throw sourceOnly;
}

// Rust has already parsed the duration. Only a whole number of seconds fits
// the time-window control. Avoid changing strings such as label values of "5m".
function seconds(duration: string) {
  const part = /(\d+)(ms|s|m|h)/y;
  let ms = 0;
  while (part.lastIndex < duration.length) {
    const match = part.exec(duration);
    requireForm(match);
    const scale = { ms: 1, s: 1000, m: 60000, h: 3600000 } as const;
    ms += Number(match[1]) * scale[match[2] as keyof typeof scale];
  }
  requireForm(ms >= 1000 && ms <= 3600000 && ms % 1000 === 0);
  return ms / 1000;
}

interface Node {
  fields: Record<string, unknown>;
  args: Node[];
}

// The largest possible form has two binary nodes, two signed constants,
// an aggregation, a function, a range and a selector. Stop at that boundary.
function read(root: Handle): Node {
  let remaining = 10;
  function visit(node: Handle): Node {
    requireForm(remaining-- > 0);
    const fields = JSON.parse(node.fieldsJson());
    requireForm(fields.schema === 1);
    if (fields.kind === "range") fields.value = seconds(fields.value);
    const children = node.children();
    try {
      requireForm(children.length <= 2);
      return { fields, args: children.map(visit) };
    } finally {
      for (const child of children) child.free();
    }
  }
  return visit(root);
}

function number(node: Node) {
  const negative = node.fields.kind === "unary" && node.fields.value === "-";
  const { kind, value } = (negative ? node.args[0] : node).fields;
  requireForm(
    kind === "number" && typeof value === "number" && Number.isFinite(value),
  );
  return negative ? -value : value;
}

function control(value: unknown): value is string {
  return (
    typeof value === "string" && value.length <= 256 && !/[\r\n]/.test(value)
  );
}

function project(node: Node): Plan {
  const plan: Plan = {
    ...initialPlan,
    aggregate: "none",
    grouping: "none",
    labels: [],
    rollup: "none",
  };
  if (
    node.fields.kind === "binary" &&
    [">", ">=", "<", "<=", "==", "!="].includes(String(node.fields.operator))
  ) {
    plan.comparison = node.fields.operator as Plan["comparison"];
    plan.threshold = number(node.args[1]);
    node = node.args[0];
  }
  if (node.fields.kind === "binary") {
    const op = node.fields.operator;
    requireForm(["+", "-", "*", "/", "%", "^"].includes(String(op)));
    plan.arithmetic = op === "^" ? "**" : (op as Plan["arithmetic"]);
    const left = ["number", "unary"].includes(String(node.args[0].fields.kind));
    plan.scalarSide = left ? "left" : "right";
    plan.operand = number(node.args[left ? 0 : 1]);
    node = node.args[left ? 1 : 0];
  } else if (node.fields.kind === "unary") {
    plan.arithmetic = node.fields.value === "-" ? "negate" : "positive";
    node = node.args[0];
  }
  if (node.fields.kind === "aggregate") {
    const { name, without, grouping } = node.fields;
    plan.aggregate = name as Plan["aggregate"];
    if (Array.isArray(grouping)) {
      requireForm(
        grouping.every(
          (label) =>
            control(label) &&
            !label.includes(",") &&
            label.trim() === label &&
            label.length > 0,
        ) && control(grouping.join(", ")),
      );
      plan.grouping = without ? "without" : "by";
      plan.labels = grouping;
    }
    node = node.args[0];
  }
  if (node.fields.kind === "function") {
    plan.rollup = node.fields.value as Plan["rollup"];
    const range = node.args[0];
    requireForm(range?.fields.kind === "range");
    plan.window = range.fields.value as number;
    node = range.args[0];
  }
  const { kind, metric, matchers } = node.fields;
  requireForm(
    kind === "selector" && control(metric) && metric && Array.isArray(matchers),
  );
  requireForm(
    matchers.length <= maxFilters &&
      matchers.every(
        (m) =>
          control(m.label) &&
          m.label &&
          m.label !== "__name__" &&
          control(m.value),
      ),
  );
  plan.metric = metric;
  plan.matchers = matchers;
  return plan;
}

// Keep the input in the source editor. Only pass a plan to the UI when
// the exact builder used by the controls reproduces every parsed field.
export function importQuery(
  text: string,
  mode: Dialect,
  parse: Parse,
  build: (input: string) => string,
): Plan | undefined {
  const options = { mode, maxInputBytes: 16384 };
  const root = parse(text, options);
  try {
    if (mode !== "promql") return;
    const original = read(root);
    const plan = project(original);
    let generated: string;
    try {
      generated = build(JSON.stringify(plan));
      compileMatchers(plan.matchers);
    } catch (error) {
      // Builder allowlists, plan size and the local RE2 implementation
      // can all be stricter than the parser.
      if (
        typeof error === "string" ||
        (error instanceof Error &&
          error.message.startsWith("Invalid regex for label"))
      )
        return;
      throw error;
    }
    const rebuilt = parse(generated, options);
    try {
      if (JSON.stringify(read(rebuilt)) === JSON.stringify(original))
        return plan;
    } finally {
      rebuilt.free();
    }
  } catch (error) {
    if (error !== sourceOnly) throw error;
  } finally {
    root.free();
  }
}
