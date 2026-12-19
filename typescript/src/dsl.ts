// Persistent construction steps. Rust owns expression types, validation and rendering.
type Step = readonly [string, string, string, readonly QueryBuilder[]];
const steps = new WeakMap<QueryBuilder, Step>();
const owner = Symbol();
const maxNodes = 100_000;

function text(value: string): string {
  if (typeof value !== "string") throw new TypeError("Expected a string");
  return value;
}

export class QueryBuilder {
  private constructor(
    key: symbol,
    op: string,
    a = "",
    b = "",
    children: readonly QueryBuilder[] = [],
  ) {
    if (key !== owner) throw new TypeError("Use QueryBuilder.fromMetric()");
    steps.set(this, [op, a, b, children]);
    Object.freeze(this);
  }

  static fromMetric(name: string): QueryBuilder {
    return new QueryBuilder(owner, "metric", text(name));
  }

  static fromScalar(value: number): QueryBuilder {
    if (!Number.isFinite(value))
      throw new TypeError("Expected a finite number");
    return new QueryBuilder(
      owner,
      "number",
      Object.is(value, -0) ? "-0" : String(value),
    );
  }

  static fromNumericLiteral(value: string): QueryBuilder {
    return new QueryBuilder(owner, "numeric_literal", text(value));
  }
  static fromDuration(value: string): QueryBuilder {
    return new QueryBuilder(owner, "duration_literal", text(value));
  }

  static fromString(value: string): QueryBuilder {
    return new QueryBuilder(owner, "string", text(value));
  }

  static fromLabels(labels: Readonly<Record<string, string>>): QueryBuilder {
    if (!labels || typeof labels !== "object" || Array.isArray(labels))
      throw new TypeError("Expected a label record");
    const fields = Object.entries(labels).flatMap(([name, value]) => [
      QueryBuilder.fromString(name),
      QueryBuilder.fromString(value),
    ]);
    return new QueryBuilder(owner, "selector", "", "", fields);
  }

