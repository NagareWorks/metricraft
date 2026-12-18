# Reuse a query for a chart and an alert

<a id="expressions-are-values"></a>

## Start with the chart

A dashboard should show every service. An alert should list only the ones
above a threshold. Build the request rate once and use it in both places.

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total").where_eq("environment", "production")
rate = requests.rate("5m").sum().by("service")

chart = rate.build("promql")
alert = (rate > 2).build("promql")

assert rate.build("promql") == chart
assert alert != chart
```

The comparison gives you a new expression. You can change the alert threshold
without changing the chart. Keep the return value of each call. A line like
`requests.where_eq("service", "api")` on its own leaves `requests` unchanged.

```mermaid
flowchart LR
  accTitle: One request rate feeds two queries
  accDescr: Both queries share the same five-minute rate. Only the alert adds a threshold.
  req["Production requests"] --> rate["5-minute rate by service"]
  rate --> chart["Chart · all services"]
  rate --> threshold["More than 2 requests/s"]
  threshold --> alert["Alert · matching services"]
```

The Rust core shares unchanged parts of the expression tree. Creating the alert
only adds the comparison and the threshold. Keeping every revision still
uses memory. See [how to measure it](memory.md).

<a id="build-chooses-the-dialect"></a>

## Choose the language when you build

Use `rate.build("promql")` for Prometheus and `rate.build("metricsql")` for
VictoriaMetrics. The default is MetricsQL. Either call checks the entire
expression, including nested functions, before it returns text.

Look for **MetricsQL only** and **PromQL only** in the [Python API](api-reference.md).
Experimental syntax may need a flag in both the builder and the server.
Check [language support](language-support.md) for the tested versions.

<a id="strings-are-data-during-construction"></a>

## Pass filter values separately

If a user enters `api"east`, pass that exact value to `where_eq`. The builder
quotes it for you. The backslash in the result keeps the quote inside the
label value.

```python
service = Q.from_metric("up").where_eq("service", 'api"east')
print(service.build("promql"))
```

```promql
up{service="api\"east"}
```

A string passed to `Q.function()` is also a literal. To nest a calculation,
pass a query expression. Your application still decides which metrics, labels
and operations a user may request. A valid query can be expensive.

<a id="persistence-belongs-to-your-application"></a>

## Save the finished query

Save `chart` and `alert` as strings alongside the name of the target backend.
Use your database driver or your usual YAML or XML serializer. When the chart
opens, read the string and pass it to `client.query_range()` with a time range.

The client sends the text it receives. Check permissions in your application
before executing a saved query. See the [SQLite example](examples/02_saved_query/README.md)
or [open a saved query in the playground](playground.md).

<a id="evaluation-belongs-to-the-backend"></a>

## Check the result on your server

The server decides which samples are available and how to evaluate them.
A query that builds in both languages can return different numbers on
Prometheus and VictoriaMetrics. Test alert thresholds on the server that
will run the rule.
