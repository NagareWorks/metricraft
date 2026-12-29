# 预览规则修改

记录规则 `api:healthy` 统计了所有任务的健康实例数，告警规则 `ApiDown` 又把表达式写成了 `up + )`。这次一起改两条规则，让统计和告警都只看 API 服务。

<a id="run"></a>

## 先跑一遍

规则文件 API 计划在 0.5.0 推出。请使用主分支源码，准备好 Python 3.11 及以上版本和 Rust。激活虚拟环境后，在仓库根目录运行下面的命令。

```sh
python -m pip install -e ".[dev]"
python scripts/dev.py build
python docs/examples/04_rule_preview/main.py
```

[示例脚本](../../../examples/04_rule_preview/main.py) 自带一小段 YAML。第一行是 `RuleFile.inspect` 找到的错误，后两行是 `RuleFile.preview` 列出的修改。默认不写文件。

```text
api/ApiDown query.syntax
api:healthy sum(up) -> sum (up{job="api"})
ApiDown up + ) -> (up{job="api"} == 0)
```

<a id="review"></a>

## 核对两条修改

两条表达式共用同一个选择器。`RuleEdit` 的前两个参数分别是原文件中的规则组下标和组内规则下标，都从 0 开始。

```python
up = Q.from_metric("up").where_eq("job", "api")
edits = [RuleEdit(0, 0, up.sum()), RuleEdit(0, 1, up.eq(0))]
preview = RuleFile.preview("api.yml", SOURCE, edits, "promql")
```

`preview.changes` 按文件顺序列出变更，`preview.source` 是完整的候选 YAML，原来的注释和操作手册链接都还在。同一条规则改两次，或替换表达式无效，整批修改都会被拒绝。

如果只改记录规则，预览里依然会有那条写错的告警。因此脚本在保存前还会用 `RuleFile.inspect` 再检查一遍所有规则。只要还有诊断信息，脚本就会停下。

<a id="validate"></a>

## 检查候选文件

按你使用的后端选择一组命令。脚本只创建新文件，遇到同名文件会退出。替换线上规则前，先用对应工具检查整份文件。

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

在 MetricsQL 模式下，如果求和后没有任何时间序列，`healthy.default(0)` 会返回 0。告警仍然逐个检查实例。

```text
api/ApiDown query.syntax
api:healthy sum(up) -> (sum (up{job="api"}) default 0)
ApiDown up + ) -> (up{job="api"} == 0)
```
