# Parse and edit saved queries

Install the **0.4.0rc0** release candidate to try the parser. Stable 0.3.0
does not include `QueryBuilder.parse()`.

```sh
uv add "metricraft==0.4.0rc0"
```

The Python and C bindings use the same immutable Rust graph as the builder.
The parser supports a subset of **Prometheus 3.16.0 PromQL** and
**VictoriaMetrics 1.156.0 / MetricsQL 0.87.6**.

## Python

```python
from metricraft import ParseError, QueryBuilder as Q

saved = 'rate(requests_total{job="api"}[5m])'
query = Q.parse(saved, mode="promql", max_input_bytes=65_536, max_depth=32)
grouped = query.sum().by("job")
text = grouped.build("promql")
assert query.build("promql") == saved

try:
    Q.parse('{"温度"} + @')
except ParseError as error:
    print(error.kind, error.start, error.end)
```

`ParseError` is a `ValueError` subclass. Its `kind` is `syntax`, `validation`,
`dialect`, `unsupported`, `limit`, or `other`; `start` and `end` are UTF-8 byte
offsets, not Python character indexes. Python argument type errors remain
`TypeError`/`ValueError`. `None` selects native default budgets; explicit budgets
must be positive integers (not booleans), and depth must be at most 128.

Parsing returns the ordinary `QueryBuilder` and composes with its existing
methods. `parse()` defaults to PromQL, while the existing `build()` default stays
MetricsQL for compatibility: pass `build("promql")` explicitly. Parsing does not
store a dialect or feature configuration. Experimental functions and syntax need
the corresponding options on both parsing and building. String arguments to
existing builder methods still mean literal data, never implicitly parsed source.

Client-only imports do not load native code. Older ABI-4 libraries can still run
existing builder methods; calling the new parser on one reports a missing-feature
error with rebuild/reinstall guidance. No alternate Python parser is used.

### Read node fields (unreleased)

```python
from metricraft import QueryBuilder as Q, ast

rule = Q.parse('sum by(job)(rate(requests_total[5m])) > 100')
comparison = rule.fields()
if isinstance(comparison, ast.Binary) and comparison.operator == ">":
    left, threshold = rule.children()
    assert left.fields() == ast.Aggregate("sum", ast.Modifier("by", ("job",)))
    assert threshold.fields() == ast.Number(100)
```

`fields()` reads one node into a frozen record. Child expressions stay on the
native graph. Structural wrappers such as parentheses return `None`.

| Node | Record and local fields in `metricraft.ast` |
| --- | --- |
| Selector | `Selector(metric, matchers)` keeps matcher order and duplicates. Each `Matcher` holds a label, operator and value. Non-UTF-8 data returns as bytes. |
| Literal | `Number.value` is a float. `literal` retains a template spelling when present. `String.value` is text or bytes. |
| Call, aggregation | `Function.name`, `Aggregate(name, grouping)`, `AggregateLimit.limit`. Missing grouping is `None`. An empty label tuple preserves an explicit empty group. |
| Operation | `Unary.operator` or `Binary` with operator, return_bool, matching, grouping, copy_all, prefix, prefix_expression, fill, fill_left and fill_right. A prefix expression is child 2. `Modifier.parameter_indexes` marks symbolic labels. |
| Time | `Time(kind, value)` for literal range, offset, at and duration. `Subquery` exposes window, step, direct and the two reference flags. Computed times remain children. |
| MetricsQL | `With.bindings` and `Definition.parameters` preserve order. `Reference` gives name, called, grouping and limit. `ComputedMatcher` has label and operator, with the value at child 1. |

`max_items` counts the node plus each matcher, modifier label, binding or
parameter (default 10,000). `max_output_bytes` bounds native JSON (default
1 MiB). Both accept positive integers. Rust exposes `Expr::node_fields` and
C exposes `mc_expr_inspect` kind 3. Both return schema 1 JSON for one node.

### Edit a saved alert

```python
original = Q.parse('sum by (job) (rate(requests_total[5m])) > 100')
updated = original.replace_at([1], Q.from_scalar(200), mode="promql")
assert original.build("promql").endswith(" > 100)")
assert updated.build("promql").endswith(" > 200)")
assert updated.at_path([0]).shares_node(original.at_path([0]))
```

`children()` returns an ordered tuple of independent expression owners;
`at_path()` follows zero-based child indexes. An empty path selects the root.
Paths accept iterables of at most 1024 unsigned `size_t` integers, excluding
booleans. Negative indexes and missing children raise errors. Selectors and
literals are leaves: labels and literal durations are metadata, not children.
WITH nodes expose binding values in declaration order followed by their body.

`node_kind()` identifies a node such as `selector`, `aggregate` or `binary`;
`value_type()` is `scalar`, `string`, `instant`, `range` or `tuple`.
Non-root replacements must preserve the selected value type. To edit a leaf's
metadata, construct a replacement using the existing builder and replace that
occurrence. Only the chosen occurrence changes even when its node is shared at
other paths. Paths describe the current graph, not stable identifiers across edits.

`replace_at()` shares unchanged nodes and retains root identity for a same-node
replacement. It always validates the resulting root, including scopes, dialect,
feature flags and build budgets. Its mode defaults to MetricsQL, as `build()`
does; use `mode="promql"` explicitly for saved Prometheus rules. A child owner
remains usable after its parent is released. `shares_node()` tests native identity,
not semantic equality; parsing identical strings separately does not intern them.

### Find and rewrite scoped occurrences (unreleased)

Use `find` to preview changes. In this rule, the multiplier and both
thresholds have the same numeric value. Only comparison thresholds should
change.

```python
from metricraft import QueryBuilder as Q, ast

rule = Q.parse("sum(rate(requests_total[5m])) * 100 > 100 or errors > 100")

def is_threshold(item):
    if item.parent is None or item.path[-1] != 1:
        return False
    parent = item.parent.fields()
    return (isinstance(parent, ast.Binary) and parent.operator == ">"
            and item.node.fields() == ast.Number(100))

assert [m.path for m in rule.find(is_threshold)] == [(0, 1), (1, 1)]

def change(item):
    return Q.from_scalar(250) if is_threshold(item) else None

first = rule.rewrite(change, "promql")
both = rule.rewrite(change, "promql", all_matches=True)
right = rule.rewrite(change, "promql", within=(1,))
assert first.at_path([1]).shares_node(rule.at_path([1]))
assert right.at_path([0]).shares_node(rule.at_path([0]))
assert both.build("promql").count("> 250") == 2
assert "* 100" in both.build("promql")
```

`find` yields an `ast.Occurrence` for each match in preorder. Paths are
absolute from the receiver, including when `within` selects a subtree.
Shared nodes have one occurrence per path. A predicate must return a bool.
A rewrite callback returns `None` to descend or a builder to select the
occurrence and skip its descendants. Returning the same node also selects it.
The default stops after the first selection. With `all_matches=True`, only
outermost matches are replaced. New nodes are never visited in the same pass.

```python
from metricraft import QueryBuilder as Q, ast

rule = Q.parse("WITH (n=100) (up>n) or (WITH (n=200) down>n)", "metricsql")
outer = ast.Binding("n", (0,))

def use_literal(item):
    return Q.from_scalar(150) if item.binding == outer else None

updated = rule.rewrite(use_literal, "metricsql", within=(1,), all_matches=True)
assert "up > 150" in updated.build()
assert "down > 200" in updated.resolve().build()
```

