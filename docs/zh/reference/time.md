# 时间与子查询

范围从选择器中选取原始样本，子查询则重复计算一个已组合的表达式。两者都不是客户端请求；`DatabaseClient.query_range()` 才是执行 I/O 的操作。

```python
from metricraft import QueryBuilder as Q

query = (Q.from_metric("requests_total").rate("5m")
         .subquery("1h", "1m").max_over_time())
print(query.build(mode="promql"))
```

请使用 `5m` 或 `1h30m` 这样的正时长。Prometheus 3.17 默认支持时长表达式和扩展范围选择器。Python 0.4.0rc1 使用时长表达式时仍需传入 `features=("promql-duration-expr",)`。
