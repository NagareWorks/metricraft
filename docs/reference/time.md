# Time & subqueries

A range selects raw samples from a selector. A subquery repeatedly evaluates a computed expression. Neither is a client request: `DatabaseClient.query_range()` is the I/O operation.

```python
from metricraft import QueryBuilder as Q

query = (Q.from_metric("requests_total").rate("5m")
         .subquery("1h", "1m").max_over_time())
print(query.build(mode="promql"))
```

Use a positive lookback such as `5m` or `1h30m`. Prometheus 3.17 accepts duration expressions and extended range selectors by default. Python 0.4.0rc1 still needs `features=("promql-duration-expr",)` for computed durations.