`item.binding` identifies the visible declaration of an explicit reference.
`item.lookup(name)` searches the lexical environment at any occurrence.
Both return `None` if unresolved. A binding path points to its declaration
value. For a parameter it points to the function definition and
`parameter_index` gives the zero-based argument slot. Function arguments
use the caller's scope. Use `resolve()` separately to inspect VM expansion.

In a builder template, a bare parameter and an outer function can share
a name. `lookup("f")` returns the nearest lexical declaration. For a call,
`binding` follows native validation and skips untyped parameter scopes.
Reference names are fetched only when explicitly requested.

The traversal budget `max_work` defaults to 1,000,000 units. It counts each
scheduled node, each index in a visited path and each character in declaration
names, including the ancestors of `within`. A child list reserves its node
slots before allocating Python handles. Paths are limited to 1024 steps.
Rewrites check the final root even on no match. Dialect, feature and
output limits follow `replace_at`. Batch scope checks also require explicit
WITH references. For instance, use `Q.reference("x")` to read an outer
binding named `x`. A literal selector named `x` would be captured and is
rejected. A call with no matches still checks those rules. An exception leaves the input intact.
Keep callbacks pure because the editor cannot undo their external effects.

## C ABI

The additive ABI-4 entry point `mc_expr_parse` accepts a counted UTF-8 buffer,
mode, optional `McParseOptions`, and optional caller-owned `McParseErrorInfo`.
See [the C header](../crates/metricraft-ffi/include/metricraft.h) for declarations.
Null options or zero fields select the defaults in the table below. Flags have
the same meaning as `mc_expr_build_with_options`. The input is borrowed for the
call only, and embedded NUL bytes never truncate it.

A successful call returns an owning handle released with `mc_expr_free`.
Failure returns null; `mc_last_error` returns an independent message snapshot
released with `mc_error_free`. The optional error-info output contains kind
1–5 for the parser categories above (6 for other), plus source byte offsets.
It is zeroed on entry; kind 0 means no structured parser error, including ABI
argument failures. It owns no allocation. Success clears the calling thread's
last error. Existing expression pointers, error layout and release functions
are unchanged.

The optional `mc_expr_at_path`, `mc_expr_replace_at`, `mc_expr_children`,
`mc_expr_node_info` and `mc_expr_shares_node` exports operate on the same owners.
For children, first query the count with a null output and zero capacity, then
provide an array of pointer slots. The immutable count cannot change between
calls while the parent stays live. Free every returned child with `mc_expr_free`;
the caller owns the array itself. Capacity failures leave its slots untouched.
Node-info strings use `mc_string_free`. Child counts and identity checks return
`-1` on failure; owning-pointer results return null. Use `mc_last_error` for the
message. `McBuildOptions` uses the same budgets/flags as building; zero budgets
or a null options pointer select defaults. Editing is independent of parsing and
also supports MetricsQL expressions created through the existing builder.

## Rust and subtree sharing

```rust
use metricraft_core::{Expr, Mode};
use metricraft_core::expression::BuildOptions;

let source = "sum by(job)(rate(requests_total{job=\"api\"}[5m])) > 100";
let original = Expr::parse(source, Mode::PromQl)?;
let threshold = Expr::parse("200", Mode::PromQl)?;
let edited = original.replace_at(&[1], &threshold, Mode::PromQl, BuildOptions::default())?;
assert!(edited.at_path(&[0])?.shares_node(&original.at_path(&[0])?));
let saved_text = edited.build(Mode::PromQl)?;
```

`replace_at` returns a new root and rebuilds only its ancestors. The original
query stays usable; unaffected subtrees share their `Arc` allocations. Parsing
independent strings creates independent graphs; it does not intern queries or
retain an unbounded global cache. Applications own loading and saving query text.

### Replace several occurrences atomically (unreleased)

Rust `replace_many` accepts a slice of `(&[usize], &Expr)` pairs. Use
`replace_metricsql_source_many` for a source-mode edit. The C equivalent is
`mc_expr_replace_many` with a borrowed array of `McReplacement` entries.

Paths refer to the original root. Supply them in lexicographic order, without
duplicates or ancestor/descendant overlaps. Each path has at most 1024 indexes.
The native editor rebuilds affected ancestors once and checks the final root,
including for an empty batch. An error discards the new tree. Both input trees
and replacement handles remain valid.

Batch edits require explicit references, including in value-only scopes.
The existing single-path `replace_at` retains its original binding rules.
For example, inside `WITH(x=up) down`, a batch replacing `down` with
`Q.from_metric("x")` fails. Use `Q.reference("x")` to refer to that declaration
intentionally. A function requiring arguments can still share a bare metric name.

Batch validation rejects computed builder `__name__` values it cannot
check in a WITH scope. The expanded-node budget also bounds child slots
during reconstruction. A large subtree can still be replaced wholesale.

## Supported input

Selectors, quoted UTF-8 names and strings, label matchers, numeric and duration
literals, functions, aggregations with grouping, unary/binary operators,
vector matching, ranges/subqueries, `offset`, and `@` enter structured
nodes. Explicit build flags also govern supported experimental functions,
and binary fill modifiers. Parsing never enables them
automatically. Comments and source formatting are discarded; query evaluation
and constant folding are not performed. The full input must be consumed.

Prometheus 3.16's `anchored` and `smoothed` selectors parse without an opt-in.
Pass `features=("promql-unquoted-utf8-names",)` to parse unquoted Unicode letters
and non-leading dots in metric and label names. The rules also cover grouping
and vector matching. Combining marks, non-ASCII digits and punctuation still
require quoting; names retain their exact spelling without normalization.
Letter classification uses Unicode 17, matching the pinned Prometheus binary.
Under this opt-in, grouping and matching labels containing colons also require
quotes; the legacy mode retains the upstream's older grouping-label behavior.
The builder quotes these names, so this input-only flag need not be repeated
when building the parsed query. Numeric `Inf`/`NaN` remain literals, while
`Inf.total` and `NaN.total` are metric names.

Computed durations in range windows, subquery windows/steps and `offset` accept
`+`, `-`, `*`, `/`, `%`, `^`, parentheses, `step()`, `range()`, `min_of(a, b)` and
`max_of(a, b)`, following the pinned Prometheus 3.16 grammar. Pass
`features=("promql-duration-expr",)` to both parsing and building; the server
must enable the same feature. `@` still accepts a literal or `start()`/`end()`.
For offsets, enclose the complete duration calculation in parentheses: `up offset 1h + 2` adds two to the
selected samples, while `up offset (1h + 2)` changes the offset. Prometheus also
consumes following duration arithmetic after a leading parenthesized operand:
`up offset (1h) + 2` changes the offset too. To add to samples after a computed
offset, group the complete selector: `(up offset (1h)) + 2`. The renderer adds
this grouping when needed.

```python
from metricraft import QueryBuilder as Q

features = ("promql-duration-expr",)
query = Q.parse("rate(http_requests_total[5m * 2])", features=features)
edited = query.replace_at([0, 1, 1], Q.from_scalar(3), "promql", features=features)
assert edited.build("promql", features=features) == "rate(http_requests_total[(300 * 3)])"
assert edited.at_path([0, 0]).shares_node(query.at_path([0, 0]))
```

