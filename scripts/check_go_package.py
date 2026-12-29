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

from go_package import LIBRARY, MODULE, ROOT, pack, verify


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


def proxy(directory, version):
    # The Go proxy escapes uppercase letters in the URL, not the ZIP prefix.
    target = directory / "github.com/!nagare!works/metricraft/@v"
    target.mkdir(parents=True)
    (target / "list").write_text(version + "\n", encoding="ascii")
    (target / f"{version}.info").write_text(json.dumps(
        {"Version": version, "Time": "2026-01-01T00:00:00Z"}), encoding="ascii")
    shutil.copyfile(ROOT / "go.mod", target / f"{version}.mod")
    with zipfile.ZipFile(target / f"{version}.zip", "w") as archive:
        for name in ("go/testdata/queries.json", "tests/conformance/diagnostics.json",
                     "tests/conformance/rules.yaml"):
            archive.write(ROOT / name, f"{MODULE}@{version}/{name}")
        for path in [ROOT / "go.mod", ROOT / "LICENSE",
                     *sorted((ROOT / "crates/metricraft-ffi/include").glob("*")),
                     *sorted((ROOT / "go").glob("*"))]:
            if path.suffix not in (".go", ".h", ".c", ".mod") and path.name != "LICENSE":
                continue
            archive.write(path, f"{MODULE}@{version}/{path.relative_to(ROOT).as_posix()}")


def guide_example():
    def snippets(name):
        guide = (ROOT / name).read_text("utf-8")
        code = re.findall(r"^```go\n(.*?)\n```$", guide, re.M | re.S)
        expected, = re.findall(r"^```promql\n(.*?)\n```$", guide, re.M | re.S)
        return code, expected

    examples = snippets("docs/go.md")
    if examples != snippets("docs/zh/go.md"):
        raise ValueError("Go examples differ between languages")
    (main, rate, template), expected = examples
    extended = main.rstrip()[:-1] + "\n" + rate + "\n" + template + "\n}"
    return (main, extended), expected


def check(library, tmp, dist, tag):
    if tag and not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-rc\.[0-9]+)?", tag):
        raise ValueError("Invalid release tag")
    target = json.loads(subprocess.check_output(["go", "env", "-json", "GOOS", "GOARCH"]))
    platform = target["GOOS"] + "-" + target["GOARCH"]
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    package = pack(library, dist, platform, tag, sha)
    lib = tmp / "native"
    lib.mkdir()
    static = lib / LIBRARY
    static.write_bytes(verify(package, platform, tag, sha))
    check_symbols(static)
    version = tag or "v0.0.0"
    # No SDK source checkout, installed package or previously compiled cgo package
    # is visible through the proxy. Go must consume the installed header.
    proxy(tmp / "proxy", version)
    cwd = tmp / "consumer"
    cwd.mkdir()
    env = os.environ.copy()
    env.update(GOWORK="off", GOENV="off", GOTOOLCHAIN="local", GOFLAGS="", CGO_ENABLED="1",
               GOPROXY=(tmp / "proxy").as_uri(), GONOSUMDB=MODULE, GONOPROXY="none",
               GOMODCACHE=str(tmp / "mod"), GOCACHE=str(tmp / "cache"),
               CGO_LDFLAGS=f'"-L{lib.as_posix()}"')

    def run(*args):
        subprocess.run(args, cwd=cwd, env=env, check=True)

    run("go", "mod", "init", "example.org/alerts")
    run("go", "get", f"{MODULE}/go@{version}")
    # Compile the shipped example in the downstream module.
    shutil.copyfile(ROOT / "go/example_test.go", cwd / "example_test.go")
    run("go", "test", "-count=1", ".")
    run("go", "test", "-count=1", MODULE + "/go")
    run("go", "mod", "vendor")
    run("go", "test", "-mod=vendor", "-count=1", ".")
    programs, expected = guide_example()
    for code in programs:
        (cwd / "main.go").write_text(code, encoding="utf-8")
        result = subprocess.check_output(["go", "run", "-mod=vendor", "main.go"],
                                         cwd=cwd, env=env, text=True)
        if result.splitlines()[:1] != [expected]:
            raise ValueError("Go guide output differs from the documented query")
        print(result, end="")
    print("Isolated Go consumer linked and exercised the staged static library.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", type=Path)
    parser.add_argument("--dist", type=Path)
    parser.add_argument("--tag", default="")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        tmp = Path(folder).resolve()
        check(args.library.resolve(strict=True), tmp, args.dist or tmp, args.tag)
