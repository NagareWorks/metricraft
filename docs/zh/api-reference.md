# Python API

用 `QueryBuilder` 生成查询字符串，需要发请求时再把字符串传给 `DatabaseClient`。这两个类和连接配置都可以直接从 `metricraft` 导入。

手里已经有一条查询，想继续编辑？`QueryBuilder.parse()` 从 0.4.0rc0 候选版开始提供。运行 `uv add "metricraft==0.4.0rc0"` 后，可以试试[解析和编辑示例（英文）](../query-parsing.md)。稳定版 0.3.0 可以构建和执行查询。

<a id="main-entry-points"></a>

## 该用哪个类？

| 入口 | 用途 |
| --- | --- |
| `QueryBuilder` | 工厂方法、不可变组合与 `.build(mode)` |
| `DatabaseClient` | 查询、元数据和 VictoriaMetrics 写入请求 |
| `PrometheusConfig` | 标准 Prometheus 端点 |
| `VMSingleConfig` | VictoriaMetrics 单机端点 |
| `VMClusterConfig` | VictoriaMetrics 集群端点与租户选择 |
| `HttpClientOptions` | 超时、请求头与自定义传输 |
| `register_config`, `get_config`, `set_default_instance` | 可选的命名配置注册表 |
| `MetricsQueryResult`, `MetricsInsertData`, `TimeValue` | 客户端结果、写入数据与时间约定 |

<a id="reading-the-reference"></a>

## 怎么看方法说明

展开方法名可以看到 Python 签名、每个参数的用途和返回值。点击声明链接能直接看源码。构建文档时会核对签名，发现方法或参数缺少说明就会报错。

选查询语言时留意三个标记。`vm_only` 表示仅限 MetricsQL，`prom_only` 表示仅限 PromQL，`prom_experimental` 表示需要显式开启实验功能。两种语言都有的方法，接受的参数也可能不同。调用 `build` 时，Rust 会检查整个表达式。详见[语言支持](language-support.md)。

参数的建议范围告诉你通常该填什么。比如求第 95 百分位时，填 `0.95`。有些服务器也定义了区间 `[0, 1]` 之外的计算结果，所以不能只凭建议范围判断 SDK 会不会拒绝一个值。

<a id="python-type-hints"></a>

## 签名里的类型名是什么意思？

MetriCraft 随包提供类型提示和 `py.typed` 标记。编辑器可以跟踪 `QueryBuilder` 链式调用，直到 `build()` 返回 `str`。`rate > 2` 会创建一个新表达式，原来的 `rate` 保持不变。同步查询和异步查询等待完成后都会得到 `MetricsQueryResult`。元数据方法有各自的结果类型，配置对象也有自己的修改规则。

| 类型 | 可接受的 Python 值 |
| --- | --- |
| `Number` | `int` 或 `float`（运行时拒绝布尔值） |
| `ScalarInput` | 数字或 `QueryBuilder` 表达式 |
| `StringInput` | 字符串或字符串值表达式 |
| `QueryInput` | 数字、字符串或 `QueryBuilder` 表达式 |
| `Window` | 时长字符串或时长表达式 |
| `BuildMode` | `QueryMode`，或字面量 `"promql"` / `"metricsql"` |
| `MatchInput` | 选择器字符串、`QueryBuilder`，或包含两者的序列，例如列表、元组 |

类型检查器能告诉你某个参数可以接收 `QueryBuilder`。如果参数要求标量，还需要 Rust 判断表达式的结果是不是标量。安装 wheel 后，CI 会用 mypy 和 Pyright 检查这些类型。诊断信息等动态数据中仍可能出现 `Any`。

HTTP 适配器接收只读映射。读到类型为 `object` 的响应值时，先检查具体类型再使用。详见[接入自己的 HTTP 客户端](client-guide.md#replace-the-http-transport)。

完整示例见[构建查询](building-queries.md)和[执行查询](client-guide.md)。也可以直接查看[构建器源码](../../python/metricraft/src/metricraft/builder/query_builder.py)和[客户端源码](../../python/metricraft/src/metricraft/client/db_client.py)。
