<p align="center">
  <img src="assets/metricraft-banner.svg" alt="MetriCraft — build monitoring queries from dashboard filters" width="100%">
</p>

<p align="center">
  <a href="https://github.com/NagareWorks/metricraft/actions/workflows/ci.yml"><img src="https://github.com/NagareWorks/metricraft/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/Python-3.8%2B-3776AB?logo=python&logoColor=white" alt="Python 3.8+">
  <img src="https://img.shields.io/badge/core-Rust-CE7F52?logo=rust&logoColor=white" alt="Rust core">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/NagareWorks/metricraft" alt="License"></a>
</p>

<p align="center">
  <b>Turn dashboard filters and alert settings into PromQL or MetricsQL queries in Python, TypeScript, JavaScript or Go.</b>
</p>

<p align="center">
  <b><a href="https://nagareworks.github.io/metricraft/en/playground/">Try the playground</a></b> ·
  <a href="https://nagareworks.github.io/metricraft/">Documentation</a> ·
  <a href="#start-here">Get started</a> ·
  <a href="docs/examples/01_configurable_query/README.md">Examples</a> ·
  <a href="docs/language-support.md">Language support</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

- Build selectors from form inputs. The builder validates label names and escapes literal values.
- Reuse a base selector across panels and alerts. Immutable expressions share unchanged Rust nodes.
- Render the query as a string and save it in your existing YAML, XML or database.
- Read the string back and run it against Prometheus or VictoriaMetrics with the sync or async client.

## Build once, use anywhere

For example, a dashboard can use the same service selector for both sides of an HTTP error ratio:

```python
from metricraft import QueryBuilder as Q

requests = Q.from_metric("http_requests_total").where_eq("job", "api")
all_requests = requests.rate("5m").sum()
failed_requests = requests.where_regex("status", "5..").rate("5m").sum()

text = (failed_requests / all_requests).build("promql")
```

Every operation returns a new expression. Branches share immutable Rust nodes,
so refining `failed_requests` leaves `requests` available for reuse.

| Step | Who handles it |
| --- | --- |
| Compose filters, functions and grouping from structured inputs | MetriCraft validates and escapes values while building. |
| Save the resulting query text in YAML, XML or a database | Your application chooses its storage and format. |
| Load the text and execute it later | The client sends it to Prometheus or VictoriaMetrics. |

```python
from metricraft import DatabaseClient, PrometheusConfig

with DatabaseClient(PrometheusConfig("http://localhost:9090")) as client:
    result = client.query(text)
```

The builder's safety boundary is structured construction. The client executes
supplied query text; applications own authorization and validation of stored text.
Client-only use requires no native library.

## Start here

### Python

Requires Python 3.8+. We recommend [uv](https://docs.astral.sh/uv/) to manage
your project's dependencies and environment:

```sh
uv add metricraft
```

Or use pip:

```sh
python -m pip install metricraft
```

You can [parse and edit saved alerts](docs/query-parsing.md) with the same package.

Matching wheels include the Rust core, so no Rust
toolchain or source checkout is needed on supported platforms.
See [getting started](https://nagareworks.github.io/metricraft/getting-started/)
for examples and [contributing](CONTRIBUTING.md) for source setup.

### TypeScript and JavaScript

```sh
npm install @metricraft/sdk
```

The [ES module](docs/typescript.md) includes WebAssembly and TypeScript declarations.

### Go (in development)

[Install the Go module and matching static library](docs/go.md) on Linux or
Windows amd64. Build with Go 1.24+, cgo and a C compiler. Use your own HTTP
client to send the rendered query.

## One builder, two dialects

Select the dialect at build time. The builder checks nested expressions and
dialect-specific features such as MetricsQL `WITH` templates. Both dialects
use the same API for vector matching, grouping and subqueries.

**0.4.0** targets Prometheus 3.17.0 and VictoriaMetrics 1.158.0.
[Language support](docs/language-support.md) explains feature flags and limits.
Actions generates upstream compatibility reports and validates real backend
results; benchmark and sanitizer reports are separate artifacts.

## Explore

- [Build queries from UI selections](docs/examples/01_configurable_query/README.md)
- [Save query text and execute it later](docs/examples/02_saved_query/README.md)
- [Architecture and responsibility boundaries](docs/architecture.md)
- [Benchmarks and memory behavior](benchmarks/README.md)
- [Comparison with Grafana's query builder](docs/api-comparison.md)

Documentation is available in [English](https://nagareworks.github.io/metricraft/en/)
and [中文](https://nagareworks.github.io/metricraft/zh/), with a language switcher.
[Apache 2.0](LICENSE) · [Model training preference](AI_POLICY.md) ·
[Contributing](CONTRIBUTING.md) ·
[Contributors](https://github.com/NagareWorks/metricraft/graphs/contributors)
