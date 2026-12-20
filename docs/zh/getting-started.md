# 第一条查询

生产环境里，每个服务平均每秒处理多少个请求？先用 Python、TypeScript 或 JavaScript 生成查询，再去[查询体验区](playground.md)试跑。两步都不需要搭建 Prometheus。

<a id="install-from-pypi"></a>

还没安装？先[获取 SDK](install.md)。

<a id="compose-a-query"></a>

## 生成 PromQL

### Python

把下面的代码保存为 `first_query.py`。

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total").where_eq("environment", "production")
per_service = requests.rate("5m").sum().by("service")
text = per_service.build("promql")
print(text)
```

运行 `uv run python first_query.py`。用 pip 安装的用户可以直接运行 `python first_query.py`。

<a id="typescript-javascript"></a>

### TypeScript / JavaScript

把下面的代码保存为 `first_query.mjs`，运行 `node first_query.mjs`。在 TypeScript 项目中也可以直接使用这段代码。

```ts
import { open, QueryBuilder as Q } from "@metricraft/sdk";

const session = await open("promql");
try {
  const requests = Q.fromMetric("http_requests_total")
    .whereEq("environment", "production");
  const perService = requests.rate("5m").sum({ by: ["service"] });
  console.log(session.compile(perService).build());
} finally {
  session.close();
}
```

<a id="output"></a>

### 查询结果

```promql
sum by (service) (rate(http_requests_total{environment="production"}[5m]))
```

`rate("5m")` 先算出每个实例在过去五分钟内的平均每秒请求数。`sum().by("service")` 再把同一服务下各个实例的速率相加。JS / TS 中用 `.sum({ by: ["service"] })` 完成同样的分组。不同实例的计数器可能在不同时间归零，所以要先算速率，再求和。

Python 的 `build("promql")` 按 Prometheus 的语法检查表达式，返回字符串。如果用的是 VictoriaMetrics，可以写 `build("metricsql")`。省略参数时，`build()` 默认选择 MetricsQL。

<a id="try-the-query"></a>

## 只看超过阈值的服务

在[查询体验区](playground.md)点击**打开已有查询**，粘贴刚才打印的语句，点击**载入表单**，再点击**运行查询**。使用默认数据，在第 600 秒，`api` 每秒约处理 4.78 个请求，`worker` 每秒处理 1 个。

如果只想看每秒请求数大于 2 的服务，在 Python 脚本末尾加一行。在 JS / TS 里，将 `session.compile(perService)` 改成 `session.compile(perService.gt(2))`。

```python
print((per_service > 2).build("promql"))
```

把带阈值的查询载入表单，再运行一次。这次结果里只剩 `api`。

```promql
(sum by (service) (rate(http_requests_total{environment="production"}[5m])) > 2)
```

原来的 `per_service`（JS / TS 中的 `perService`） 仍然包含两个服务。你可以用它画图，再用带阈值的表达式设置告警。

<a id="execute-with-the-client"></a>

## 查询自己的 Prometheus

JS / TS 用户可以参考[区间查询示例](typescript.md)。

如果 Prometheus 运行在 `http://localhost:9090`，把下面的代码接在 `first_query.py` 后面。它会把第一条不带阈值的查询发给你的服务器。

```python
from metricraft import DatabaseClient, PrometheusConfig

with DatabaseClient(PrometheusConfig("http://localhost:9090")) as client:
    result = client.query(text)
    print(result.is_success)
```

请求成功但结果为空？检查服务器上是否有 `http_requests_total`，标签是否满足 `environment="production"`，以及过去五分钟内是否采到了足够的样本。

`client.query()` 也可以直接发送你从数据库读出的查询字符串。想知道怎样存取查询，可以看 [SQLite 示例](examples/02_saved_query/README.md)。异步调用见[客户端指南](client-guide.md)。

<a id="where-to-go-next"></a>

## 接下来可以试试

- [复用一条查询](concepts.md)，分别用于图表和告警。
- [构建查询](building-queries.md)，添加筛选条件、分组和向量匹配。
- [把表单选项传给 Python](examples/01_configurable_query/README.md)。
- 使用实验语法前，先查看[语言支持](language-support.md)。

<a id="check-which-package-is-loaded"></a>

## 安装细节

<a id="precompiled-platforms"></a>

### 预编译平台

预编译 wheel 已包含 Rust 库。选包时请看实际运行的 **Python 解释器架构**，它可能和机器架构不同。

| 系统 | Python 架构 | 最低运行要求 |
| --- | --- | --- |
| Windows | x86_64（64 位） | 运行 64 位 Python 的 Windows |
| Linux | x86_64 | glibc 2.28 或更新版本 |
| macOS | x86_64（Intel） | macOS 11 或更新版本 |
| macOS | arm64（Apple Silicon） | macOS 11 或更新版本 |

只安装预编译包可以用 `python -m pip install --only-binary=:all: metricraft`。如果找不到匹配的包，请检查 Python 版本、架构和软件源。目前 Linux ARM64、Alpine/musl 和 32 位 Windows 没有预编译包。[从源码构建](contributing.md#set-up)需要 Rust 和 C 链接器。

<a id="free-threaded-cpython"></a>

### 自由线程 CPython

CI 覆盖 CPython 3.8–3.15，还会在 3.14 和 3.15 上安装并验证 wheel。同一平台的 wheel 也适用于 3.14t 和 3.15t。在这两种解释器中运行下面的命令，可以检查 GIL 是否已关闭。

```sh
python -c "import sys, sysconfig; print(sysconfig.get_config_var('Py_GIL_DISABLED'), sys._is_gil_enabled())"
```

输出 `1 False` 表示自由线程已启用。不可变表达式可以跨线程共享。共享客户端时，先完成配置，确认自定义传输和回调支持多线程访问，再开始发请求。等所有请求结束后再关闭客户端。
