# Go SDK

[Go API 参考](go-api.md) · [修改已有告警](#edit) · [构建新查询](#build)

把一条已有告警的阈值从 `100` 调到 `200`，再用 Go 的 `net/http` 准备 Prometheus 请求。示例可以离线运行。

<a id="install"></a>

## 安装模块与静态库

Go SDK 目前是开发版。下面的命令会自动选择主分支最近一次成功的 CI 构建，下载对应的 Rust 静态库，再安装同一提交的 Go 模块。需要 Go 1.24 或更高版本和已登录的 GitHub CLI（`gh`）。使用预编译包无需安装 Rust、Python 或 Node。

在空目录中初始化模块。已有 Go 项目可跳过这一步。

```sh
go mod init example.com/alerts
```

CI 的压缩包保留 14 天。如果下载已过期，可以[本地编译静态库](../../go/README.md)。等 [GitHub Release](https://github.com/NagareWorks/metricraft/releases) 提供 Go 压缩包后，也可以下载对应平台的包，用 `metricraft-go.json` 里的标签安装同版模块。

**Linux amd64** · 使用 Bash，准备好 GCC、glibc、`unzip` 和 `jq`。

```bash
set -e
repo=NagareWorks/metricraft
build=$(gh run list -R "$repo" -w ci.yml -b main -e push -s success -L 1 \
  --json databaseId,headSha)
run=$(jq -er '.[0].databaseId' <<<"$build")
sha=$(jq -er '.[0].headSha' <<<"$build")
dir="$PWD/native/$sha"
gh run download "$run" -R "$repo" -n metricraft-go-linux-amd64 -D "$dir"
unzip -q "$dir/metricraft-go-linux-amd64.zip" -d "$dir"
meta="$dir/metricraft-go.json"
test "$(jq -r .source_commit "$meta")" = "$sha"
test "$(jq -r .platform "$meta")" = linux-amd64
(cd "$dir" && printf '%s  libmetricraft_ffi.a\n' "$(jq -r .sha256 "$meta")" | sha256sum -c -)
export CGO_ENABLED=1 CC=gcc CGO_LDFLAGS="\"-L$dir\""
go get "github.com/$repo/go@$sha"
```

**Windows amd64** · 使用 PowerShell 7.4 或更新版本。确保 MinGW-w64 GCC 能找到 `libsynchronization.a`。

```powershell
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$repo = "NagareWorks/metricraft"
$run = gh run list -R $repo -w ci.yml -b main -e push -s success -L 1 `
  --json databaseId,headSha | ConvertFrom-Json
$sha = $run.headSha
$dir = "$PWD/native/$sha"
gh run download $run.databaseId -R $repo -n metricraft-go-windows-amd64 -D $dir
Expand-Archive "$dir/metricraft-go-windows-amd64.zip" -DestinationPath $dir
$meta = Get-Content "$dir/metricraft-go.json" -Raw | ConvertFrom-Json
if ($meta.platform -ne "windows-amd64" -or $meta.source_commit -ne $sha -or
    $meta.sha256 -ne (Get-FileHash "$dir/libmetricraft_ffi.a").Hash) {
    throw "Mismatched native archive"
}
$env:CGO_ENABLED = "1"
$env:CC = "gcc"
$env:CGO_LDFLAGS = '"-L' + $dir.Replace('\', '/') + '"'
go get "github.com/$repo/go@$sha"
```

接下来在同一终端操作。链接器在构建时读取 `CGO_LDFLAGS`。每个提交使用单独的目录，避免复用旧的链接结果。交叉编译和本地构建 Rust 静态库的步骤见[链接说明](../../go/README.md)。

<a id="edit"></a>

## 修改已有告警

```mermaid
flowchart TD
  accTitle: 修改阈值时复用左侧表达式
  accDescr: 新旧两条告警共享速率表达式，只替换右侧的阈值。
  L["请求速率"] -->|原告警| A(("> 100"))
  L -->|新告警| C(("> 200"))
```

将下面的代码保存为 `main.go`。二元比较中，`mc.Path{0}` 指向左侧表达式，`mc.Path{1}` 指向右侧阈值。`ReplaceAt` 返回新查询，原查询仍然可用。

```go
package main

import (
    "fmt"
    "log"
    "net/http"
    "net/url"

    mc "github.com/NagareWorks/metricraft/go"
)

func edit() (string, error) {
    alert, err := mc.Parse("sum(rate(requests_total[5m])) > 100", mc.PromQL)
    if err != nil {
        return "", err
    }
    defer alert.Close()

    limit, err := (mc.Options{}).Compile(mc.Number(200))
    if err != nil {
        return "", err
    }
    defer limit.Close()

    updated, err := alert.ReplaceAt(mc.Path{1}, limit)
    if err != nil {
        return "", err
    }
    defer updated.Close()
    return updated.Build()
}

func main() {
    text, err := edit()
    if err != nil {
        log.Fatal(err)
    }
    params := url.Values{"query": {text}}
    endpoint := "http://localhost:9090/api/v1/query"
    req, err := http.NewRequest(http.MethodGet, endpoint+"?"+params.Encode(), nil)
    if err != nil {
        log.Fatal(err)
    }
    fmt.Println(req.URL.Query().Get("query"))
}
```

执行 `go run .`，查看请求里实际携带的查询。

```promql
(sum (rate(requests_total[5m])) > 200)
```

要发送请求，将 `req` 交给应用已有的 `http.Client`，调用 `client.Do(req)`。记得设置超时、检查响应状态并关闭响应体。[区间查询测试](../../go/backend_test.go)展示了两个后端的完整请求。

<a id="build"></a>

## 复用速率表达式

把下面两段代码依次放进 `main` 末尾的右花括号之前。每个方法都会返回新构建器，一份速率表达式就能同时用于图表和告警。调用 `Build` 时，Rust 会一次性校验并渲染整条查询。

```go
rate := mc.Metric("http_requests_total").
    Match("job", "=", "api").
    Range("5m").Rate().Sum().By("job")

chart, err := rate.Build(mc.PromQL)
if err != nil {
    log.Fatal(err)
}
alert, err := rate.GT(mc.Number(200)).Build(mc.PromQL)
if err != nil {
    log.Fatal(err)
}
fmt.Println(chart)
fmt.Println(alert)
```

使用 VictoriaMetrics 时，可以通过 MetricsQL 的 `WITH` 给同一表达式命名。PromQL 不支持这个语法。需要先展开模板再编辑时，用 `mc.Options{Dialect: mc.MetricsQL}` 编译，再对查询调用 `Resolve()`。

```go
vm := mc.Ref("traffic", mc.Instant).With(mc.Binding{
    Name: "traffic", Body: rate,
})
text, err = vm.Build(mc.MetricsQL)
if err != nil {
    log.Fatal(err)
}
fmt.Println(text)
```

<a id="ownership"></a>

## 查找、编辑与释放查询

- 用 `Find(mc.Filter{Kind: "selector", Name: "up"})` 找到所有匹配位置。设置 `Within` 可以限定子树，返回的路径始终从原查询根节点开始。
- `ReplaceMany` 接收已排序且互不重叠的路径。`Rewrite` 可以替换第一个匹配项，也可以替换所有最外层匹配项。
- 每次得到新的 `*Query` 都要调用 `Close`，包括 `At` 取出的子树。复制同一个查询会共享生命周期。关闭输入后，派生查询仍可独立使用。已取得根节点的并发操作可以继续，后续调用返回 `mc.ErrClosed`。
- `mc.Options{}` 默认使用 PromQL 和原生限制。仅当服务器启用对应特性时才打开 `ExperimentalFunctions` 或 `BinaryFillModifiers`。`ParseError.Start` 和 `End` 是 UTF-8 字节偏移，包含起点，不含终点。
