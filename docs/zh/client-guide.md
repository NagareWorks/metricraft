# 向服务器发送查询

状态页上只想看一个时刻的值，用 `query()`。要画一段时间的曲线，用 `query_range()`。两者都能直接接收存好的字符串。只负责执行查询的服务无须加载 Rust 构建器。

下面的例子会访问本机的 Prometheus。如果手头没有服务，可以先跑[离线 SQLite 示例](examples/02_saved_query/README.md)。

<a id="choose-an-endpoint"></a>

## 选择要连接的服务器

按部署方式选择下面的一种配置。示例使用本机的默认端口。创建配置时还不会发请求。

```python
from metricraft import (
    DatabaseClient, HttpClientOptions, PrometheusConfig,
    VMSingleConfig, VMClusterConfig,
)

prometheus = PrometheusConfig("http://localhost:9090")
single = VMSingleConfig("http://localhost:8428")
cluster = VMClusterConfig(
    vminsert_url="http://localhost:8480",
    vmselect_url="http://localhost:8481",
    vmstorage_url="http://localhost:8482",
    account_id=0,
)
```

连接单机版 VictoriaMetrics 时，把下面的 `prometheus` 换成 `single`。集群版用 `cluster`，客户端会在查询和写入路径中加上租户信息。只有 `VMClusterConfig` 允许在单次请求中覆盖 `account_id`。客户端提供的 VictoriaMetrics 写入方法不能用于 Prometheus。

查询或读取元数据时，如果传入 Python 的 `QueryBuilder`，客户端会按后端方言构建表达式。向 Prometheus 传入 MetricsQL 专有的 `up default 0`，或向 VictoriaMetrics 传入 PromQL 专有的 `histogram_count(up)`，都会在发送请求前报错。两个 SDK 都会原样发送已保存的字符串。[TypeScript 客户端](typescript.md) 按查询句柄所属会话的方言生成文本。

<a id="instant-and-range-queries"></a>

## 查看当前值，或画一小时的曲线

这里查询的是 `up`。第一次调用取当前值，第二次从 UTC 零点到一点每分钟算一次。运行前，把时间改成服务器上确实有数据的那一小时。

```python
with DatabaseClient(prometheus) as client:
    instant = client.query("up")
    history = client.query_range(
        "up",
        start="2026-01-01T00:00:00Z",
        end="2026-01-01T01:00:00Z",
        step="1m",
    )
    print(instant.is_success, history.is_success)
```

`True True` 表示两次调用都成功了。成功的查询也可能没有数据。遇到空结果，先检查时间范围、指标名和标签值。复盘故障时，用 Unix 时间戳或 RFC 3339 字符串固定起止时间。VictoriaMetrics 还接受相对时间。

即时查询、范围查询和元数据请求中的数字时间使用 Unix 秒，大于 `1e10` 时按毫秒处理。在 VictoriaMetrics 中，`time=2024` 表示 Unix 纪元起点后的第 2024 秒，`time="2024"` 表示 2024 年年初。相对时间请传字符串。VictoriaMetrics 的数字时间戳换算成秒后应在 `0` 到 `9223372036.854` 之间。

省略 `start` 时，默认查询 `end` 之前的一小时。如果 VictoriaMetrics 的结束时间是 `"now-1h"` 或 `"2024"` 这类相对时间或有歧义的字符串，请同时指定起止时间。例如，`start="now-2h", end="now-1h"` 会查询两小时前到一小时前的数据。

```mermaid
flowchart TB
  accTitle: 客户端如何选择后端并返回结果
  accDescr: 端点配置决定路由；同步或异步客户端接收查询文本，后端执行后返回结果模型。
config["后端配置"] --> client["DatabaseClient"]
  query["查询字符串"] --> client
  client --> sync["同步请求"]
  client --> async["异步请求"]
  sync --> server[("配置的后端")]
  async --> server
  server --> result["MetricsQueryResult"]
```

<a id="asynchronous-calls"></a>

