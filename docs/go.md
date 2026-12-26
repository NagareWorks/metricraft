# Go SDK

[Go API reference](go-api.md) · [Edit a saved alert](#edit) · [Build a new query](#build)

Raise an alert threshold from `100` to `200` and prepare a Prometheus request with Go’s `net/http`. The example runs offline.

<a id="install"></a>

## Install the module and static library

Go support is in development. The commands below select one successful main CI run and install its Go module and Rust static library together. You need Go 1.24 or later and an authenticated GitHub CLI (`gh`). Prebuilt archives let you skip installing Rust, Python and Node.

In an empty directory, initialize a module. If you already have a module, skip this step.

```sh
go mod init example.com/alerts
```

CI keeps the archives for 14 days. If the download has expired, [build the library locally](../go/README.md). Once a [release](https://github.com/NagareWorks/metricraft/releases) includes the two Go ZIPs, you can use its archive and the tag in `metricraft-go.json` in place of the CI commit.

**Linux amd64** · Use Bash, GCC with glibc, `unzip` and `jq`.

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

**Windows amd64** · Use PowerShell 7.4+ and MinGW-w64 GCC with `libsynchronization.a` on the compiler’s library path.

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

Keep this terminal open. The linker reads `CGO_LDFLAGS` at build time. Keep a separate directory for each revision to avoid stale links. For cross-compilation or a local Rust build, see the [linking guide](../go/README.md).

<a id="edit"></a>

## Edit a saved alert

```mermaid
flowchart TD
  accTitle: A threshold edit shares the left branch
  accDescr: The same rate expression feeds the original and edited alerts. Only the threshold changes.
  L["Request rate"] -->|Original| A(("> 100"))
  L -->|Edited| C(("> 200"))
```

Save this as `main.go`. In a binary comparison, `mc.Path{0}` selects the left expression and `mc.Path{1}` selects the right. `ReplaceAt` keeps the original query intact.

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

Run `go run .` to print the query from the request.

```promql
(sum (rate(requests_total[5m])) > 200)
```

To send it, call `client.Do(req)` with your own `http.Client`. Set a timeout, check the response status and close the response body. See the [live range query test](../go/backend_test.go) for a complete request to either backend.

<a id="build"></a>

## Reuse a rate calculation

Paste the following snippets at the end of `main`, before its closing brace. Each method returns a new builder. Use the same rate for a chart and an alert. Rust validates and renders the plan when you call `Build`.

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

For VictoriaMetrics, name the same calculation in a MetricsQL `WITH` binding. PromQL rejects this syntax. To expand a template before editing, compile with `mc.Options{Dialect: mc.MetricsQL}` and call `Resolve()` on the query.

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

## Search, edit and close queries

- Call `Find(mc.Filter{Kind: "selector", Name: "up"})` to list occurrences. Set `Within` to search one subtree. Paths are relative to the original root.
- Pass sorted, non-overlapping paths to `ReplaceMany`. Use `Rewrite` for the first match or all outermost matches.
- Close each returned `*Query`, including children from `At`. Copies share a lifetime. Derived queries survive closing their inputs. Concurrent operations that already acquired the root may finish. Later calls return `mc.ErrClosed`.
- `mc.Options{}` selects PromQL with default limits. Use `ExperimentalFunctions` and `BinaryFillModifiers` only when enabled on the server. `ParseError.Start` and `End` delimit UTF-8 bytes, with the end excluded.
