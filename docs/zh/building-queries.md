# 构建查询

每个任务收到的请求里，有多少返回了 5xx？用同一个五分钟窗口，分别算出失败请求和全部请求的速率，再按任务相除。下面的代码可以在同一个 Python 窗口里依次运行。

<a id="start-with-a-value"></a>

## 先选出失败的请求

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

精确匹配用 `where_eq`，按模式匹配用 `where_regex`。正则要匹配整个标签值，所以上面的写法能选中 `503`，会排除 `5030`。想排除某个值或模式，用 `where_ne` 或 `where_not_regex`。

同一条查询上的所有条件都要满足。要把任务从 `api` 换成 `worker`，请从 `failures` 再建一条查询。如果直接给 `api_failures` 追加条件，就要求同一个 `job` 同时等于两个不同的值。

换指标就重新调用 `Q.from_metric(...)`。如果只知道标签，可以从 `Q.from_labels(job="api")` 开始。数字和字符串则分别用 `Q.from_scalar(1)` 和 `Q.from_string("api")` 创建。

<a id="roll-up-then-aggregate"></a>

## 决定按哪些标签分组

```python
rate = requests.rate("5m")
by_job = rate.sum().by("job")
total = rate.sum()
without_instance = rate.sum().without("instance")
```

先对每条计数器序列算速率，再求和。这样即使只有一个实例重启，也能识别出它的计数器归零了。

- `by_job` 按任务汇总，每个任务一个值。
- `total` 把所有匹配的序列加在一起。PromQL 和 MetricsQL 都允许省略分组。
- `without_instance` 只忽略实例名。如果状态码不同，结果依然分开。

同一次聚合中，`by` 和 `without` 只能选一个。同时使用会报错。

<a id="compose-arithmetic-and-matching"></a>

## 让分子和分母按任务对应

```python
failed_by_job = failures.rate("5m").sum().by("job")
fraction = (failed_by_job / by_job).on("job")
alert = fraction > 0.02
print(fraction.build("promql"))
```

`on("job")` 让每个任务的失败速率除以它自己的总速率。假设每秒 100 个请求里有 3 个失败，比例就是 `0.03`，超过了 2% 的告警阈值。如果某个任务没有 5xx 序列，结果里可能根本没有这一行。缺少数据和测得零次失败是两回事。

```mermaid
flowchart TB
  accTitle: 计算各任务的失败比例
  accDescr: 把 5xx 的速率除以同一任务的总速率。
  req["全部请求"] --> fail["只选 5xx"]
  fail --> numerator["每个任务的失败速率"]
  req --> denominator["每个任务的总速率"]
  numerator --> fraction["按任务相除"]
  denominator --> fraction
```

可以直接用 Python 的算术和比较运算符构建表达式。组合运算时用括号标明顺序。集合运算用 `and_()` 和 `or_()`。Python 的 `and`、`or` 和 `if` 会立即判断真假。关于 `ignoring`、`group_left` 和 `group_right`，见[运算符与匹配](reference/operators.md)。

<a id="use-the-function-catalog"></a>

## 把已有的表达式传给函数

```python
rounded = Q.function("round", fraction, 0.001)
print(rounded.build("promql"))
```

这条查询把比例四舍五入到千分位。`Q.function` 和具体方法都由 Rust 检查参数类型。直接传 `"requests[5m]"` 会得到字符串字面量，无法用作 `rate` 需要的区间向量。要计算速率，写 `requests.rate("5m")`。

<a id="render-within-a-budget"></a>

## 限制生成的查询大小

```python
text = fraction.build("promql", max_output_bytes=64_000, max_expanded_nodes=10_000)
```

`build` 默认最多输出 1 MiB，展开后最多包含 100,000 个节点。同一段表达式虽然能共享内存，但在输出中出现两次就要计两次。应用保留多少个版本、服务器执行查询或展开模板能用多少资源，需要分别限制。

子查询、时间偏移、模板和实验函数见[语言支持](language-support.md)和[扩展示例](examples/03_language_extensions/README.md)。
