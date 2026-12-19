"""Run both installed consumers against isolated copies of the Python test series."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from check_backend_results import backend, labels_text, port, request, series


with TemporaryDirectory() as tmp:
    work = Path(tmp)
    start = int(time.time() // 60) * 60 - 1200
    rows = [row for row in series() if row["metric"]["__name__"] == "mc_temperature"]
    samples = [labels_text(row["metric"]) + f" {value} {start + i * 60}"
               for row in rows for i, value in enumerate(row["values"])]
    fixture = work / "data.om"
    fixture.write_bytes(("\n".join(samples) + "\n# EOF\n").encode())
    storage = work / "storage"
    subprocess.run(["promtool", "tsdb", "create-blocks-from", "openmetrics", fixture, storage], check=True)
    config = work / "prometheus.yml"
    config.write_text("scrape_configs: []\n")
    prom = f"127.0.0.1:{port()}"
    with backend(["prometheus", f"--config.file={config}", f"--storage.tsdb.path={storage}",
                  f"--web.listen-address={prom}"], f"http://{prom}/-/ready", work / "prom.log"):
        vm = f"127.0.0.1:{port()}"
        with backend([os.getenv("VICTORIA_METRICS", "victoria-metrics-prod"),
                      f"-storageDataPath={work / 'vm'}", f"-httpListenAddr={vm}",
                      "-memory.allowedBytes=128MiB", "-search.disableCache"],
                     f"http://{vm}/health", work / "vm.log"):
            request(f"http://{vm}/api/v1/import", "\n".join(
                json.dumps(dict(row, timestamps=[(start + i * 60) * 1000 for i in range(11)]))
                for row in rows).encode())
            request(f"http://{vm}/internal/force_flush", b"")
            subprocess.run(["node", "tests/pack.mjs", f"http://{prom}/api/v1/query",
                            f"http://{vm}/api/v1/query", str(start + 600)], check=True)