Computed durations are ordinary immutable children, so editing an operand shares
the selector and every unchanged operand. Literal durations remain metadata on
the existing nodes. Duration arithmetic is not constant-folded; positivity and
query-time values such as `step()` remain the server's responsibility, except
for invalid literal windows/steps and literal division or modulo by zero, which
are rejected while parsing. Redundant parentheses and literal signs may normalize.

**Unreleased.** The parser keeps repeated grouping and vector-matching labels
in source order, even when you replace a child. For example,
`sum by(job,job)(up)` renders as `sum by (job, job) (up)`. MetricsQL removes
duplicates during expansion. In MetricsQL a matching label can also appear
in `group_left` or `group_right`. PromQL rejects this overlap with `on`.
Builder calls such as `.by("job", "job")` still reject duplicates.

**Unreleased.** PromQL accepts `anchored` and `smoothed` on instant
selectors and on either side of a range. Repeating the same modifier has
no effect. For example, `up anchored[5m] anchored` renders as
`up[5m] anchored`. A subquery keeps its inner modifier on the selector.
Prometheus treats a literal offset that rounds to zero nanoseconds as
unset, so `up offset 0s[5m]` renders as `up[5m]`. Nonzero offsets,
computed offsets and `@` still have to follow the range.

**Unreleased.** In PromQL, `up offset NaN` retains a literal offset.
With `promql-duration-expr` enabled, `up offset (NaN)` keeps a computed
offset instead. Prometheus rejects a non-finite result at evaluation time,
but `up offset ((NaN)^0)` evaluates with a one-second offset. Windows,
steps, timestamps and new builder offsets still require finite values.

**Unreleased.** String expressions can contain escaped bytes that do not
form UTF-8. For example, `"\377"` renders as `"\xff"` in both modes.
The node keeps the string type and exposes the original bytes as
`value_hex` in `to_debug_json()`. A valid UTF-8 sequence such as
`"\xc3\xa9"` still decodes to `"é"` and has a `value` field. Use text
for label names. Prometheus can parse an escaped byte string in a
function argument and reject it later if the function needs a valid
label name.

**Unreleased.** Both modes preserve escaped bytes in literal `=` and `!=`
matcher values. For example, `up{job="\377"}` renders as `up{job="\xff"}`.
Prometheus also accepts non-UTF-8 regex values consisting only of literal
alternatives, such as `up{job=~"\xff|api"}`. An empty alternative still
matches the empty label. A pattern such as `".*\xff"` requires RE2 and fails.
MetricsQL needs UTF-8 for regex patterns. Exact metric names compare
byte for byte. In `{__name__="\xff" or job="api"}`, the second branch
inherits the name `"\xff"`. Replacing the first branch keeps the second
branch shared with its original name. String bindings such as
`WITH (s="\xff") {__name__=s+"b"}` preserve those bytes too.

**Unreleased.** PromQL selector labels can be empty or contain escaped
bytes. For example, `up{"\xff"="api"}` has a byte-valued label name.
`{"\xff"}` is shorthand for `{__name__="\xff"}`. Inspect these fields
as `label_hex` or `value_hex` in `to_debug_json()`. `analyze()` counts
all distinct labels, listing non-UTF-8 names separately in `label_names_hex`.
Grouping and vector matching require nonempty UTF-8 names. Quoted control
characters such as `sum by ("\x00")(up)` survive edits. The existing
builder methods keep their stricter label checks.

**Unreleased.** RE2 treats `a{01}` as literal text and `\12` as an octal
escape. An empty quoted block can change which operator a quantifier
modifies. For example, `a+\Q\E?` matches the empty string, while `a+?`
requires at least one `a`. The selector check uses these rules and keeps
the original pattern when rendering the query.

PromQL allows `\Q` to quote the rest of a matcher. MetricsQL wraps the
pattern in `^(?:…)$` before compilation, so the quote must close with `\E`.
A template can supply the two ends separately. For example,
`WITH (f(a,b)=up{job=~a+b}) f("\\Q", "api\\E")` matches the literal `api`.

**Unreleased.** Use the exact Unicode 17 category and script names
recognized by Prometheus 3.16.0, such as `\p{Greek}`, `\p{Old_Italic}`
or `\P{Latin}`. RE2 also accepts `Any` and a leading `^` inside braces.
Aliases such as `Grek` and assignments such as `sc=Greek` are invalid.
Inside a character class, `[a&&b]` matches `a`, `&` or `b`. A second
opening bracket is literal unless it starts a POSIX class such as
`[[:digit:]]`. The SDK checks syntax and empty-string matching. The
backend evaluates the original pattern against label values. Regex
compilation and nesting limits still apply.

**Unreleased.** RE2 accepts repeated flags such as `(?ii)`, scoped flags
such as `(?i-m:api)` and repeated capture names. Names in `(?P<name>...)`
and `(?<name>...)` can use ASCII letters, digits and underscores, including
a leading digit. The parser retains each spelling. A flag group such as
`(?i)` adds no atom, so `a+(?i)?` can match an empty label.

PromQL strings containing U+FFFD render with a Unicode escape as required
by the lexer. MetricsQL uses different rules for modifier identifiers.

## MetricsQL parsing

Pass `mode="metricsql"` to the existing parser; the result uses the same native
nodes, ownership, traversal and path editing as PromQL. No separate parser or
AST is installed in Python, and no ABI version change is needed.

```python
from metricraft import QueryBuilder as Q

saved = 'sum by(job)(rate(requests_total{status=~"5.."})) > 100'
original = Q.parse(saved, mode="metricsql")
updated = original.replace_at([1], Q.from_scalar(200), mode="metricsql")
assert updated.at_path([0]).shares_node(original.at_path([0]))
text = updated.build("metricsql")
```

### Edit a WITH binding

The parser keeps each definition and its typed references. For example, a
dashboard can change a shared threshold once and keep the alert body intact.

```python
from metricraft import QueryBuilder as Q

saved = "WITH (r = rate(requests_total[5m]), threshold = 100) sum(r) > threshold"
alert = Q.parse(saved, mode="metricsql")
updated = alert.replace_at([1], Q.from_scalar(200), mode="metricsql")
assert updated.at_path([2]).shares_node(alert.at_path([2]))
assert updated.build() == "WITH (r = rate(requests_total[5m]), threshold = 200) ((sum (r) > threshold))"
```

Children are the values in declaration order, then the body. Names are
case-sensitive. Each value sees earlier bindings and outer scopes. An inner
binding can shadow an outer one. A bare name with no visible binding is a
metric. Repeated uses share a reference node and the parser never expands
the definition into each use. A detached reference needs its enclosing scope
to build.

### Edit a WITH function

Change one argument at a call site or edit the definition shared by all calls.
The first child of a function definition is its body. A call's children are
its arguments in source order.

```python
from metricraft import QueryBuilder as Q

source = "WITH (scale(x, n) = x * n) scale(up, 2) + scale(down, 3)"
query = Q.parse(source, mode="metricsql")
edited = query.replace_at([1, 0, 1], Q.from_scalar(5))
assert edited.build().endswith("((scale(up, 5) + scale(down, 3)))")
assert edited.at_path([0]).shares_node(query.at_path([0]))

fixed = query.replace_at([0, 0, 1], Q.from_scalar(10))
assert fixed.build().startswith("WITH (scale(x, n) = (x * 10))")
assert fixed.at_path([1]).shares_node(query.at_path([1]))
```

