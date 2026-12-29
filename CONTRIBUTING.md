# Contributing

MetriCraft maintains one repository for the Rust core, C ABI, Python bindings and
VictoriaMetrics client. Documentation, examples and contribution guidance are
maintained in English for new work. Existing Chinese pages remain available;
untranslated API entries fall back to their English contracts.

## Set up

Use Python 3.11+ for development and an installed Rust toolchain. The package
metadata still declares Python 3.8+; changes must respect that declaration until
it is explicitly revised. Use a dedicated virtual environment so an editable
development install does not replace the published package used by your other
applications. From the repository root:

```sh
python -m venv .venv
```

Activate with `.venv\Scripts\Activate.ps1` in Windows PowerShell or
`source .venv/bin/activate` on Linux/macOS, then:

```sh
python -m pip install -e ".[dev]"
python scripts/dev.py build
```

Set `CARGO_TARGET_DIR` before building if artifacts should live outside the
checkout. `METRICRAFT_NATIVE_LIB` can point to an explicit shared library.
Client-only imports must work without any native library.

## Architecture rules

- Support PromQL and MetricsQL through one builder and one immutable Rust AST.
- Keep transformations pure and share immutable subexpressions. Never mutate an
  expression that a caller can retain or reuse.
- Put query semantics, validation and rendering in `metricraft-core`. Keep the
  C ABI concerned with conversion, errors and ownership; Python is a fluent facade.
- Mark MetricsQL-only methods with `@vm_only` and PromQL-only methods with
  `@prom_only`, and encode the corresponding
  restriction in the Rust node. Validate nested nodes for the selected build mode.
  For shared operations with dialect-specific forms, constrain the form only.
- Treat strings as data, not syntax. Do not add implicit raw-expression fallbacks.
- Keep client I/O independent from construction. Storage, UI, authorization and
  validation of query text loaded by an application remain outside this SDK.

See [the architecture](docs/architecture.md) for supported operations and responsibility
boundaries. Keep the query language scope focused on PromQL and MetricsQL.

## Validate changes

```sh
cargo fmt --all -- --check
python scripts/dev.py rust
python scripts/dev.py query
python scripts/dev.py client
python scripts/dev.py smoke
python scripts/dev.py tests
python scripts/dev.py conformance
```

`query` runs workspace contracts for immutable expressions, literals, dialects,
modifiers and client-only imports. `client` runs mocked HTTP tests. `tests` runs
the complete current SDK Python collection. API contracts use executable witnesses
against the Rust builder, and cover direct client construction and named configuration.
`check` combines Rust,
the complete Python suite and offline examples. Test commands do not generate
coverage or bytecode files by default.

`conformance` additionally requires Go 1.24.2+ and `promtool` on PATH. CI pins Go
1.25.3, Prometheus 3.17.0 and MetricsQL v0.87.6; the MetricsQL module is test-only.
This checks generated syntax with upstream parsers, not query execution or complete
language coverage. Locally, Go caches and temporary rule files follow `CARGO_TARGET_DIR`'s
parent directory by default; `GOCACHE`/`GOMODCACHE` can override the caches.

CI also evaluates a synthetic corpus against isolated Prometheus 3.17.0 and
VictoriaMetrics 1.158.0 servers through the SDK client. This checks values, labels
and timestamps, including saved query text, sync/async calls and range evaluation.
See [backend result validation](docs/backend-validation.md) for local reproduction.
Backend failures block the existing conformance job and release gate; generated
reports stay in Actions artifacts, outside the library and unit-test collection.

The [upstream compatibility job](.github/workflows/compatibility.yml)
discovers official PromQL/MetricsQL capabilities and publishes a Job Summary plus
the `metricraft-upstream-compatibility` Actions artifact. The artifact contains
`matrix.md`, `matrix.json`, verified upstream source snapshots and the run log.
Reports, inventories and comparison snapshots are generated outputs, never committed.
This workflow runs separately from unit tests and release conformance.

The MetricsQL WITH section extracts literal inputs from the pinned module's
`TestParseSuccess` and `TestParseError` functions. A valid case counts when the
SDK renders it stably and VictoriaMetrics expands the original and rendered
queries identically. Unsupported inputs appear as gaps. Unstable output,
expansion mismatches and accepted invalid queries fail the job. With
`--compare --check`, losing a previously equivalent case also fails.

Contributors with write, maintain or admin access can request optional CI by
posting one command in a new PR conversation comment.

| Command | Checks |
| --- | --- |
| `/ci run` or `/ci run compatibility` | Discover and test live upstream capabilities. |
| `/ci run macos` | Test the Rust core and ABI, build wheels and verify installation on Intel and Apple Silicon. |
| `/ci run release` | Rehearse versioned Python and npm builds on the PR head without publishing. |

