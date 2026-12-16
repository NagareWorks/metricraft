"""Compare literal WITH cases from the pinned Go module with the native SDK."""
from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess

from metricraft import ParseError, QueryBuilder
from metricsql_parsing import oracle

MODULE = "github.com/VictoriaMetrics/metricsql"


def extract(directory, env):
    def go(*args, source=None):
        result = subprocess.run(["go", *args], cwd=directory, env=env, input=source,
                                stdout=subprocess.PIPE, check=True, timeout=180)
        return json.loads(result.stdout)

    module = go("list", "-mod=readonly", "-m", "-json", MODULE)
    if "Replace" in module:
        raise RuntimeError("WITH coverage requires the pinned MetricsQL module")
    source = (Path(module["Dir"]) / "parser_test.go").read_bytes()
    cases = go("run", "-mod=readonly", str(Path(__file__).with_name("with_cases.go")), source=source)
    if not cases or {case["Valid"] for case in cases} != {True, False}:
        raise RuntimeError("Missing positive or negative WITH cases in parser_test.go")
    return module["Version"], hashlib.sha256(source).hexdigest(), cases


def measure(directory, env):
    version, digest, cases = extract(directory, env)
    rows = []
    rendered = []
    for index, case in enumerate(cases):
        query = case["Query"]
        row = {"line": case["Line"], "valid": case["Valid"],
               "id": hashlib.sha256(query.encode()).hexdigest()}
        rows.append(row)
        try:
            parsed = QueryBuilder.parse(query, "metricsql")
        except ParseError as error:
            row["error_kind"] = error.kind
            row["status"] = "gap" if row["valid"] else "rejected_invalid"
            continue
        if not row["valid"]:
            row["status"] = "accepted_invalid"
            continue
        try:
            text = parsed.build()
            if QueryBuilder.parse(text, "metricsql").build() != text:
                row["status"] = "unstable"
                continue
        except ValueError:
            row["status"] = "unstable"
            continue
        rendered.append((index, text))

    # Compare VM expansion, not spelling. Verify the source expectations too.
    results = oracle([c["Query"] for c in cases] + [text for _, text in rendered], env)
    if len(results) != len(rows) + len(rendered):
        raise RuntimeError("Incomplete WITH oracle response")
    for row, result in zip(rows, results):
        if result["ok"] != row["valid"]:
            raise RuntimeError("Unexpected MetricsQL verdict at parser_test.go:{}".format(row["line"]))
    for (index, _), result in zip(rendered, results[len(rows):]):
        matches = result["ok"] and result["expanded"] == results[index]["expanded"]
        rows[index]["status"] = "equivalent" if matches else "mismatch"

    # The pinned v0.87.6 parser suite contains 108 distinct valid WITH
    # inputs and 72 invalid ones. Detect extractor drift even on the first
    # run, when there is no earlier artifact to compare.
    valid_ids = {r["id"] for r in rows if r["valid"]}
    invalid_ids = {r["id"] for r in rows if not r["valid"]}
    complete = len(valid_ids) >= 108 and len(invalid_ids) >= 72
    counts = Counter(row["status"] for row in rows)
    return {"version": version, "source_sha256": digest, "cases": rows, "counts": dict(counts),
            "valid": sum(r["valid"] for r in rows), "invalid": sum(not r["valid"] for r in rows),
            "corpus_complete": complete,
            "passed": complete and not (counts.keys() - {"equivalent", "rejected_invalid"})}