## 在异步应用里发请求

在异步函数里，用 `await` 等待 `query_async()` 或 `query_range_async()`。下面的脚本会启动事件循环。如果应用已有事件循环，在里面调用 `await read()` 即可。

```python
import asyncio
from metricraft import DatabaseClient, PrometheusConfig

async def read():
    async with DatabaseClient(PrometheusConfig("http://localhost:9090")) as client:
        result = await client.query_async("up")
        print(result.is_success)

asyncio.run(read())
```

退出 `async with` 时会等待清理完成。如果多次请求共用一个客户端，请等请求全部结束后再调用 `await client.aclose()`。

<a id="handle-results-and-failures"></a>

## 区分空结果和调用失败

- 先看 `MetricsQueryResult` 的 `is_success`。成功后再读结果类型和数据。如果服务器返回错误，查看结果里的错误详情。
- HTTP 错误、超时和连接失败可能分别抛出 `MCHTTPError`、`TimeoutError` 和 `ConnectionError`，从 `metricraft` 导入这些异常。
- 不确定有哪些标签时，试试 `series()`、`labels()` 和 `label_values()`。它们都有异步版本。

执行已保存的查询前，确认调用者有权读取相关数据。客户端会原样发送字符串。谁能编辑、保存和运行查询，由应用决定。

<a id="configure-transport-behavior"></a>

## 分别设置连接和读取超时

```python
options = HttpClientOptions(timeout=(5.0, 30.0))
config = PrometheusConfig("http://localhost:9090", http_options=options)
```

这里给建立连接留了 5 秒，读取超时设为 30 秒。要限制服务器计算查询的时间，给查询方法传 `timeout="30s"`。请求头可以通过 `HttpClientOptions` 设置。凭据放到应用的密钥配置里，别写进查询文本。

<a id="replace-the-http-transport"></a>

## 复用应用已有的 HTTP 客户端

如果应用已经管理连接池、认证、链路追踪或重试，可以写一个适配器，把它或创建它的工厂传给 `HttpClientOptions`。下表四种类型都能从 `metricraft` 导入。同时提供实例和工厂时，优先使用实例。

| 参数 | 类型 | 什么时候用 |
| --- | --- | --- |
| `client` | `SyncHTTPTransport` | 同步调用使用这个实例。 |
| `async_client` | `AsyncHTTPTransport` | 异步调用使用这个实例。 |
| `client_factory` | `SyncHTTPTransportFactory` | 未提供 `client` 时，调用工厂创建同步传输。 |
| `async_client_factory` | `AsyncHTTPTransportFactory` | 未提供 `async_client` 时，调用工厂创建异步传输。 |

```mermaid
flowchart TB
  accTitle: 可替换的 HTTP 传输
  accDescr: 每个插槽依次选择注入实例、工厂返回值或默认传输。默认异步桥接层借用选定的同步传输。
  options["HttpClientOptions"] --> sync["同步：实例 → 工厂 → 默认实现"]
  options --> async["异步：实例 → 工厂 → 默认桥接层"]
  sync --> adapter["你的适配器或内置传输"]
  async --> adapter
  adapter --> backend[("Prometheus / VictoriaMetrics")]
  sync -. "默认桥接层借用" .-> async
```

<a id="implement-an-adapter"></a>

### 实现 get 和 post

按下面的签名实现方法，保留参数名。类型检查器通过 `Protocol` 核对接口，无须继承基类或注册。异步版的两个方法都写成 `async def`。这里先用内置客户端演示，接入自己的 HTTP 库时，替换调用 `self.inner` 的几行就行。

