# TypeScript API

**本地预览。** 这个 SDK 尚未发布到 npm。先在仓库里构建包含 WASM 的安装包。

```sh
cd typescript
npm ci
npm run build
npm pack
```

回到应用目录，运行 `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`。所需的 Rust 和 Node 工具见[构建说明](../../typescript/README.md)。请使用 ESM。浏览器端请将包内的 JS 和 WASM 文件放在同一个目录下，通过 HTTP 提供。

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
