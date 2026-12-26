"""Link a clean Go module to the staged static library, without path replacements."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
MODULE = "github.com/NagareWorks/metricraft"
VERSION = "v0.5.0"


def check_symbols(library):
    # ABI 4 predates the optional parser and editor exports.
    header = (ROOT / "crates/metricraft-ffi/include/metricraft.h").read_text(encoding="utf-8")
    required = set(re.findall(r"\b(mc_\w+)\(", header))
    result = subprocess.run(["nm", "-g", "--defined-only", library],
                            capture_output=True, text=True, check=True)
    exported = set(re.findall(r"\bT (mc_\w+)$", result.stdout, re.MULTILINE))
    missing = sorted(required - exported)
    if not required or missing:
        raise ValueError("Incomplete MetriCraft static archive. Missing " + ", ".join(missing))


def proxy(directory):
    # The Go proxy escapes uppercase letters in the URL, not the ZIP prefix.
    target = directory / "github.com/!nagare!works/metricraft/@v"
    target.mkdir(parents=True)
    (target / "list").write_text(VERSION + "\n", encoding="ascii")
    (target / f"{VERSION}.info").write_text(json.dumps(
        {"Version": VERSION, "Time": "2026-01-01T00:00:00Z"}), encoding="ascii")
    shutil.copyfile(ROOT / "go.mod", target / f"{VERSION}.mod")
    with zipfile.ZipFile(target / f"{VERSION}.zip", "w") as archive:
        archive.write(ROOT / "go/testdata/queries.json", f"{MODULE}@{VERSION}/go/testdata/queries.json")
        for path in [ROOT / "go.mod", ROOT / "LICENSE",
                     *sorted((ROOT / "crates/metricraft-ffi/include").glob("*")),
                     *sorted((ROOT / "go").glob("*"))]:
            if path.suffix not in (".go", ".h", ".c", ".mod") and path.name != "LICENSE":
                continue
            archive.write(path, f"{MODULE}@{VERSION}/{path.relative_to(ROOT).as_posix()}")


def check(library, tmp):
    check_symbols(library)
    # No SDK source checkout, installed package or previously compiled cgo package
    # is visible through the proxy. Go must consume the installed header.
    proxy(tmp / "proxy")
    cwd = tmp / "consumer"
    cwd.mkdir()
    lib = tmp / "native"
    lib.mkdir()
    shutil.copyfile(library, lib / "libmetricraft_ffi.a")
    env = os.environ.copy()
    env.update(GOWORK="off", GOENV="off", GOTOOLCHAIN="local", GOFLAGS="", CGO_ENABLED="1",
               GOPROXY=(tmp / "proxy").as_uri(), GONOSUMDB=MODULE, GONOPROXY="none",
               GOMODCACHE=str(tmp / "mod"), GOCACHE=str(tmp / "cache"),
               CGO_LDFLAGS=f'"-L{lib.as_posix()}"')

    def run(*args):
        subprocess.run(args, cwd=cwd, env=env, check=True)

    run("go", "mod", "init", "example.org/alerts")
    run("go", "get", f"{MODULE}/go@{VERSION}")
    # Compile the shipped example in the downstream module.
    shutil.copyfile(ROOT / "go/example_test.go", cwd / "example_test.go")
    run("go", "test", "-count=1", ".")
    run("go", "test", "-count=1", MODULE + "/go")
    run("go", "mod", "vendor")
    run("go", "test", "-mod=vendor", "-count=1", ".")
    print("Isolated Go consumer linked and exercised the staged static library.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        check(args.library.resolve(strict=True), Path(folder).resolve())
