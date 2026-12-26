# MetriCraft for Go

The Go package imports as `github.com/NagareWorks/metricraft/go`. The repository
root contains `go.mod`, so the module uses the shared `vX.Y.Z` tags. The first
Go release is planned for 0.5.0. Development builds use a commit from main.

[Get started in English](../docs/go.md) · [中文指南](../docs/zh/go.md)

## Link the native library

Use Go 1.24 or newer, cgo and a 64-bit C compiler. The Go package links the
Rust static archive at build time. The application does not need Python, Node
or a separate MetriCraft library at runtime.

| Go target | Rust target | C compiler |
| --- | --- | --- |
| `linux/amd64` | `x86_64-unknown-linux-gnu` | GCC with glibc |
| `windows/amd64` | `x86_64-pc-windows-gnu` | MinGW-w64 GCC |

Use `metricraft-go-linux-amd64.zip` or `metricraft-go-windows-amd64.zip` from
the same GitHub release as the Go module. Before the first release, download
the corresponding `metricraft-go-<os>-amd64` artifact from a successful main
CI run and install the module at that run's commit. Extract the inner ZIP
to a fresh directory. Check the platform and source commit in
`metricraft-go.json` and compare its SHA-256 with `libmetricraft_ffi.a`. Set
`CGO_ENABLED=1` and pass that directory in `CGO_LDFLAGS`. When reusing a
directory after replacing a C archive, rebuild with `go build -a` so the Go
cache cannot reuse an earlier link.

To build locally, run these commands at the repository root. On Linux use

```sh
cargo build --locked --release -p metricraft-ffi
export CGO_ENABLED=1
export CGO_LDFLAGS="-L$PWD/target/release"
go test -race ./go/...
```

On Windows use PowerShell with MinGW-w64 on PATH. Its import libraries must
include `libsynchronization.a` for the Rust standard library.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
cargo +stable-x86_64-pc-windows-gnu build --locked --release -p metricraft-ffi --target x86_64-pc-windows-gnu
$env:CGO_ENABLED = "1"
$env:CC = "gcc"
$env:CGO_LDFLAGS = "-L$($PWD.Path.Replace('\','/'))/target/x86_64-pc-windows-gnu/release"
go test -race ./go/...
```

For cross-compilation, set `GOOS`, `GOARCH`, `CGO_ENABLED=1` and `CC` for the
destination. Use its archive, C toolchain, system headers and libraries.
Only native builds on the two listed targets are tested. The link requires
the parsing and editing symbols added to ABI 4. An older ABI 4 archive
can fail at link time. The SDK checks the ABI version before parsing.

## Edit a saved alert

The [executable example](example_test.go) parses a PromQL rule, replaces the
threshold at child index 1 and renders the edited rule. Choose `mc.MetricsQL`
for VictoriaMetrics. Use `mc.Options{ExperimentalFunctions: true}.Parse(text)`
to opt into experimental functions. Parse errors expose a half-open byte range
for highlighting UTF-8 input.

Each successful parse, `At` or `ReplaceAt` call returns an independent owner.
Call `Close` when finished. A Go value copy shares its owner's lifetime.
Concurrent readers may finish after `Close` returns. Further calls on a closed
owner return `mc.ErrClosed`. Unchanged branches remain shared after the
original handle is closed.

## Build a new query

```go
rate := mc.Metric("http_requests_total").
    Match("job", "=", "api").
    Range("5m").
    Rate().
    Sum().By("job")
text, err := rate.GT(mc.Number(100)).Build(mc.PromQL)
```

Each method returns a new builder. Reuse `rate` to derive several alerts.
The SDK submits the full plan to Rust when you call `Build`. For repeated
rendering and edits, use `(mc.Options{}).Compile(rate)` and close the result.
Use `Find` to get occurrence paths, `ReplaceMany` for sorted, disjoint edits
or `Rewrite` to update the first or all outermost matches. A plan allows up
to 100,000 instructions and 4 MiB of operands and child indexes.

Run `go test -run '^$' -bench . -benchmem ./go` to measure construction and
batch editing, including calls across the cgo boundary.