Arguments use the caller's scope. The function body sees its parameters and
earlier declarations. One representative call supplies the body's parameter types.
The parser keeps one typed definition even for nested calls. Moving a call
from another query checks its arguments and result against that definition.
Within a `WITH` expression containing a parsed function, even enclosing and
nested bindings must preserve the declared reference types. Use parsed
definitions when rebinding parsed calls or adding calls with arguments in that
scope because `Q.template()` does not record parameter types. Independent
builder expressions remain dynamic.

When a binding is named `Inf` or `NaN`, escape its use in an expression.
In `WITH (Inf=up) \Inf + Inf` the first operand is the series and the
second is infinity. String fragments and durations use bare names, as in
`WITH (NaN="api") up{job=NaN}` and `WITH (Inf=1m) up[Inf]`. A function
named `with` needs an escaped call, as in `WITH (with(x)=x) \with(up)`.
The renderer chooses the spelling again after an edit.

A zero-argument function such as `f()=up` can be read as `f` or `f()`. The
definition still has a body at child 0. An empty call on an ordinary value
or parameter renders as the shared name. In `WITH () up`, child 0 is the body.
In `WITH (f(x)=x) f`, the last `f` names a metric. Its namesake function
remains editable. The parser checks uncalled functions after actual calls,
starting at the last declaration. Without a call site, the first use sets
the parameter type. Matcher values and join prefixes require strings.
Windows, steps and offsets require scalars. Direct timestamp arguments
default to scalars when there is no call site. Other
parameters default to instant vectors. For example, in
`WITH (f(s)=up{job=~s}, g(s)=up[s]) down`, the two parameters named `s`
have different types. A later use must agree with the first one. The parser
does not infer types backwards through arithmetic or a chain of uncalled
functions. In `WITH (f(t)=up @ (end()-t)) f(60)`, the call supplies the
scalar type for the arithmetic inside the parentheses.
Numeric functions can mix scalar and instant-vector calls. For example,
`WITH (f(x)=x^2) f(up)+f(2)` keeps one body typed from the first call.
The calls return an instant vector and a scalar respectively. The parser
tracks observed argument types for arithmetic and numeric transforms such
as `clamp`. An edit must preserve those signatures.

MetricsQL also accepts strings in unary math transforms. For example,
`WITH (f(x)=abs(x)) f(up)+f("s")` shares one definition. VM represents
a string as a series of NaN samples, so `abs("s")` produces no samples.
The `scalar` function reads numeric text directly, so `scalar("1.25")`
returns 1.25. PromQL and direct builder calls still require typed inputs.

When a function returns a parameter directly, the call takes the type of
that argument. In `WITH (pick(a,b)=b) pick(1,up)+rate(pick(2,up[1m]))`,
both calls share one body. The first returns an instant vector and the second
returns a range vector. A direct return can also pass through strings.

**Unreleased.** In `WITH(f(x)=x+x) f(up)+f("s")` the calls return an
instant vector and a string. In `WITH(f(x)=x+1) f(up[5m])+f(2)` the results
are an instant vector and a scalar. A series aggregate such as `sum(x)`
returns an instant vector in both calls. The parser derives these types
from the same shared body. Replacing `x+x` with `x*2` in the first example
fails because the string call would change its result type.

When addition produces both strings and series, the first string call
types the shared body, regardless of which call comes first. VM binds
matcher values before removing parentheses. For example,
`WITH(f(x)=x+x,v=f(up),s=f("a")) up{job=s}` selects `job="aa"`.
Explicitly grouping the body as `(x+x)` makes the substitution invalid.
A literal followed by a bare name, as in `"a"+x`, requires a string
fragment. The reverse order `x+"a"` also accepts series arguments.

**Unreleased.** A comparison between two strings or two numbers yields
a scalar. In `WITH(f(x)=x == bool x) f(up)+f("s")` the first call returns
a vector and the second returns `1`. Independent comparisons can use
different types in a single call. For example, `(x==x)+(y==y)` is scalar
when `x` is a string and `y` is a number. The parser also checks set
operators and `default`, `if` and `ifnot` per call. Editing a shared
definition must preserve the result type of every call.

**Unreleased.** A function can forward different argument types to an
earlier definition. In `WITH(f(x)=x+1,g(y)=f(y)+2) g(up)+g(2)` the calls
return an instant vector and a scalar. The parser checks each distinct
forwarded signature in the original scope, then reuses its result. Only
one body per definition remains in the AST. Replacing `f` must preserve
both calls, including the scalar call hidden behind `g(2)`. You can edit
arguments and literal values in `g`. To change the structure of a mixed
forwarding body, parse the revised definition in its enclosing query.
Checking an unseen signature counts the original body bytes toward
`max_work`. If an edit removes the calls, a shared definition retains
their signatures. Checking them still counts toward `max_output_bytes`.

VM checks function names after substitution. In
`WITH (x=custom(up), y=x) down`, an unknown call can remain in the unused
declaration. Its arguments are editable and it has a provisional instant
vector type. Building the call by itself or changing the result to `y` fails.
This check follows references, including arguments a function might ignore.
Known functions still require valid arguments.

**Unreleased.** VM expands each argument at the call site. When the body
uses that parameter, VM resolves calls and modifier labels again with
earlier declarations and earlier parameters in scope. In
`WITH (abs(x)=abs(x)+1) abs(abs(up))` the definition calls the built-in
`abs`. Both local calls are safe because the definition cannot see itself.

In `WITH (f(job,x)=x) f(1,up) + sum by(job)(down)` the grouping label
is independent of `f`. Moving the aggregate into the second argument makes
`job` visible during substitution. For example, `f(zone,sum by(job)(up))`
would group by `zone`. Parsing and editing reject this capture.

**Unreleased.** Ordinary MetricsQL calls inside `WITH` keep their spelling.
In `WITH (abs=up) ABS(other)` the call uses the built-in transform. Only
an exact name can bind it. This also applies to `start()` and `end()` after
`@`. Unescaped aggregations are different. VM looks up `SUM(other)` as
`sum` even inside `WITH (SUM=up) ...`. A preceding backslash selects a
regular call, as in `WITH (SUM(x)=x) \SUM(other)`.

Passing an argument through another template can resolve a built-in
again. For example, `WITH (a=ABS(up), ABS(x)=down, f(y)=y) f(a)`
expands to `down`. The typed AST rejects this capture. Changing the
declaration to `abs(x)=down` keeps the original `ABS(up)` call.
An edit that would turn a metric or built-in call into a parameter reference fails.
A computed `__name__` can refer to a selector. If the name would turn a
selector into a scalar or string parameter instead, the typed AST rejects it.
String-valued `WITH` bodies render without parentheses so VM can substitute them.

PromQL rejects `WITH`.

### Pass a series list

In MetricsQL, `(up, down)` is a union of time series. For example,
`WITH (twice(x)=x+x) twice((up, down))` passes one argument containing
two series expressions. The argument is a `tuple` node whose children are
the items in source order. A single item in parentheses stays grouped.
An empty list `()` has no children. The function names in `aggr_over_time`
still require a string or a nonempty list of strings.

