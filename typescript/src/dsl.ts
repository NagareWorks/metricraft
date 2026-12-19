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

  #matcher(op: string, label: string, value: string | null): QueryBuilder {
    return new QueryBuilder(
      owner,
      op,
      text(label),
      value === null ? "" : text(value),
      [this],
    );
  }

  whereEq(label: string, value: string | null): QueryBuilder {
    return this.#matcher("=", label, value);
  }

  whereNe(label: string, value: string | null): QueryBuilder {
    return this.#matcher("!=", label, value);
  }

  whereRegex(label: string, value: string | null): QueryBuilder {
    return this.#matcher("=~", label, value);
  }

  whereNotRegex(label: string, value: string | null): QueryBuilder {
    return this.#matcher("!~", label, value);
  }

  rate(window?: string): QueryBuilder {
    const input =
      window === undefined
        ? this
        : new QueryBuilder(owner, "range", text(window), "", [this]);
    return new QueryBuilder(owner, "rate", "", "", [input]);
  }

  sum(
    group?:
      | { readonly by: readonly string[]; readonly without?: never }
      | { readonly without: readonly string[]; readonly by?: never },
  ): QueryBuilder {
    const total = new QueryBuilder(owner, "sum", "", "", [this]);
    if (group === undefined) return total;
    const keys = Object.keys(group);
    const op = keys[0];
    if (keys.length !== 1 || (op !== "by" && op !== "without"))
      throw new TypeError("Choose by or without");
    const labels = group[op];
    if (!Array.isArray(labels)) throw new TypeError("Expected grouping labels");
    const count = labels.length;
    if (count > maxNodes) throw new RangeError("Too many grouping labels");
    const children = [total];
    for (let i = 0; i < count; i++)
      children.push(new QueryBuilder(owner, "string", text(labels[i])));
    return new QueryBuilder(owner, op, "", "", children);
  }

  #binary(op: string, other: number | QueryBuilder): QueryBuilder {
    if (typeof other === "number") {
      if (!Number.isFinite(other))
        throw new TypeError("Expected a finite number");
      other = new QueryBuilder(
        owner,
        "number",
        Object.is(other, -0) ? "-0" : String(other),
      );
    }
    if (!steps.has(other))
      throw new TypeError("Expected a finite number or QueryBuilder");
    return new QueryBuilder(owner, op, "", "", [this, other]);
  }

  div(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("/", other);
  }
  add(other: number | QueryBuilder): QueryBuilder {
    return this.#binary("+", other);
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
