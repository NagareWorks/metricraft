"""Preview two edits and optionally save a new rule file for validation."""
import argparse
from pathlib import Path

from metricraft import QueryBuilder as Q, RuleEdit, RuleFile

SOURCE = """groups:
  - name: api
    rules:
      - record: api:healthy
        expr: sum(up)
      - alert: ApiDown
        expr: |- # alert on failed scrapes
          up + )
        annotations:
          runbook: https://example.org/api
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=["promql", "metricsql"], default="promql")
    parser.add_argument("--output", type=Path, help="Create a new file without overwriting an existing one")
    args = parser.parse_args()
    mode = args.mode
    original = RuleFile.inspect("api.yml", SOURCE, mode)
    for group in original.groups:
        for rule in group.rules:
            for issue in rule.diagnostics:
                print(f"{group.name}/{rule.name} {issue.code}")

    up = Q.from_metric("up").where_eq("job", "api")
    healthy = up.sum()
    if mode == "metricsql":
        healthy = healthy.default(0)
    edits = [RuleEdit(0, 0, healthy), RuleEdit(0, 1, up.eq(0))]
    preview = RuleFile.preview("api.yml", SOURCE, edits, mode)
    for change in preview.changes:
        print(f"{change.name} {change.before} -> {change.after}")

    checked = RuleFile.inspect("candidate.yml", preview.source, mode)
    for group in checked.groups:
        for rule in group.rules:
            if rule.diagnostics:
                raise SystemExit(f"Review {group.name}/{rule.name} before saving")
    if args.output:
        try:
            with args.output.open("x", encoding="utf-8") as output:
                output.write(preview.source)
        except FileExistsError:
            parser.error(f"{args.output} already exists. Choose a new output path.")


if __name__ == "__main__":
    main()