**Unreleased.** `("s", up)` and `union("s", up)` both combine series.
A mixed list has value type `instant`. An all-string list such as
`("s", "t")` keeps its `tuple` type, so its items remain accessible as
names in `aggr_over_time`. In `("s", "t") + 1` VM evaluates the same list
as a union of NaN series. This conversion also applies to numeric function
arguments, including `rate("s")`. Label and rollup names still have their
own validation rules. A one-item builder tuple cannot replace a union.
VM would treat it as a group around one expression.

### Supply grouping and matching labels

A WITH function can take a label name or a flat list of names. For example,
`WITH (total(keys)=sum by(keys)(up)) total((job,zone))` groups by job and
zone. Pass `()` to supply no labels. The same rule applies to `without`,
`on`, `ignoring`, `group_left` and `group_right`. Use plain names without
filters. Edit the call argument to change the labels while sharing the body.

**Unreleased.** In `WITH(f(x,k)=x + on(k) x) f(up,(job,zone))+f(2,job)`
each call supplies its own matching labels and series input. The second
call returns `4`. A label list cannot contain a filtered selector. A join
prefix or a label argument such as `k` in `count_values(k,x)` must stay
a string even when the series argument changes type.

### Reuse a WITH filter list

Bind an unnamed selector once and reuse its label filters across metrics.
Editing the binding keeps both selectors shared.

```python
from metricraft import QueryBuilder as Q

query = Q.parse('WITH (common={job="api"}) up{common} + down{common}', "metricsql")
edited = query.replace_at([0], Q.parse('{job="worker"}', "metricsql"))
assert edited.at_path([1]).shares_node(query.at_path([1]))
assert 'job="worker"' in edited.build()
```

Use an unparenthesized selector without an exact metric name or internal
`or`. A shared filter can constrain the metric name with `=~`, `!~` or `!=`.
For example, `WITH (f={__name__=~"http_.*"}) {f or __name__="up"}` keeps
the regex in the first branch. VM checks the list before deciding whether
a sibling's name applies. The receiving selector can use alternatives, as in
`up{common,zone="eu" or common,zone="us"}`. A `filter_reference` node holds
the source selector at child 0 and the shared symbol at child 1. Replacing a
symbol checks the target in the new scope. A function can receive an
unnamed filter set as a parameter,
including an empty set. A forwarded parameter must meet the requirements
of every use in the called function. If an inner call adds a time modifier
to the metric argument, pass the outer selector without time modifiers.
A filter list can be forwarded by name, as in `WITH (f={job="api"}, g=f) up{g}`.

### Filter a bound metric

Keep a metric selector in a binding and add filters at each use. Replacing the
binding changes both uses. Replacing one filter leaves the other use shared.

```python
from metricraft import QueryBuilder as Q

query = Q.parse('WITH (m=up) m{job="api"} + m{job="db"}', "metricsql")
renamed = query.replace_at([0], Q.from_metric("healthy"))
assert renamed.at_path([1]).shares_node(query.at_path([1]))
local = query.replace_at([1, 0, 1], Q.parse('{job="worker"}', "metricsql"))
assert local.at_path([1, 1]).shares_node(query.at_path([1, 1]))
```

A `bound_selector` holds the reference at child 0 and the additional filters at
child 1. Bind a direct, nonempty selector. Either side can use `or`, but only
one side at a time. Repeated labels add constraints. An empty binding such as
`m={}` is rejected because VM can discard the additional filters. Keep an exact
`__name__` in the binding. Aliases such as `WITH (m=up, a=m) a{job="api"}`
resolve at the declaration of each alias, including after a nested binding
shadows the original name.

An exact `__name__` can also name a binding. For example, the parser reads
`WITH (m=up) {__name__="m",job="api"}` as `WITH (m=up) m{job="api"}`.
An exact name cannot contradict the leading metric. A name-only alternative
such as the first branch in `{__name__="m" or job="api"}` keeps the filters
from the definition of `m`. Rebinding the selector updates the name in that
branch too. To render the filters on their own, fill every name-only
branch with at least one matcher first. When alternatives disagree,
VM keeps their names literal. In `WITH (m=up) {__name__="m" or __name__="n"}`,
the first branch selects the metric named `m`. Replacing the other branch
with the first would turn both names into a reference. Such an edit is rejected.

A selector can carry a window, a subquery step, `offset` or `@`. VM adds the
filters inside that window. The query
`WITH (m=requests_total[5m]) rate(m{job="api"})` computes the five-minute rate
for the API job. Keep the selector ungrouped. VM cannot
attach those filters to `(requests_total)[5m]`.

### Filter a function parameter

Pass a nonempty selector to a parameter used as a metric, optionally with
a window, `offset` or `@`. Each call is checked against all uses of that parameter.
Parentheses around a selector argument prevent VM from adding filters.
Changing one argument reuses the same definition and every sibling call.

```python
from metricraft import QueryBuilder as Q

query = Q.parse('WITH (pick(m)=m{job="api"}) pick(up) + pick(down)', "metricsql")
edited = query.replace_at([1, 1, 0], Q.from_metric("healthy"))
assert edited.at_path([0]).shares_node(query.at_path([0]))
assert "pick(healthy)" in edited.build()
```

### Forward selectors and filters

The first argument below supplies the metric. The second supplies a set of
label matchers. Replacing the filter argument shares both function bodies.

```python
from metricraft import QueryBuilder as Q

query = Q.parse(
    'WITH (pick(m,s)=m{s}, wrap(x,y)=pick(x,y)) wrap(up,{job="api"})',
    "metricsql",
)
edited = query.replace_at([2, 1], Q.parse('{job="worker"}', "metricsql"))
assert all(edited.at_path([i]).shares_node(query.at_path([i])) for i in (0, 1))
```

### Edit a WITH matcher

Change one binding to update all filters that refer to it. The selector
retains its symbolic references, so the edit can share the entire selector.

```python
from metricraft import QueryBuilder as Q

source = 'WITH (service = "api") up{job=service,owner!=service}'
query = Q.parse(source, "metricsql")
updated = query.replace_at([0], Q.from_string("worker"))
assert updated.at_path([1]).shares_node(query.at_path([1]))
assert 'job=service,owner!=service' in updated.build()
assert 'service = "worker"' in updated.build()
```

Use `+` to join quoted strings and string bindings. Each fragment remains
editable. The last child of the matcher holds the string expression.

```python
from metricraft import QueryBuilder as Q

query = Q.parse('WITH (s = "api") up{job=s+"-v1"}', "metricsql")
updated = query.replace_at([1, 1, 1], Q.from_string("-v2"))
assert 'job=s + "-v2"' in updated.build()
assert updated.at_path([1, 1, 0]).shares_node(query.at_path([1, 1, 0]))
```

For `=` and `!=`, a fragment can also be a string parameter. For `=~` and
`!~`, use a quoted string or an alias such as `WITH (r="api.*", s=r) up{job=~s}`.
MetriCraft validates the joined pattern after parsing and after each edit.
For example,
`WITH (s="ab") up{job=~"["+s+"]"}` matches either `a` or `b`. The total size of
joined patterns after substitution is bounded by `max_output_bytes`.

**Unreleased.** VM joins matcher fragments as bytes before decoding the
result. In `WITH (f(a,b)=up{job=~a+b}) f("\xc3","\xa9")` the pattern is
`é`. Replacing the second argument with `"\xaa"` changes it to `ê`.
An incomplete UTF-8 sequence or invalid regex fails validation. Each
argument stays separately editable.

