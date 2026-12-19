"""Build the browser demo from the same Rust core as the Python SDK."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
manifest = ROOT / "wasm/Cargo.toml"
target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "wasm/target")).resolve()
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--sdk", action="store_true", help="Build the npm package bindings")
sdk = parser.parse_args().sdk
output = ROOT.parent / "typescript/dist" if sdk else ROOT / "public/playground-wasm"
output.mkdir(parents=True, exist_ok=True)


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


version = subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
if version != "wasm-bindgen 0.2.122":
    raise SystemExit("Install the pinned CLI: cargo install wasm-bindgen-cli --version 0.2.122 --locked")
run("cargo", "build", "--manifest-path", str(manifest), "--locked", "--release",
    "--target", "wasm32-unknown-unknown", "--target-dir", str(target))
run("wasm-bindgen", str(target / "wasm32-unknown-unknown/release/metricraft_playground.wasm"),
    "--target", "web", "--out-dir", str(output), "--out-name", "builder")
(output / "builder.js").replace(output / "_bindings.js")
shutil.copyfile(ROOT / "wasm/builder.js", output / "builder.js")
if sdk:
    shutil.copyfile(ROOT.parent / "LICENSE", output / "LICENSE")
else:
    shutil.copyfile(ROOT / "wasm/query.js", output / "query.js")
