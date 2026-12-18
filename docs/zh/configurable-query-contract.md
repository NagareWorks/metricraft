# 把表单选项变成查询

假设仪表盘上有两个选项，服务名和时间窗口。用户能看哪个租户的数据，由服务端根据登录信息决定。表单只需要提交这两个选项。

<a id="form-inputs"></a>

## 先定好可选项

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

示例中的 `north` 代表服务端已授权的租户。指标和聚合方式由应用选定。MetriCraft 会给标签值加引号、转义特殊字符并检查表达式。生成上面的 PromQL 不需要连接监控服务。

<a id="change-filters"></a>

## 切换服务时别把旧条件带过去

用户把服务从 `api` 切到 `worker` 时，再调用一次 `request_rate("north", "worker", 5)`。两次查询都有租户条件。如果在上次的选择后直接追加 `service="worker"`，旧的 `service="api"` 也会保留，结果就空了。

按名称精确查找时，即使服务名带有 `.` 或 `*` 也用 `where_eq`。只有明确允许用户输入正则时才用 `where_regex`。应用还要限制可选的模式和时间范围，避免一次查询扫描太多数据。

<a id="after-saving"></a>

## 根据下次操作决定存什么

- 下次只要画图，就把查询文本和目标后端一起写入 YAML、XML 或数据库。读取时检查权限，再把文本传给 `client.query()` 或 `client.query_range()`。
- 下次还要打开同一张表单，就把服务名和时间窗口也存下来。重新生成查询时，按当前用户的权限取租户。
- 如果允许直接编辑文本，提交前要重新检查修改后的查询。客户端会原样发送传入的字符串。

接着可以运行[完整表单示例](examples/01_configurable_query/README.md)，或[把查询存到 SQLite](examples/02_saved_query/README.md)。