When a function shadows an aggregate, a call such as
`WITH (sum(x)=x) sum(up)` resolves to the template. The renderer escapes
the unmodified call name to disambiguate it. The parser preserves grouping
and limits as call metadata through edits. VM ignores them when it
substitutes the local function. For example, `WITH (sum(x)=x) sum by(job)(up) limit 2`
expands to `up`. Empty aggregate calls like `sum()` can be
parsed and edited.

**Unreleased.** In MetricsQL, adding two strings concatenates them. Comparing
two strings gives a scalar. For example, `"api" == bool "api"` yields 1
and `"worker" < bool "api"` yields 0. Other series operations treat
strings as NaN samples, so `sum(up) * "api"` returns no samples.
The parser preserves both operands and any modifiers for editing.
PromQL and new builder operations still require their usual operand types.

A bare name immediately after a literal and `+` is a string fragment.
Use `"api" + (up)` for a series operand. A modifier also ends the fragment.
For example, `WITH (s="a" + on() "pi") up{job=s}` matches the job `api`.
Keep modifiers in the binding, outside the matcher. Escape a reference that
would otherwise be read as a modifier, as in `WITH (fill="s") up or \fill`.

A window or offset can refer to a nonnegative number or duration binding,
as in `WITH (w=5m) rate(requests_total[w] offset w)`. Each bound modifier
has the source at child 0 and its duration reference at child 1.
For `up[w:step]`, the window and step references are children 1 and 2.
Omitted and literal intervals take no slot, so `up[5m:step]` and `up[:step]`
both expose just the step at child 1.

Duration bindings can also alias earlier durations, as in `WITH (w=5m, y=w) up[y]`.

Put a string-valued `WITH` block in an outer binding. A matcher accepts a
bare string reference such as `job=job_value`, so the same binding can
serve several branches. For example, `WITH (job_value=WITH (s="api") s+"1") up{job=job_value}`
keeps the inner scope. The builder rejects an inline `job=WITH (...) ...`
at build time because MetricsQL cannot parse a block in that position.
Use `Q.reference("job_value", kind="string")` in the matcher and
`.with_(job_value=value)` on the enclosing query.

The parser validates regex parameters at every call. In
`WITH (f(a,b)=up{job=~a+b}) f("[","a]")`, the complete pattern is `[a]`.
Use literal arguments, concatenated strings or aliases. For example,
`WITH (prefix="api", p=prefix+".*") up{job=~p}` checks the complete pattern.
The fragments in `p` resolve where it was declared, even when an inner
scope gives `prefix` a different value.
A string binding can introduce a nested scope. In
`WITH (s=WITH (p="api") p+".*") up{job=~s}` the local `p` contributes to
the pattern `api.*`. Editing its definition revalidates the assembled
pattern while keeping the matcher reference shared.

**Unreleased.** A template can return part of a regex. In
`WITH (p="[", f(x)=p+x, s=WITH (p="a]") f(p)) up{job=~s}`, the
function body reads `[` from the outer declaration. Its argument reads
`a]` from the inner scope. The resulting pattern is `[a]`. Editing the
argument to `"a"` fails validation because it leaves the class open.
The AST retains a single function body and the original references.

Each lexical lookup and forwarded fragment consumes the validation budget,
even for an empty string. During a build, this budget uses `max_output_bytes`.

An exact metric name can refer to a string binding, as in
`WITH (s="api") {__name__=s+"_total"}`. When a branch computes its name,
VM determines the common name after substitution. Regular expressions
such as `WITH (r="http_.*") {__name__=~r}` can also use string parameters.
An explicit metric and exact name filters must agree within each `or` branch.

**Unreleased.** In `WITH (f(s)={__name__=s+"_total"}) f("requests")`,
the call selects `requests_total`. Editing the argument changes just that
call. The same definition can serve multiple calls, each checked against
the bindings visible at its declaration. For example, the following query
selects `up`. The inner declaration of `m` is visible only at the call site.

```metricsql
WITH (m=up, f(s)={__name__=s}) WITH (m=down) f("m")
```

In `WITH (f(x,s)={__name__=s}) f(1,"x")`, VM would return the number `1`.
Parsing or editing to this form fails because the selector would change type.

**Unreleased.** VM substitutes strings before it removes parentheses.
In `WITH (s="api", t=("db")) up{job=s}`, the group around `"db"` has
no effect on `job=s`. Changing the matcher to `job=t` fails. This rule
follows aliases and arguments, including strings used as join prefixes.
It also applies to a name immediately after a literal in a sum.
For example, `WITH (s=("a")) "x"+s` fails, while `"x"+(s)` uses
ordinary addition and returns `"xa"`.

### WITH compatibility checks

The upstream compatibility workflow extracts literal `WITH` cases from
the pinned MetricsQL parser tests. Each valid query must render stably
and expand to the same expression in VictoriaMetrics. Every invalid query
must fail to parse. The workflow also checks for a shrinking set of
distinct inputs. The generated report links failures to upstream tests.

### Selector alternatives

Inside a MetricsQL selector, commas join matchers in one branch and `or`
separates branches. A metric name before `{` applies to every branch. The
parser creates the same ordered children as `or_selector()`, so you can
edit just one branch of a saved query.

```python
from metricraft import QueryBuilder as Q

original = Q.parse('up{job="api" or job="worker"}', mode="metricsql")
api, worker = original.children()
edited = original.replace_at([1], worker.where_eq("zone", "eu"), mode="metricsql")
assert edited.at_path([0]).shares_node(api)
assert edited.build("metricsql") == (
    '{__name__="up",job="api" or __name__="up",job="worker",zone="eu"}'
)
```

An `or` outside the braces remains a binary set operator in both dialects.
PromQL rejects `or` between matchers.

In `{__name__="up",job="api" or job="worker"}`, the worker branch inherits
`__name__="up"` during parsing. Replacing the first branch keeps the worker
branch scoped to `up`. Inheritance requires a single agreed nonempty exact
name and skips branches with any `__name__` matcher. Use explicit `__name__=`
for `ru`, `ttf`, `range_median` and `alias` because MetricsQL treats those
quoted shorthands as built-in template references.

### Prefix labels copied by a join

In MetricsQL, `group_left(*)` and `group_right(*)` copy all eligible labels.
Use `prefix` with a quoted string, a string binding or a concatenation.
A parsed join has the left and right operands at positions 0 and 1.
When present, its prefix is child 2. Editing one fragment shares both inputs.

```python
from metricraft import QueryBuilder as Q

query = Q.parse(
    'WITH (p="src") up + on(job) group_left(zone) prefix p+"_" info_metric',
    "metricsql",
)
edited = query.replace_at([1, 2, 1], Q.from_string("."))
assert 'prefix p + "."' in edited.build()
```

### Supported MetricsQL syntax

Metric and label names can contain Unicode letters and dots after the first
character. To use punctuation in a WITH name, escape it with a backslash.
For example, `WITH (cache\-hits=up) cache\-hits` has one binding. Names are
compared after decoding, so `m\x2dname` and `m\-name` refer to the same binding.
Use a Python raw string to preserve the backslashes.

