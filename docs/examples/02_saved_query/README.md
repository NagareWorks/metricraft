# Save a query in SQLite

A dashboard can save a query when someone clicks **Save**, then read it on every refresh. This example combines both steps in one script so you can try it without setting up a server.

<a id="offline"></a>

## Try it offline

Save [the example](main.py) as `main.py` in a Python project. Run these commands in that directory.

```sh
uv add metricraft
uv run python main.py
```

If you already have a checkout with dependencies installed, run `python docs/examples/02_saved_query/main.py` from the project root. Either way, expect two lines.

```text
sum by (job) (rate(http_requests_total[5m]))
Query succeeded (offline transport).
```

The script writes the query as `request_rate`, reads it back and calls `client.query(loaded)`. A test transport checks the exact text and returns an empty result. SQLite keeps everything in memory for this run. No HTTP request leaves your machine.

<a id="keep-the-query"></a>

## Keep a copy or use your server

Add `--database queries.sqlite` to keep the database on disk. Each run replaces the entry named `request_rate`. Use a separate file for this example. To try a running single-node VictoriaMetrics server, also pass its URL.

```sh
uv run python main.py --database queries.sqlite --url http://localhost:8428
```

Your application can replace SQLite with YAML, XML or another database. A process that only runs saved queries needs `DatabaseClient(VMSingleConfig(url))` and the text. It can skip loading the Rust builder. Check permissions and protect the stored text from unauthorized edits. The client sends exactly what it reads.
