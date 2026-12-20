"""Run installed consumers against isolated instant and range fixtures."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from check_backend_results import backend, labels_text, port, request, series


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--matrix", action="store_true")
args = parser.parse_args()

with TemporaryDirectory() as tmp:
    work = Path(tmp)
    end = int(time.time() // 60) * 60 - 600
    start = end - 65 * 60
    rows = [row for row in series() if row["metric"]["__name__"] == "mc_temperature"]
    # Align the saved-query fixture to the last eleven minutes.
    for row in rows:
        row["timestamps"] = [end - i * 60 for i in range(10, -1, -1)]
    # Warm up rate() before the first of 61 evaluation instants.
    for job, instance, env, rate in [("api", "a", "prod", 1), ("api", "b", "prod", 2),
                                     ("web", "c", "prod", 5), ("web", "d", "dev", 9),
                                     ("worker", "e", "prod", 8)]:
        rows.append({"metric": {"__name__": "http_requests_total", "job": job,
                                "instance": instance, "env": env},
                     "values": [i * rate * 60 for i in range(66)],
                     "timestamps": [start + i * 60 for i in range(66)]})
    samples = [labels_text(row["metric"]) + f" {value} {timestamp}"
               for row in rows for timestamp, value in zip(row["timestamps"], row["values"])]
    special = {"http/request": "slash", "U__http_2f_request": "literal",
               "l_雪": "unicode", "..": "dots"}
    quoted = ",".join(f'{json.dumps(k, ensure_ascii=False)}="{v}"' for k, v in special.items())
    samples.append(f"mc_label_values{{{quoted}}} 1 {end}")
    rows.append({"metric": {"__name__": "mc_label_values", **special},
                 "values": [1], "timestamps": [end]})
    fixture = work / "data.om"
    fixture.write_bytes(("\n".join(samples) + "\n# EOF\n").encode())
    storage = work / "storage"
    subprocess.run(["promtool", "tsdb", "create-blocks-from", "openmetrics", fixture, storage], check=True)
    config = work / "prometheus.yml"
    config.write_text("scrape_configs: []\n")
    prom = f"127.0.0.1:{port()}"
    with backend(["prometheus", "--enable-feature=promql-binop-fill-modifiers",
                  f"--config.file={config}", f"--storage.tsdb.path={storage}",
                  f"--web.listen-address={prom}"], f"http://{prom}/-/ready", work / "prom.log"):
        vm = f"127.0.0.1:{port()}"
        with backend([os.getenv("VICTORIA_METRICS", "victoria-metrics-prod"),
                      f"-storageDataPath={work / 'vm'}", f"-httpListenAddr={vm}",
                      "-memory.allowedBytes=128MiB", "-search.disableCache"],
                     f"http://{vm}/health", work / "vm.log"):
            request(f"http://{vm}/api/v1/import", "\n".join(
                json.dumps(dict(row, timestamps=[t * 1000 for t in row["timestamps"]]))
                for row in rows).encode())
            request(f"http://{vm}/internal/force_flush", b"")
            subprocess.run(["node", "tests/pack.mjs", "--isolated-fixtures", *(["--matrix"] if args.matrix else []),
                            f"http://{prom}/api/v1/query",
                            f"http://{vm}/api/v1/query", str(end)], check=True)
