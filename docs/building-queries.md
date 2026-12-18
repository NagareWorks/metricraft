# Build queries

What fraction of requests end in a 5xx response? Count failures and all requests over the same five minutes, then divide the two rates for each job. Run the snippets in order in one Python session.

<a id="start-with-a-value"></a>

## Select the requests you care about

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total")
failures = requests.where_regex("status", "5[0-9]{2}")
api_failures = failures.where_eq("job", "api")
print(api_failures.build("promql"))
```

```promql
http_requests_total{status=~"5[0-9]{2}",job="api"}
```

Use `where_eq` for a literal value and `where_regex` for a pattern. A pattern must match the whole label. To exclude a value or a pattern, use `where_ne` or `where_not_regex`.

Every filter you add must match. To switch from `api` to `worker`, start again from `failures`. Adding another equality test to `api_failures` would require one label to have two different values.

Pick another metric with a new `Q.from_metric(...)` call. Other starting points include `Q.from_labels(job="api")` for any metric with a matching label, `Q.from_scalar(1)` for a number and `Q.from_string("api")` for a string.

<a id="roll-up-then-aggregate"></a>

## Choose which labels to keep

```python
rate = requests.rate("5m")
by_job = rate.sum().by("job")
total = rate.sum()
without_instance = rate.sum().without("instance")
```

Calculate `rate` for each counter first. A single instance can restart while the others keep running. Summing first can hide that reset.

- `by_job` gives one value per job.
- `total` gives one total across all matching series. Both languages allow this.
- `without_instance` combines series that differ only by instance. Different status codes still produce separate results.

Choose either `by` or `without` on a given aggregation. The builder rejects using both.

<a id="compose-arithmetic-and-matching"></a>

## Match failures to the right total

```python
failed_by_job = failures.rate("5m").sum().by("job")
fraction = (failed_by_job / by_job).on("job")
alert = fraction > 0.02
print(fraction.build("promql"))
```

`on("job")` pairs each job’s failure rate with its own total. A rate of 3 failures out of 100 requests per second gives `0.03`, which passes the 2% threshold. A job with no matching failure series can disappear from the division. A missing result and a measured zero mean different things.

```mermaid
flowchart TB
  accTitle: Calculate each job’s failure ratio
  accDescr: Divide the 5xx rate by the total for the same job.
  req["All requests"] --> fail["Only 5xx"]
  fail --> numerator["Failures per second by job"]
  req --> denominator["Requests per second by job"]
  numerator --> fraction["Divide by job"]
  denominator --> fraction
```

Python arithmetic and comparisons build expressions. Use parentheses to make the order clear. For set operations use `and_()` and `or_()`. Python’s `and`, `or` and `if` try to evaluate a truth value immediately. See [operators and matching](reference/operators.md) for `ignoring`, `group_left` and `group_right`.

<a id="use-the-function-catalog"></a>

## Pass an expression to a function

```python
rounded = Q.function("round", fraction, 0.001)
print(rounded.build("promql"))
```

This rounds the fraction to the nearest thousandth. The Rust core checks argument types for both `Q.function` and named methods. A Python string such as `"requests[5m]"` is a literal, so passing it to `rate` as a range vector fails. Use `requests.rate("5m")`.

<a id="render-within-a-budget"></a>

## Limit the size of generated queries

```python
text = fraction.build("promql", max_output_bytes=64_000, max_expanded_nodes=10_000)
```

By default, `build` allows 1 MiB of output and 100,000 node occurrences. A shared expression used twice counts twice in the output. These settings only limit the work of generating text. Set separate limits for saved revisions, server execution and server-side template expansion.

For subqueries, offsets, templates and experimental functions, see [language support](language-support.md) and the [extension example](examples/03_language_extensions/README.md).
