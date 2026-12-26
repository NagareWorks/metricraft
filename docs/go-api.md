# Go API

[Install the Go module and native library](go.md) before building. The examples use the package alias `mc`.

```go
import mc "github.com/NagareWorks/metricraft/go"
```

| Task | Start with |
| --- | --- |
| Render a new query once | Chain methods on `mc.Metric("up")` and call `Build(mc.PromQL)`. |
| Edit saved text | Use `mc.Parse` or `Options.Parse` for custom limits and feature flags. |
| Keep a plan for repeated edits | Call `Options.Compile` to get a `*Query`. |
| Find and replace subtrees | Use `Query.Find`, then `ReplaceAt` or `ReplaceMany`. |

`Builder` is immutable and has no cleanup step. Close each returned `*Query` after use. A derived query can outlive its inputs. The [saved alert example](go.md#edit) shows how to pass the rendered text to Go’s HTTP client.
