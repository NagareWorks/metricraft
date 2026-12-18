# 用一条查询做图表和告警

<a id="expressions-are-values"></a>

## 先写图表查询

仪表盘要展示所有服务，告警只关心超过阈值的服务。两者都需要每个服务的请求速率，这部分只用写一次。

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total").where_eq("environment", "production")
rate = requests.rate("5m").sum().by("service")

chart = rate.build("promql")
alert = (rate > 2).build("promql")

assert rate.build("promql") == chart
assert alert != chart
```

`rate > 2` 会返回一个新表达式。你可以随时调整告警阈值，图表仍然显示全部服务。要保留修改，请把结果赋给一个变量。单独写一行 `requests.where_eq("service", "api")`，原来的 `requests` 不会改变。

```mermaid
flowchart LR
  accTitle: 同一个请求速率生成两条查询
  accDescr: 图表和告警都用过去五分钟的速率，只有告警会按阈值筛选。
  req["生产环境请求"] --> rate["各服务过去五分钟的请求速率"]
  rate --> chart["图表 · 所有服务"]
  rate --> threshold["每秒超过 2 个请求"]
  threshold --> alert["告警 · 超过阈值的服务"]
```

Rust 会共享表达式树里没有变化的部分。给告警加阈值时，已有的速率计算可以直接复用，无须复制整棵树。如果应用保留每一次修改的结果，内存占用仍会增加。详见[如何测量内存占用](memory.md)。

<a id="build-chooses-the-dialect"></a>

## 生成字符串时选择查询语言

查询 Prometheus 用 `rate.build("promql")`，查询 VictoriaMetrics 用 `rate.build("metricsql")`。默认语言是 MetricsQL。生成字符串前，构建器会检查整个表达式，包括嵌套的函数。

[Python API](api-reference.md) 会标明哪些方法仅限 MetricsQL 或 PromQL。使用实验语法时，构建器和服务器可能都要打开相应的开关。测试过的版本见[语言支持](language-support.md)。

<a id="strings-are-data-during-construction"></a>

## 筛选值直接传给方法

如果用户输入了 `api"east`，把这段文字原样交给 `where_eq`。构建器会处理引号。生成的语句里有一个反斜杠，表示后面的双引号属于标签值。

```python
service = Q.from_metric("up").where_eq("service", 'api"east')
print(service.build("promql"))
```

```promql
up{service="api\"east"}
```

传给 `Q.function()` 的字符串也会被当作字面量。要嵌套计算，请传入查询表达式。哪些指标、标签和操作可以开放给用户，由应用决定。语法正确的查询也可能消耗很多资源。

<a id="persistence-belongs-to-your-application"></a>

## 保存生成的查询

把 `chart` 和 `alert` 这两个字符串连同目标后端名称一起保存。可以用数据库驱动写入，也可以交给 YAML 或 XML 序列化工具。用户打开图表时，读出查询字符串，指定时间范围，再调用 `client.query_range()`。

客户端会直接发送收到的文本。执行前，应用要检查用户是否有权查询这些数据。你可以参考 [SQLite 示例](examples/02_saved_query/README.md)，或在[查询体验区](playground.md)打开已有查询。

<a id="evaluation-belongs-to-the-backend"></a>

## 在实际服务器上验证结果

服务器决定能读到哪些样本、怎样计算结果。同一条查询在 Prometheus 和 VictoriaMetrics 上都能运行，结果也可能不同。设置告警阈值时，请在将要执行这条规则的服务器上验证。