**Unreleased.** Quoted function parameters follow the same identifier
rules as grouping labels. In `WITH (f("a\x2db")=a\-b) f(up)+f(down)` both
calls share the definition of `f`. The declaration and reference both
decode to `a-b`. A second parameter spelled `a\-b` would be a duplicate.
MetricsQL requires plain identifiers in matcher values and windows,
so use a simple name such as `jobName` or `window` in those positions.

Some quoted parameters contain a non-printable Unicode character above
U+FFFF. MetricsQL has no unquoted spelling for that character. MetriCraft
keeps the name quoted in the declaration, modifier lists and shared filters.
For metric references, the renderer places an exact `__name__` matcher
in each selector alternative. All branches still share one parameter.

**Unreleased.** MetricsQL reads grouping and matching labels as identifiers,
including inside quotes. In `sum by ("\n","a\x0ab")(up)` the first name is
the letter `n` and the second contains a newline. Both `\u` and `\U` read
four hex digits. To start with a printable symbol outside the BMP, use
`sum by ("\😀")(up)`. An unescaped emoji cannot start a modifier label.
The pinned decoder treats `\ufffd` as a failed escape. It rejects that
prefix and keeps it literal after a valid first character. An escaped
surrogate decodes to U+FFFD. The renderer preserves that spelling at the
start of a name and writes U+FFFD directly elsewhere.

**Unreleased.** A quoted selector label can be empty or start with any
character. In `up{"\ufffd"="x","�"="y","a\x0ab"="\ufffd"}` the first label
contains the literal backslash and text `ufffd`. The second label is U+FFFD.
The third contains a newline and its value is U+FFFD. The selector keeps
all three distinct through edits. The renderer uses each dialect's escaping
rules and checks the encoded byte length. Builder methods still validate
label names before adding a new filter.

The parser accepts selectors, ordinary strings,
numeric scalars, supported function calls (including implicit rollup windows
and trailing commas), aggregations with optional `limit N` (a decimal integer
from 0 to 9223372036854775807), vector matching, and binary
operators including `default`, `if` and `ifnot`. Literal ranges/subqueries accept
fractional and step-relative durations such as `[2.5m]`, `[5m:2i]`,
`[:1m]` and `[:]`. Offsets and literal or `start()`/`end()` timestamps are supported.
MetricsQL also accepts a WITH reference, a template call or a grouped
numeric expression after `@`. In `WITH (lag=60) up @ (end()-lag)`, the second
child of the time modifier is an editable expression. Put arithmetic inside
the parentheses. In `up @ (end()) + 1` the addition applies to the series.
Clock names resolve against exact WITH names first. In
`WITH (start=123) up @ START()` the uppercase call remains a built-in.

**Unreleased.** A sign after `@` makes the timestamp consume its own rollup.
In `up @ +100 offset 1h` the offset belongs to `100`. The renderer writes
`up @ (100 offset 1h)`. In `up @ 100 offset 1h` the offset shifts the samples
of `up`. Arithmetic, including `^`, stays outside unless grouped.
`up @ -1` keeps its literal as metadata. In `up @ -1 offset 1h` the
timestamp is child 1, and `replace_at([1, 0, 0], Q.from_scalar(2))` changes
the inner number while sharing `up`. VM checks that a numeric timestamp
expression returns exactly one series with a non-NaN value at execution.
Nested ranges require grouping, as in `(up[5m])[1m]`.

**Unreleased.** A string can supply the input series for a MetricsQL time
modifier. In `"s" offset 1h` the source at path `[0]` is a string and the
result is an instant vector. In `"s"[5m]` the result is a range vector.
Neither result can replace a string in a matcher. A literal string cannot
supply the timestamp in `up @ "1"` because its samples are all NaN.

**Unreleased.** In `WITH(f(x)=x offset 1m) f(up[1m])+f(2)`, the calls
return a range vector and a scalar. A window or subquery always returns
a range vector. A timestamp or offset preserves numeric input types and
converts a string or list to an instant vector. A mixed call that turns
a timestamp such as `@ (x+x)` into a string fails validation.

Aggregates such as `sum(up, down)` take multiple vector inputs. Each input
is an editable child. Parameterized aggregates retain their own signatures.
For example, `topk(3, up)` accepts one vector and `topk(3, up, down)` fails.

**Unreleased.** MetricsQL aggregates can take strings in series and numeric
positions. In `sum("s", up)` the first child remains a string. VM evaluates
it as a series of NaNs, which the sum skips. In `topk("2", up)` the first
argument also supplies NaNs. Use `topk(scalar("2"), up)` for a numeric
rank. Label arguments, such as the first argument of `count_values`, still
require strings. PromQL and direct builder calls keep their type checks.

**Unreleased.** The parser represents `keep_metric_names` as an editable
node around a function, binary operation or grouped negation. In `a + abs(b) keep_metric_names` it applies to `abs(b)`.
Use `(a + abs(b)) keep_metric_names` to keep names on the sum. A bare suffix
binds before precedence balancing, so `a + b keep_metric_names * c` keeps
names on `a + (b * c)`. Group the operation before adding a range or offset.
In `a + (-b) keep_metric_names` the negation owns the suffix. Removing
the parentheses assigns it to the sum. In `up @ end() keep_metric_names`
the clock owns the suffix and becomes an editable timestamp at child 1.
The wrapper keeps its operand's type, including scalar results. The builder
still requires a vector function or binary operation.

VM discards a call's `keep_metric_names` when substituting a WITH template.
This also applies to `alias`, `ru`, `ttf` and `range_median`, whose names
are case-sensitive. In `WITH (f(x)=abs(x)) a + f(up) keep_metric_names`,
VM evaluates `a + abs(up)`. The AST keeps the suffix on `f(up)` so editing
the argument cannot move it to the sum. Empty calls such as `m()` retain
their parentheses here. Replacing the entire target with a native function
would activate the suffix. Such an edit fails in either direction.

**Unreleased.** In `("a" + ("b")) keep_metric_names` the inner parentheses
make `+` a binary operator. VM returns `"ab"`. Removing those parentheses
turns the addition into a single string fragment which cannot take a suffix.
Inside `WITH`, `s+"pi" keep_metric_names` can supply a matcher value if
`s` is a string. Grouping the whole sum before the suffix blocks that
substitution. Regex matchers check the resulting string after each edit.

**Unreleased.** MetricsQL accepts `a + fill_left(0) fill_right(-1) b` without
a feature flag. `fill(n)` sets both sides. Each later modifier overrides the
specified side. The values stay on the binary node when you edit an operand.
Set operators reject fill. PromQL needs `promql-binop-fill-modifiers` on both
parse and build and rejects repeated sides. The existing Python `.fill()`,
`.fill_left()` and `.fill_right()` builder methods still target PromQL.

**Unreleased.** MetricsQL preserves signed duration components. In
`up offset 1h-5m30s` the offset is 54 minutes and 30 seconds. In
`up offset 1h - 5m` the subtraction applies to samples. Use a space after
the colon for a signed step such as `up[5m: 2i-1s]`. Unit case matters.
For example, `1H` means one hour and `1m` means one minute.
The VM parser accepts zero windows and steps. The server checks their
execution semantics, including positivity at the actual query step.
The builder still requires positive durations for new windows and steps.

**Unreleased.** MetricsQL accepts integer prefixes `0x`, `0o` and `0b`,
plus case-insensitive size units from K through T. `1MB` is 1,000,000 and
`1MiB` is 1,048,576. `1Ki` and `1KiB` have the same value. Ordinary numbers
render in decimal. In `0x1E+2` the addition follows the integer 30.
The pinned lexer rejects hex floats, underscores in hexadecimal digits,
size units after exponents and prefixed integers above 2⁶³ − 1.

