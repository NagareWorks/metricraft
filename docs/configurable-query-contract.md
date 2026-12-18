# Turn form selections into a query

A dashboard lets people choose a service and a time window. Their account determines which tenant they can see. Keep the tenant out of the form and read it from the authenticated session on the server.

<a id="form-inputs"></a>

## Offer a few choices

```python
from metricraft import QueryBuilder as Q

def request_rate(tenant, service, minutes):
    if service not in ("api", "worker"):
        raise ValueError("Unknown service")
    if type(minutes) is not int or minutes not in (1, 5, 15):
        raise ValueError("Choose 1, 5 or 15 minutes")

    base = Q.from_metric("http_requests_total").where_eq("tenant", tenant)
    selected = base.where_eq("service", service)
    return selected.rate(f"{minutes}m").sum().build("promql")

print(request_rate("north", "api", 5))
```

```promql
sum (rate(http_requests_total{tenant="north",service="api"}[5m]))
```

Here `north` stands in for a tenant your server has already authorized. The application chooses the metric and aggregation. MetriCraft quotes the label values, checks the expression and returns PromQL. You can generate this string offline.

<a id="change-filters"></a>

## Change a filter without keeping the old value

If someone switches from `api` to `worker`, call `request_rate("north", "worker", 5)`. The two calls start from the same tenant rule. Appending a second `service` filter to the first selection would keep both filters. No series can satisfy both.

For an exact match, keep `where_eq` even when a name contains `.` or `*`. Use `where_regex` only if the control accepts patterns. Decide which patterns and time ranges are affordable for your server.

<a id="after-saving"></a>

## Decide what to save

- To run the chart again, save the returned text with its backend in YAML, XML or a database. Check access when reading it, then pass the string to `client.query()` or `client.query_range()`.
- To reopen the same form, save the service and window too. Check the current user’s permissions again when rebuilding.
- If you let users edit the text, apply your policy to the edited query before sending it. The client forwards the supplied text unchanged.

Try the [full form example](examples/01_configurable_query/README.md) or [save a query in SQLite](examples/02_saved_query/README.md).
