# Go API

构建前先[安装 Go 模块和静态库](go.md)。示例用 `mc` 作为包别名。

```go
import mc "github.com/NagareWorks/metricraft/go"
```

| 要做什么 | 从哪里开始 |
| --- | --- |
| 构建并输出查询文本 | 从 `mc.Metric("up")` 开始链式调用，最后调用 `Build(mc.PromQL)`。 |
| 编辑已有查询 | 用 `mc.Parse` 解析。需要自定义限制或特性开关时，使用 `Options.Parse`。 |
| 反复编辑构建结果 | 调用 `Options.Compile` 得到 `*Query`。 |
| 查找和替换子树 | 先用 `Query.Find` 获取路径，再用 `ReplaceAt` 或 `ReplaceMany` 替换。 |

`Builder` 不可变，无需手动释放。每次获得新的 `*Query`，用完后都要调用 `Close`。输入查询关闭后，派生查询仍然可用。[告警示例](go.md#edit)演示了怎样把查询文本交给 Go 的 HTTP 客户端。