Durations take precedence in ordinary expressions. `1m` is one minute,
`1M` is one million, and `.5m` is 500,000. Write `0.5m` for 30 seconds.
The numeric argument of `fill(1m)` means one million. Write `fill(60)`
for the number 60. Size units and prefixed integers cannot supply a window
or offset, even through a WITH reference.

**Unreleased.** MetricsQL recognizes `$__interval` and `$__rate_interval`.
As a direct window in `rate(up[$__rate_interval])` they request automatic
lookbehind. The range keeps the marker so an edit can change the selector
without setting a fixed window. In a subquery the same window is omitted,
so `up[$__interval:2m]` becomes `(up)[:2m]`. As a step, offset, scalar,
timestamp or WITH value either spelling means `1i`. In particular,
`WITH (w=$__interval) up[w]` supplies an explicit one-step window.
Quoted strings and comments do not expand placeholders. Other dashboard
variables such as `$__range` are outside the pinned grammar.

Literal rollup durations stay metadata. A scalar such as `2.5i` in a WITH
value, argument or arithmetic expression is a duration leaf. Its step
multiplier stays intact until the backend evaluates the query.
A number used as a window keeps its spelling. In `WITH (w=010) up[w]`,
VM reads the window as 10 seconds even though `010` as a scalar is octal 8.
MetricsQL resolves template names before built-ins. Rendering preserves the
case of clock calls, metric names, labels and string values.

MetricsQL comments end at a newline, not a carriage return. Raw strings drop
carriage returns as upstream does. Unary minus and binary precedence follow
MetricsQL's zero-subtraction grammar, including enclosing right-hand operands.
The conformance job checks original and normalized queries against the pinned
Go parser and evaluates both on VictoriaMetrics; selected cases also assert
independently calculated values. These checks are separate from unit tests.

### Open a MetricsQL rule for repair

**Unreleased.** Use `validation="source"` to keep editable syntax when VM
would rebind a name during substitution, drop a filter on an empty binding,
or reject a nonempty `topk` or `bottomk` call at execution for its arity.
This is a narrow opt-in. Grammar, regex, scope and resource checks still
apply. `value_type()` describes the source node before substitution.

```python
from metricraft import QueryBuilder as Q

saved = 'WITH (m={}) m{job="api"}'
rule = Q.parse(saved, "metricsql", validation="source")
assert 'm{job="api"}' in rule.render_source()
fixed = rule.replace_at([0], Q.from_metric("http_requests_total"))
assert fixed.at_path([1]).shares_node(rule.at_path([1]))
assert 'm{job="api"}' in fixed.build("metricsql")
```

`render_source()` normalizes whitespace and retains the declaration and
its uses. It can return text that a backend cannot execute. To keep editing
an intermediate tree, pass `validation="source"` to `replace_at` as well.
Every `build()` still uses strict validation. Existing callers, including
the client, never opt into source mode implicitly.

### Inspect the expanded tree

**Unreleased.** Call `resolve()` to substitute explicit MetricsQL `WITH`
bindings. Keep the original rule for editing. The returned tree shares
unchanged nodes and passes strict MetricsQL validation. No query is sent.

```python
from metricraft import QueryBuilder as Q

rule = Q.parse(
    "WITH (f(job,x)=x) f(zone,sum by(job)(up))",
    "metricsql",
    validation="source",
)
assert rule.resolve().build() == "sum by (zone) (up)"
changed = rule.replace_at([1, 0], Q.from_metric("region"), validation="source")
assert changed.resolve().build() == "sum by (region) (up)"
assert rule.resolve().build() == "sum by (zone) (up)"
```

VM expands arguments in the caller and may substitute names again at the
point of use. Check the expanded tree before using it. For example, the
empty binding above resolves to `{}`, dropping the job filter. Neither the
client nor `build()` performs this substitution automatically.

Expansion is bounded by `max_work`, `max_expanded_nodes` and `max_output_bytes`.
It preserves ordinary functions and arithmetic for the server to evaluate.
A source-only error such as `topk(3,up,down)` still fails strict validation.

### How to interpret a rejected MetricsQL query

The conformance checks distinguish three cases on the pinned versions.

- **Expansion fails.** `WITH (x=job) sum by(x)(up)` cannot substitute
  that binding as a grouping label. Pass the label as a parameter, as in
  `WITH (f(x)=sum by(x)(up)) f(job)`. The SDK keeps the `Unsupported`
  diagnostic for the first form.
- **Execution fails.** The Go parser accepts `topk(3,up,down)`, but
  VictoriaMetrics requires exactly two arguments. It also requires a
  non-NaN timestamp and string labels in `count_values`, `quantiles` and
  the optional third argument of `topk_avg`. The SDK reports `Validation`
  for literal violations. The backend tests check the corresponding errors.
- **The editable tree would be misleading.** VM expands
  `WITH (m={}) m{job="api"}` to `{}`, discarding the filter. It can
  also resolve a reference against a different binding during substitution.
  Strict parsing rejects filter loss and scope capture. Both modes check declarations
  that VM skips. For example, `WITH(f(x)=up{job=x}+up offset x) down`
  returns `down` on VM. Calling `f("s")` fails at the offset and calling
  `f(1m)` fails at the matcher. The SDK requires a consistent parameter
  type even when the function is never called.

PromQL computed durations and experimental flags do not extend MetricsQL.
Resource budgets and the typed editing rules above still apply.

## Errors and resource limits

`ParseError` carries a `kind`, `message`, and an end-exclusive `start..end` range
of UTF-8 byte offsets into the original input. Syntax errors point at the
offending token; final whole-expression semantic checks may span the query.
Kinds distinguish syntax, validation, dialect, unsupported constructs and limits.

`Expr::parse_with_options(source, mode, ParseOptions)` accepts these budgets:

| Option | Default | Constraint |
| --- | --- | --- |
| `max_input_bytes` | 1 MiB | Nonzero UTF-8 byte count |
| `max_tokens` | 100,000 | Nonzero; excludes EOF |
| `max_depth` | 64 | Recursive grammar depth, 1–128 |
| `max_work` | 1,000,000 | Nonzero conservative construction/validation units |
| `build.limits` | 1 MiB output, 100,000 expanded nodes | Same limits as rendering |
| `build` feature flags | Disabled | Must match the caller's Prometheus server |

Budgets bound parser work; they are not wall-clock deadlines. Canonical rendering
adds explicit parentheses, so a long flat expression can need a larger depth
budget when reparsed. Exceeding a budget returns `Limit`, never a partial AST.
Successful parsing is not authorization to run a query or a backend cost estimate.
The client continues to forward saved strings under the application's contract.

`python scripts/dev.py conformance` compares `QueryBuilder.parse()` with the
Rust parser, including canonical text, error kinds and UTF-8 byte offsets.
It checks generated queries with pinned `promtool` and the MetricsQL parser.
The backend CI job reopens saved alerts and checks their results before and
after an immutable threshold edit on both servers. Native tests cover malformed
input and subtree sharing; the benchmark workflow measures retained edit memory.
The robustness workflow adds a bounded query-text fuzz target with ASan.