  static #input(value: QueryBuilder | string | number): QueryBuilder {
    if (typeof value === "string") return QueryBuilder.fromString(value);
    if (typeof value === "number") return QueryBuilder.fromScalar(value);
    if (!steps.has(value))
      throw new TypeError("Expected a builder, number or string");
    return value;
  }

  static fromTuple(
    ...values: (QueryBuilder | string | number)[]
  ): QueryBuilder {
    return new QueryBuilder(
      owner,
      "tuple",
      "",
      "",
      values.map(QueryBuilder.#input),
    );
  }

  static function(
    name: string,
    ...args: (QueryBuilder | string | number)[]
  ): QueryBuilder {
    return new QueryBuilder(
      owner,
      "call",
      text(name),
      "",
      args.map(QueryBuilder.#input),
    );
  }

  static aggregate(
    name: string,
    ...args: (QueryBuilder | string | number)[]
  ): QueryBuilder {
    return new QueryBuilder(
      owner,
      "aggregate",
      text(name),
      "",
      args.map(QueryBuilder.#input),
    );
  }

  range(window: string | QueryBuilder = "5m"): QueryBuilder {
    return typeof window === "string"
      ? new QueryBuilder(owner, "range", window, "", [this])
      : new QueryBuilder(owner, "range_expr", "", "", [this, window]);
  }

  subquery(
    window?: string | QueryBuilder,
    step?: string | QueryBuilder,
  ): QueryBuilder {
    if (typeof window !== "object" && typeof step !== "object") {
      return new QueryBuilder(
        owner,
        "subquery",
        window === undefined ? "" : text(window),
        step === undefined ? "" : text(step),
        [this],
      );
    }
    const duration = (input: string | QueryBuilder): QueryBuilder => {
      if (typeof input === "string") return QueryBuilder.fromDuration(input);
      if (!steps.has(input))
        throw new TypeError("Expected a duration or a builder");
      return input;
    };
    if (window === undefined)
      throw new TypeError("A computed subquery requires a window");
    const args: QueryBuilder[] = [this, duration(window)];
    if (step !== undefined && step !== "") args.push(duration(step));
    return new QueryBuilder(owner, "subquery_expr", "", "", args);
  }

  offset(duration: string | QueryBuilder): QueryBuilder {
    return typeof duration === "string"
      ? new QueryBuilder(owner, "offset", duration, "", [this])
      : new QueryBuilder(owner, "offset_expr", "", "", [this, duration]);
  }
  at(
    timestamp:
      | number
      | Date
      | "start"
      | "end"
      | "start()"
      | "end()"
      | QueryBuilder,
  ): QueryBuilder {
    if (timestamp instanceof QueryBuilder && steps.has(timestamp))
      return new QueryBuilder(owner, "at_expr", "", "", [this, timestamp]);
    if (timestamp instanceof Date) timestamp = timestamp.getTime() / 1000;
    if (typeof timestamp === "number" && Number.isFinite(timestamp))
      return new QueryBuilder(owner, "at", String(timestamp), "", [this]);
    if (
      timestamp === "start" ||
      timestamp === "end" ||
      timestamp === "start()" ||
      timestamp === "end()"
    )
      return new QueryBuilder(owner, "at", timestamp.replace("()", ""), "", [
        this,
      ]);
    throw new TypeError("Expected a timestamp, Date, start, end or builder");
  }
  anchored(): QueryBuilder {
    return new QueryBuilder(owner, "anchored", "", "", [this]);
  }
  smoothed(): QueryBuilder {
    return new QueryBuilder(owner, "smoothed", "", "", [this]);
  }
  limit(count: number): QueryBuilder {
    return new QueryBuilder(owner, "aggregate_limit", "", "", [
      this,
      QueryBuilder.fromScalar(count),
    ]);
  }
  orSelector(...others: QueryBuilder[]): QueryBuilder {
    return new QueryBuilder(owner, "selector_or", "", "", [this, ...others]);
  }

  static reference(
    name: string,
    kind: "instant" | "range" | "string" | "scalar" = "instant",
  ): QueryBuilder {
    return new QueryBuilder(owner, "reference", text(name), text(kind));
  }
  static templateCall(
    name: string,
    args: readonly (QueryBuilder | number | string)[] = [],
    kind: "instant" | "range" | "string" | "scalar" = "instant",
  ): QueryBuilder {
    if (!Array.isArray(args))
      throw new TypeError("Expected template arguments");
    return new QueryBuilder(
      owner,
      "template_call",
      text(name),
      text(kind),
      Array.from(args, QueryBuilder.#input),
    );
  }
  static template(
    parameters: readonly string[],
    body: QueryBuilder | number | string,
  ): QueryBuilder {
    if (!Array.isArray(parameters))
      throw new TypeError("Expected template parameters");
    return new QueryBuilder(owner, "template", "", "", [
      ...Array.from(parameters, QueryBuilder.fromString),
      QueryBuilder.#input(body),
    ]);
  }
  with(
    bindings: Readonly<Record<string, QueryBuilder | number | string>>,
  ): QueryBuilder {
    if (!bindings || typeof bindings !== "object" || Array.isArray(bindings))
      throw new TypeError("Expected named bindings");
    const args: QueryBuilder[] = [this];
    for (const [name, value] of Object.entries(bindings))
      args.push(QueryBuilder.fromString(name), QueryBuilder.#input(value));
    return new QueryBuilder(owner, "with", "", "", args);
  }

  where(
    label: string,
    op: "=" | "!=" | "=~" | "!~",
    value: string | QueryBuilder | null,
  ): QueryBuilder {
    if (op !== "=" && op !== "!=" && op !== "=~" && op !== "!~")
      throw new TypeError("Expected a label matcher");
    if (value !== null && typeof value !== "string") {
      if (!steps.has(value))
        throw new TypeError("Expected a string or builder");
      return new QueryBuilder(owner, "match_expr", text(label), op, [
        this,
        value,
      ]);
    }
    return new QueryBuilder(
      owner,
      op,
      text(label),
      value === null ? "" : text(value),
      [this],
    );
  }

  whereEq(label: string, value: string | QueryBuilder | null): QueryBuilder {
    return this.where(label, "=", value);
  }

  whereNe(label: string, value: string | QueryBuilder | null): QueryBuilder {
    return this.where(label, "!=", value);
  }

  whereRegex(label: string, value: string | QueryBuilder | null): QueryBuilder {
    return this.where(label, "=~", value);
  }

  whereNotRegex(
    label: string,
    value: string | QueryBuilder | null,
  ): QueryBuilder {
    return this.where(label, "!~", value);
  }

  rate(window?: string | QueryBuilder): QueryBuilder {
    return QueryBuilder.function(
      "rate",
      window === undefined ? this : this.range(window),
    );
  }

  sum(
    group?:
      | { readonly by: readonly string[]; readonly without?: never }
      | { readonly without: readonly string[]; readonly by?: never },
  ): QueryBuilder {
    const total = QueryBuilder.aggregate("sum", this);
    if (group === undefined) return total;
    const keys = Object.keys(group);
    const op = keys[0];
    if (keys.length !== 1 || (op !== "by" && op !== "without"))
      throw new TypeError("Choose by or without");
    const labels = group[op];
    if (!Array.isArray(labels)) throw new TypeError("Expected grouping labels");
    return total.#group(op, labels);
  }

  by(...labels: string[]): QueryBuilder {
    return this.#group("by", labels);
  }
  without(...labels: string[]): QueryBuilder {
    return this.#group("without", labels);
  }

  #group(op: string, labels: readonly string[]): QueryBuilder {
    const count = labels.length;
    if (count > maxNodes) throw new RangeError("Too many grouping labels");
    const children: QueryBuilder[] = [this];
    for (let i = 0; i < count; i++)
      children.push(QueryBuilder.fromString(labels[i]));
    return new QueryBuilder(owner, op, "", "", children);
  }

  #binary(op: string, other: number | QueryBuilder): QueryBuilder {
    if (typeof other === "number") other = QueryBuilder.fromScalar(other);
    if (!steps.has(other))
      throw new TypeError("Expected a finite number or QueryBuilder");
    return new QueryBuilder(owner, op, "", "", [this, other]);
  }

  sub(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("-", other);
  }
  mul(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("*", other);
  }
  mod(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("%", other);
  }
  pow(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("^", other);
  }
  atan2(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("atan2", other);
  }
  eq(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("==", other);
  }
  ne(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("compare_ne", other);
  }
  ge(other: number | QueryBuilder): QueryBuilder {
    return this.#binary(">=", other);
  }
  lt(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("<", other);
  }
  le(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("<=", other);
  }
  and(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("and", other);
  }
  or(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("or", other);
  }
  unless(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("unless", other);
  }
  bitAnd(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("bitand", other);
  }
  bitOr(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("bitor", other);
  }
  bitXor(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("bitxor", other);
  }
  default(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("default", other);
  }
  if(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("if", other);
  }
  ifNot(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("ifnot", other);
  }
  trimUpper(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("</", other);
  }
  trimLower(other: number | QueryBuilder): QueryBuilder {
    return this.#binary(">/", other);
  }
  negative(): QueryBuilder {
    return new QueryBuilder(owner, "negate", "", "", [this]);
  }
  positive(): QueryBuilder {
    return new QueryBuilder(owner, "positive", "", "", [this]);
  }
  parenthesize(): QueryBuilder {
    return new QueryBuilder(owner, "parenthesize", "", "", [this]);
  }
  bool(): QueryBuilder {
    return new QueryBuilder(owner, "bool", "", "", [this]);
  }
  keepMetricNames(): QueryBuilder {
    return new QueryBuilder(owner, "keep_metric_names", "", "", [this]);
  }
  on(...labels: string[]): QueryBuilder {
    return this.#group("on", labels);
  }
  ignoring(...labels: string[]): QueryBuilder {
    return this.#group("ignoring", labels);
  }
  groupLeft(...labels: string[]): QueryBuilder {
    return this.#group("group_left", labels);
  }
  groupRight(...labels: string[]): QueryBuilder {
    return this.#group("group_right", labels);
  }
  groupLeftAll(prefix: string = ""): QueryBuilder {
    return new QueryBuilder(owner, "group_left_all", text(prefix), "", [this]);
  }
  groupRightAll(prefix: string = ""): QueryBuilder {
    return new QueryBuilder(owner, "group_right_all", text(prefix), "", [this]);
  }
  fill(value: number): QueryBuilder {
    return new QueryBuilder(owner, "fill", "", "", [
      this,
      QueryBuilder.fromScalar(value),
    ]);
  }
  fillLeft(value: number): QueryBuilder {
    return new QueryBuilder(owner, "fill_left", "", "", [
      this,
      QueryBuilder.fromScalar(value),
    ]);
  }
  fillRight(value: number): QueryBuilder {
    return new QueryBuilder(owner, "fill_right", "", "", [
      this,
      QueryBuilder.fromScalar(value),
    ]);
  }
  between(minimum: number, maximum: number): QueryBuilder {
    return new QueryBuilder(owner, "between", "", "", [
      this,
      QueryBuilder.fromScalar(minimum),
      QueryBuilder.fromScalar(maximum),
    ]);
  }
  div(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("/", other);
  }
  add(other: number | string | QueryBuilder): QueryBuilder {
    return this.#binary(
      "+",
      typeof other === "string" ? QueryBuilder.fromString(other) : other,
    );
  }
  gt(other: number | QueryBuilder): QueryBuilder {
    return this.#binary(">", other);
  }
}

// Emit each distinct step once, children first. No recursion or expanded tree.
export function encode(root: QueryBuilder): string {
  const ids = new Map<QueryBuilder, number>();
  const plan: [string, string, string, number[]][] = [];
  const stack = [{ node: root, next: 0 }];
  let work = 0;
  while (stack.length) {
    const frame = stack[stack.length - 1];
    const current = frame.node;
    const step = steps.get(current);
    if (!step) throw new TypeError("Expected a QueryBuilder");
    const [op, a, b, args] = step;
    if (frame.next < args.length) {
      const child = args[frame.next++];
      if (ids.has(child)) continue;
      if (stack.length >= maxNodes) throw new RangeError("Builder too deep");
      stack.push({ node: child, next: 0 });
      continue;
    }
    stack.pop();
    work += a.length + b.length + args.length + 1;
    if (work > 1_048_576 || plan.length >= maxNodes)
      throw new RangeError("Builder plan too large");
    ids.set(current, plan.length);
    plan.push([op, a, b, args.map((child) => ids.get(child)!)]);
  }
  return JSON.stringify(plan);
}