```python
from typing import Optional
from metricraft import DatabaseClient, HttpClientOptions, PrometheusConfig, SyncHTTPTransport
from metricraft.client import SyncHTTPClient
from metricraft.transports import HTTPBody, HTTPHeaders, HTTPParams, HTTPResponse, HTTPTimeout

class AppTransport:
    def __init__(self, inner: SyncHTTPClient):
        self.inner = inner

    def get(self, url: str, params: Optional[HTTPParams] = None, *,
            headers: Optional[HTTPHeaders] = None,
            timeout: Optional[HTTPTimeout] = None) -> HTTPResponse:
        return self.inner.get(url, params, headers=headers, timeout=timeout)

    def post(self, url: str, data: HTTPBody = None,
             params: Optional[HTTPParams] = None, *,
             headers: Optional[HTTPHeaders] = None,
             timeout: Optional[HTTPTimeout] = None,
             content_type: Optional[str] = None) -> HTTPResponse:
        return self.inner.post(url, data, params, headers=headers,
                               timeout=timeout, content_type=content_type)

    def get_text(self, url: str) -> str:
        return self.inner.get_text(url)

    def close(self) -> None:
        self.inner.close()

transport: SyncHTTPTransport = AppTransport(SyncHTTPClient(timeout=(5, 30)))
config = PrometheusConfig(
    "http://localhost:9090", http_options=HttpClientOptions(client=transport),
)
with DatabaseClient(config) as client:
    result = client.query("up")
```

返回前先把响应里的 JSON 解码为 `HTTPResponse` 字典。嵌套值的静态类型是 `object`，访问前要先确认具体类型。支持写入时，`post` 还要能接收文本和字节。如果调用方依赖前面三种 SDK 异常，就把网络错误转换成相应的异常。

健康检查需要读取纯文本时，可以实现 `get_text(url) -> str`，缺省时客户端会调用 `get()`。默认的异步桥接优先调用 `request()`，没有这个方法时会调用 `get()` 和 `post()`。

<a id="construct-transports-with-factories"></a>

### 用工厂读取配置

传入现成实例时，请求头、超时、认证和重试都沿用实例自己的设置。如果需要读取 SDK 配置，可以像下面这样写工厂函数。创建客户端时，工厂通过关键字参数接收 `http_options` 和 `connection_info`。异步传输的工厂也用普通的 `def` 定义，它还接收 `sync_client`，返回异步传输实例。

```python
from typing import Mapping
from metricraft import AsyncHTTPTransport, SyncHTTPTransport
from metricraft.client import AsyncHTTPClient

def make_sync(*, http_options: Mapping[str, object],
              connection_info: Mapping[str, object]) -> SyncHTTPTransport:
    settings = HttpClientOptions.from_mapping(http_options)
    return AppTransport(SyncHTTPClient(
        timeout=settings.timeout, default_headers=settings.default_headers,
    ))

def make_async(*, http_options: Mapping[str, object],
               connection_info: Mapping[str, object],
               sync_client: SyncHTTPTransport) -> AsyncHTTPTransport:
    return AsyncHTTPClient(sync_client=sync_client)

options = HttpClientOptions(
    timeout=(5, 30), default_headers={"X-Application": "dashboard"},
    client_factory=make_sync, async_client_factory=make_async,
)
config = PrometheusConfig("http://localhost:9090", http_options=options)
```

把 `config` 传给 `DatabaseClient` 即可。省略异步实例和工厂时，客户端会在线程池里运行同步调用。需要原生异步 I/O 时，传入相应的异步实例，或让工厂创建它。

<a id="own-transport-lifetime"></a>

### 关闭客户端，保留共享连接池

`DatabaseClient` 会清理自己选中的传输实例，包括你传入的实例。`with` 执行同步清理。同步传输可以实现 `close()`，异步传输可以实现 `aclose()`、`close()` 或同时实现两个。需要等待清理完成时，使用 `async with` 或 `await client.aclose()`。客户端会先等待已有的 `aclose()` 完成，再关闭同步传输。

内置异步桥接会借用同步传输和外部线程池。同步传输由客户端关闭，外部线程池和共享连接池留给应用关闭。写适配器的清理方法时，请保留其他请求还在用的连接池。多个请求可能同时执行时，要保证适配器线程安全，尤其是在自由线程 Python 或默认异步桥接下。
