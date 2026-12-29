"""Check generated expressions with installed promtool and a pinned MetricsQL parser."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "python/metricraft/src"), str(ROOT / "tests/conformance")]
from cases import cases, experimental_cases
from migration import parser_cases
from extensions import cases as extension_cases, FEATURES
from parsing import check as check_native_parser
from metricsql_parsing import check as check_metricsql_parser, check_generated


def check_vmalert(binary, directory, original, partial, repaired):
    for name, text in (("original", original), ("partial", partial), ("repaired", repaired)):
        path = directory / (name + ".yaml")
        path.write_text(text, encoding="utf-8")
        result = subprocess.run(
            [binary, "-dryRun", "-rule.validateExpressions=true", "-rule=" + str(path)],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30,
        )
        if name == "repaired":
            if result.returncode:
                raise AssertionError("vmalert rejected the repaired file: " + result.stdout)
        elif not result.returncode or 'invalid expression for rule "Down"' not in result.stdout:
            raise AssertionError("expected vmalert to reject Down in " + name + ": " + result.stdout)
    print("vmalert rejected both broken files and accepted the repaired rule group.")


def check_rule_preview(directory, metricsql):
    from metricraft import QueryBuilder as Q, RuleEdit, RuleFile

    source = """groups:
  - name: api
    rules:
      - record: api:total
        expr: up
      - alert: Down
        expr: |- # preserve
          up + )
"""
    up = Q.from_metric("up")
    for mode in ("promql", "metricsql"):
        total = up.sum() if mode == "promql" else Q.parse("median(up)", mode)
        result = RuleFile.preview("api.yml", source, [
            RuleEdit(0, 1, Q.parse("up == 0", mode)), RuleEdit(0, 0, total),
        ], mode)
        if len(result.changes) != 2 or "# preserve" not in result.source:
            raise AssertionError("incomplete rule preview")
        if mode == "promql":
            rules = directory / "preview.yaml"
            rules.write_text(result.source, encoding="utf-8")
            subprocess.run(["promtool", "check", "rules", str(rules)], check=True)
        else:
            if binary := os.environ.get("VMALERT"):
                partial = RuleFile.preview("api.yml", source, [RuleEdit(0, 0, total)], mode)
                check_vmalert(binary, directory, source, partial.source, result.source)
            group, = RuleFile.inspect("api.yml", result.source, mode).groups
            metricsql.extend(("preview_" + rule.name, rule.expr) for rule in group.rules)


def main():
    for tool in ("promtool", "go"):
        if shutil.which(tool) is None:
            raise SystemExit(tool + " is required for upstream parser conformance")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    artifacts = target.parent / "parser-conformance"
    artifacts.mkdir(parents=True, exist_ok=True)
    generated = [(name, query.build(mode), mode) for name, query, mode in cases()]
    generated.extend((name, query.build(mode, experimental_functions=True), mode)
                     for name, query, mode in experimental_cases())
    generated.extend((name, query.build(mode, experimental_functions=True), mode)
                     for name, query, mode in parser_cases())
    generated.extend(("extension_" + name, query.build(mode, experimental_functions=True, features=FEATURES), mode)
                     for name, query, mode in extension_cases())
    prometheus = [
        {"record": "metricraft_case_" + name, "expr": text}
        for name, text, mode in generated
        if mode == "promql"
    ]
    metricsql = [(name, text) for name, text, mode in generated if mode == "metricsql"]
    env = os.environ.copy()
    # Keep setup-go caches outside the checkout used for backend provenance.
    if not env.get("GITHUB_ACTIONS"):
        env.setdefault("GOCACHE", str(target.parent / "go-cache"))
        env.setdefault("GOMODCACHE", str(target.parent / "go-mod"))
    env.setdefault("GOTOOLCHAIN", "local")
    with tempfile.TemporaryDirectory(dir=artifacts) as directory:
        rules = Path(directory) / "rules.yaml"
        rules.write_text(
            json.dumps({"groups": [{"name": "generated", "rules": prometheus}]}),
            encoding="utf-8",
        )
        subprocess.run(["promtool", "--version"], check=True)
        subprocess.run(
            ["promtool", "--enable-feature=promql-experimental-functions," + ",".join(FEATURES), "check", "rules", "--lint=none", str(rules)], check=True
        )
        check_native_parser(generated, Path(directory))
        check_metricsql_parser(env)
        check_rule_preview(Path(directory), metricsql)
        check_generated(metricsql, env)
    print(
        "Upstream parser conformance passed: {} PromQL, {} MetricsQL cases.".format(
            len(prometheus), len(metricsql)
        )
    )


if __name__ == "__main__":
    main()
