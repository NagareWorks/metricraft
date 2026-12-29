# Preview rule edits

The recording rule `api:healthy` counts healthy targets across every job. The alert `ApiDown` contains a typo, `up + )`. Fix both in one edit so the count and the alert cover only the API job.

<a id="run"></a>

## Run the example

The rule file API is in development for 0.5.0. Use a checkout of the main branch, Python 3.11+ and Rust. From the repository root in an active virtual environment, run these commands.

```sh
python -m pip install -e ".[dev]"
python scripts/dev.py build
python docs/examples/04_rule_preview/main.py
```

[The script](main.py) reads a small YAML string. It prints the diagnostic from `RuleFile.inspect` and the changes from `RuleFile.preview`. It writes nothing by default.

```text
api/ApiDown query.syntax
api:healthy sum(up) -> sum (up{job="api"})
ApiDown up + ) -> (up{job="api"} == 0)
```

<a id="review"></a>

## Review both changes

The script builds both expressions from the same selector. The two numbers in each `RuleEdit` are the group and rule positions in the original file, starting at zero.

```python
up = Q.from_metric("up").where_eq("job", "api")
edits = [RuleEdit(0, 0, up.sum()), RuleEdit(0, 1, up.eq(0))]
preview = RuleFile.preview("api.yml", SOURCE, edits, "promql")
```

`preview.changes` lists the changed expressions in file order. `preview.source` contains the complete YAML, including the comment and runbook link. A duplicate target or invalid replacement rejects the whole batch.

If you edit only the recording rule, the broken alert stays in the preview. The script runs `RuleFile.inspect` again and stops if any rule still has diagnostics.

<a id="validate"></a>

## Check the candidate file

Choose one backend. The script creates a new file and refuses to overwrite an existing one. Run the corresponding tool before replacing any deployed rules.

### Prometheus

```sh
python docs/examples/04_rule_preview/main.py --output prom.yml
promtool check rules prom.yml
```

### VictoriaMetrics

```sh
python docs/examples/04_rule_preview/main.py --mode metricsql --output vm.yml
vmalert -dryRun -rule.validateExpressions=true -rule=vm.yml
```

In MetricsQL mode, `healthy.default(0)` returns zero when the sum has no series. The alert still checks individual targets.

```text
api/ApiDown query.syntax
api:healthy sum(up) -> (sum (up{job="api"}) default 0)
ApiDown up + ) -> (up{job="api"} == 0)
```