Each command tests the current PR head, including forks, with a read-only token
and no shared build caches. Find the tested repository and SHA in the run summary
under **Actions → Optional CI**. Request a new run after pushing changes.
These suites run independently of `required-checks`. **Run workflow** runs
upstream compatibility for a selected branch or tag. Fixed-version conformance
still runs on every PR.

For local reproduction, build the native SDK and run
`python scripts/compatibility/check.py --output /path/outside/checkout/compatibility`.
It requires curl, Go and promtool 3.17.0. `--offline` reuses that directory's verified
source snapshot. To check drift, download a previous artifact and pass
`--compare /download/matrix.json --check`; no repository baseline is maintained.
Missing signatures, unmatched topics and parser-rejected output fail. Backend-owned
semantics, canonical formatting and unreleased additions are explicitly classified. `sampled` means the listed witnesses parsed, not complete language or
backend-semantic support. Network/extraction failures never silently use stale data.

Add focused regression tests for behavior changes. For performance work, measure
representative construction and rendering separately from HTTP I/O; include the
revision, build profile and workload. Do not infer speedups from the use of Rust.
Native wheel publication requires the bundled library and an installed-wheel test.
Build distributions from the repository root with `python -m build`. The Python
metadata lives beside the Rust workspace so source archives can be built on their
own. The C ABI is independent of CPython, so wheels use `py3-none` with a platform
tag. Local builds use the development version in `pyproject.toml`.
After building distributions, run `python scripts/check_python_package.py <dist>`
to verify client-only use of the installed SDK without source imports or native code.
Use `--require-bundled-native` to additionally verify the packaged Rust builder.
Add `--typing` to run the installed-wheel consumer contracts with mypy (Python
3.11+ for this check). The check runs outside the checkout and verifies fluent
return types, decorated methods, operators, client calls and rejected arguments.
Both `py.typed` and the inline annotations must ship in the wheel and sdist.
The typing CI job checks the built Linux wheel with mypy and Pyright. All
native-wheel jobs execute the three downloadable examples against the installed
package without a source or native-path fallback.

For a standalone typing check after building a wheel:

```sh
python scripts/check_python_typing.py /path/to/metricraft.whl
```

Install `pyright` and Node.js to add `--pyright`, matching the typing CI job.

Keep public builder annotations complete, including aliases and special methods.
Python types describe accepted argument shapes and return values; Rust still
checks expression kinds, dialect restrictions, feature flags and value ranges.

## Documentation website

English Markdown in `docs/` and Chinese Markdown in `docs/zh/` are shared with the
custom Astro site in `website/`. Maintain new pages and API contracts in English.
Existing translated headings keep the same explicit anchors as their English counterparts.
Use Node.js 24+, Python 3.11+ and Go 1.24+ to run `npm ci`, `npm run check` and
`npm run build` from `website/`. The build generates API signatures from source,
indexes local search and checks links, fragments and assets. CI includes these
checks in `required-checks`. See [the website guide](website/README.md) for
preview and contribution instructions.

## GitHub Actions

CI runs automatically for maintainers with write access and contributors who have
already had a commit or pull request merged into this repository. Configure
GitHub Actions' fork-workflow policy to **Require approval for first-time
contributors**. A maintainer with write access must review and approve workflows
from contributors without a prior merged contribution. Opening a second pull
request does not by itself remove that requirement.

The `release` and `npm` environments protect PyPI and npm publication separately. Repository
administrators must keep its reviewers limited to current maintainers with write
access; adding a collaborator does not automatically add a release reviewer.

`Benchmarks` uses `python scripts/run_benchmarks.py --output <external-directory>`
on Linux and Windows for relevant pull requests, branch pushes and manual runs.
It measures pure Rust and the current Python/ctypes facade, then runs synthetic application
workloads and memory/lifetime probes. Timings are reported for review; failed
correctness or release checks fail the workflow. See the
[benchmark guide](benchmarks/README.md) for reproduction and artifact details.

`Native robustness` runs Rust tests with AddressSanitizer/leak detection on Linux,
followed by a bounded libFuzzer session. It is separate from timing measurement and
runs for relevant pull requests or manual dispatch. Deterministic composition seeds
also run in ordinary Rust regression tests. The shared oracle checks immutable
inputs, cached sizes, build limits and release paths; it does not prove backend
semantics. Logs, corpus and crash inputs are uploaded as Actions artifacts.
Reproduce the nightly sanitizer and fuzz commands from
[the workflow](.github/workflows/robustness.yml); generated corpus/build output
belongs outside the checkout. A configured workflow is not execution evidence.

`CI` runs on pushes to development/release branches, pull requests and manual
dispatch. It checks workflow syntax and Rust formatting, tests Python 3.8 through
3.15, and runs the pinned PromQL/MetricsQL parser corpus. Set branch protection's
required status to `required-checks`; failures, cancellations and skipped required
jobs all prevent success.

