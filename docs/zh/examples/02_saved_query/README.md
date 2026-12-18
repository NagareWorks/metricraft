# 把查询存到 SQLite

用户点一次**保存**，仪表盘以后每次刷新都能读出这条查询。这个脚本把保存和读取放在一起，没搭监控服务也可以试。

<a id="offline"></a>

## 先离线跑一遍

把[示例代码](../../../examples/02_saved_query/main.py)保存为 Python 项目里的 `main.py`。在同一目录下运行下面两条命令。

```sh
uv add metricraft
uv run python main.py
```

如果已经克隆了仓库并装好依赖，直接在仓库根目录运行 `python docs/examples/02_saved_query/main.py`。两种方式都会输出这两行。

```text
sum by (job) (rate(http_requests_total[5m]))
Query succeeded (offline transport).
```

脚本把查询以 `request_rate` 为名写入 SQLite，再读出来调用 `client.query(loaded)`。示例用模拟的 HTTP 传输来核对客户端发出的文本，然后返回空结果。SQLite 这次只用内存，脚本也不会向外发送 HTTP 请求。

<a id="keep-the-query"></a>

## 存到磁盘，或接入自己的服务器

加上 `--database queries.sqlite` 可以把数据库留在磁盘上。每次运行都会覆盖名为 `request_rate` 的记录，请给这个示例单独用一个文件。如果有单机版 VictoriaMetrics，还可以传入它的地址。

```sh
uv run python main.py --database queries.sqlite --url http://localhost:8428
```

应用可以改用 YAML、XML 或其他数据库存储。只负责执行查询的进程拿到文本后，用 `DatabaseClient(VMSingleConfig(url))` 就能发请求，无须加载 Rust 构建器。客户端会原样发送文本，所以应用要校验访问权限，并防止查询被擅自修改。
