# TypeScript API

在[获取 SDK](install.md) 里选择 TypeScript / JavaScript。两种语言都使用 `@metricraft/sdk`。

<a id="which-entry-point-do-i-need"></a>

## 该用哪个入口？

| 入口 | 用途 |
| --- | --- |
| `QueryBuilder`（导入为 `Q`） | 组合查询表达式。每次调用都返回新的构建器。 |
| `open("promql")` 或 `open("metricsql")` | 加载 WebAssembly，选择查询语言。用完后在 `finally` 里关闭会话。 |
| `session.compile()` 和 `session.parse()` | 分别把构建器和已保存的查询字符串转成可编辑的 `Query`。 |
| `Query` | 查找节点，替换子树，再用 `build()` 取出查询字符串。用 `free()` 释放单个句柄，或关闭整个会话。 |
| `instantQuery()` 和 `queryRange()` | 向指定接口发起一次请求。 |
| `createClient()` | 复用连接配置，查询数据、读取元数据或写入样本。用完后关闭客户端。 |

建议给 `open()` 和 `createClient()` 选择相同的方言。查询和元数据请求中的 `Query` 句柄按原会话的方言生成文本。即使目标方言不同，客户端也会发送这段文本。例如，把 MetricsQL 的 `up default 0` 句柄传给 Prometheus 客户端，请求会发到服务器，服务器可能拒绝它。已保存的字符串也会原样发送。切换后端时，可以先在目标方言的会话中重新解析规则。

<a id="how-to-read-a-call"></a>

## 怎么看调用方式？

`.rate("5m")` 可以直接链式调用。要用 `increase` 这样的查询函数，写 `Q.function("increase", metric.range("5m"))`。要取前五条，写 `Q.aggregate("topk", 5, metric)`。每个条目的参数表都按调用顺序排列，`?` 表示可选，`...` 表示逐个传入多个参数。会话编译时会检查参数类型、方言和启用的特性。详见[语言支持](language-support.md)。

<a id="run-a-range-query"></a>

## 执行区间查询

查看过去一小时生产环境的请求速率。每分钟先用过去五分钟的样本算出各实例每秒的请求量，再按 job 求和。运行前把 URL 换成你的区间查询地址。

```ts
import { open, QueryBuilder as Q, queryRange } from "@metricraft/sdk";

const requests = Q.fromMetric("http_requests_total")
  .whereEq("env", "prod")
  .whereRegex("job", "api|web")
  .rate("5m")
  .sum({ by: ["job"] });

const session = await open("promql");
try {
  const query = session.compile(requests);
  console.log(query.build());
  const url = "http://127.0.0.1:9090/api/v1/query_range";
  console.log(await queryRange(url, query));
} finally {
  session.close();
}
```