The reusable `Packages` workflow tests the Rust core/ABI and builds wheels for
Linux x86_64 and Windows x86_64 on every PR. Releases also require both macOS
architectures before publication, regardless of PR commands. Linux builds run
inside manylinux_2_28 and pass `auditwheel repair`. Each wheel contains one native
library and its source SHA; validation checks platform metadata, RECORD hashes,
client-only usage and installed native query construction without source fallbacks.
Every built wheel contains the native library and has a platform tag. The built
wheels are also installed into isolated Python 3.14 and 3.15 environments on each
selected platform, without requiring a source checkout or a Rust toolchain.

Free-threaded Python 3.14t and 3.15t run the complete Python suite with
`PYTHON_GIL=0` and `METRICRAFT_REQUIRE_FREE_THREADED=1`. Session guards fail if the
interpreter is not a free-threaded build or the GIL is enabled. The same wheel
installation matrix includes both free-threaded runtimes; its subprocesses
explicitly keep the GIL disabled even under Python's isolated mode.

Artifacts are named `metricraft-dist-<platform>` and `metricraft-dist-sdist` and
are retained for 14 days. The sdist includes the Python SDK, Rust sources and Cargo
lockfile. CI rebuilds and installs it outside the checkout with a fresh native
build directory. Source installations require Rust and a platform C linker;
missing toolchains fail installation instead of installing an unusable builder.

### Rehearse and recover a release

Use one Git tag for all three SDKs. Python and npm receive their version
metadata in separate exports of the tagged commit. The root Go module uses
the tag directly. The Go jobs link a clean consumer against the static
library from each ZIP and verify the exported symbols.

| Git tag | Python | npm | npm dist-tag |
| --- | --- | --- | --- |
| `v0.4.0-rc.2` | `0.4.0rc2` | `0.4.0-rc.2` | `next` |
| `v0.4.0` | `0.4.0` | `0.4.0` | `latest` |

For a read-only rehearsal, select a branch in **Release → Run workflow**.
Leave **publish** off and set **rehearsal-tag** to either format. For PRs,
request the full rehearsal with `/ci run release`. Ordinary CI runs the release
contract tests automatically. Never dispatch a historical tag. It uses its original workflow.

1. Push the shared tag once. This builds and tests the three SDKs. Wait for
   full CI, installs on all four wheel platforms, the sdist rebuild, checks
   against both database servers, six runtimes using the same npm archive
   and Go installs on Linux and Windows amd64.
   Keep the successful tag push run ID. Its artifacts expire after 14 days.
2. For the first npm upload, a maintainer can publish the tested `.tgz` from
   that tag run with public access and the dist-tag above. Never repack it
   or substitute a rehearsal artifact. For automated uploads, configure
   trusted publishing for `NagareWorks/metricraft`, workflow `release.yml`.
   PyPI uses environment `release`, npm uses `npm` and direct publishing.
3. Select that same tag in **Run workflow**, enter the push run ID in
   **build-run**, enable **publish** and choose a **target**. All targets
   reuse the original files. The workflow checks the tag and commit, skips
   identical uploads and stops on conflicting bytes or npm channel rollback.

| Target | Effect |
| --- | --- |
| `both` | Publish missing files independently, then finalize one GitHub Release. |
| `python` or `npm` | Upload or recover only that registry. |
| `github` | Finalize after separate uploads, without writing to either registry. |

Finalization checks public PyPI installs on all four platforms, the five
Python file hashes, npm integrity and the dist-tag. It verifies the tag,
source commit, platform, library hash and license files in each Go ZIP.
It attaches all eight files to one draft and publishes it. If interrupted,
wait for active jobs to finish and retry the missing target with the original
**build-run**.
GitHub recovery reuses matching assets and fills gaps in the same draft.

## Submit a change

Write roadmap titles and bodies, pull request titles and descriptions, and
commit subjects and bodies in English. This convention applies to MetriCraft.

Create a focused branch and pull request. Changes to `main` require resolved
review conversations and successful `required-checks`. Maintainers with write
access can merge, including their own pull requests; a separate approving review
is not required. Use squash (preferred) or rebase. Merge commits, force pushes
and branch deletion are disabled on `main`.

Describe the problem, resulting behavior,
compatibility impact and checks performed. Keep unrelated formatting out of the
change. Update the relevant example when an API changes; keep README short.
Use descriptive commit subjects (for example `fix(query): preserve shared selectors`).

Unless explicitly stated otherwise, contributions submitted for inclusion are
licensed under [Apache 2.0](LICENSE), the same license as the project.
No separate CLA is required. Contributors are credited through GitHub history.
Do not include credentials, private deployment addresses, or company-specific
configuration in examples or test fixtures.
