"""Resolve a shared release tag and verify artifacts without publishing them."""
import base64
from email.parser import BytesParser
import hashlib
from http.client import IncompleteRead
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import urlopen
import zipfile

import go_package
from build_native_wheel import TARGETS
from check_native_wheel import verify


NPM_REGISTRY = "https://registry.npmjs.org/@metricraft%2fsdk"


def versions(tag):
    number = r"(?:0|[1-9][0-9]*)"
    match = re.fullmatch(rf"v({number}\.{number}\.{number})(?:-rc\.({number}))?", tag)
    if not match:
        raise ValueError("Use vX.Y.Z or vX.Y.Z-rc.N")
    base, rc = match.groups()
    python = base if rc is None else base + "rc" + rc
    if python in {"0.3.0rc1", "0.3.0", "0.4.0rc0", "0.4.0rc1"}:
        raise ValueError("Historical Python releases cannot be replayed")
    return dict(tag=tag, python=python, npm=tag[1:], channel="latest" if rc is None else "next")


def plan(event, ref, publish, rehearsal, target):
    if event not in ("push", "workflow_dispatch", "pull_request"):
        raise ValueError("Unexpected release event")
    live = event == "workflow_dispatch" and publish
    if (live or event == "push") and not ref.startswith("refs/tags/"):
        raise ValueError("Publication requires an existing release tag")
    if event != "workflow_dispatch":
        target = "both"
    if target not in ("both", "python", "npm", "github") or (target == "github" and not live):
        raise ValueError("Unknown release target")
    tag = ref[len("refs/tags/"):] if ref.startswith("refs/tags/") else rehearsal
    return dict(versions(tag), live=str(live).lower(), target=target)


def check_build_run(run_id, tag, sha):
    """Only a successful push to this exact tag may supply release bytes."""
    if not re.fullmatch("[1-9][0-9]*", run_id):
        raise ValueError("Select the build-run ID from the release tag push")
    check_tag(tag, sha)
    run = json.loads(subprocess.check_output([
        "gh", "api", f"repos/{{owner}}/{{repo}}/actions/runs/{run_id}"]))
    if (run["id"] != int(run_id) or run["event"] != "push" or
            run["path"] != ".github/workflows/release.yml" or
            run["head_branch"] != tag or run["head_sha"] != sha or
            run["status"] != "completed" or run["conclusion"] != "success"):
        raise ValueError("Expected a successful release tag build at the selected SHA")
    return str(run["run_attempt"])


def build_inputs(run_id, tag, sha, target):
    attempt = check_build_run(run_id, tag, sha)
    data = json.loads(subprocess.check_output([
        "gh", "api", f"repos/{{owner}}/{{repo}}/actions/runs/{run_id}/artifacts?per_page=100"]))
    files = [a for a in data["artifacts"] if not a["expired"]]
    python = [a["id"] for a in files if a["name"].startswith("metricraft-dist-")]
    npm = [a["id"] for a in files if a["name"] == "metricraft-sdk"]
    inputs = dict(build_run=run_id, attempt=attempt)
    if target != "npm":
        if len(python) != 5:
            raise ValueError("Expected five Python artifacts from the tag build")
        inputs["python_ids"] = ",".join(map(str, python))
    if target != "python":
        if len(npm) != 1:
            raise ValueError("Expected one npm archive from the tag build")
        inputs["npm_id"] = npm[0]
    if target in ("both", "github"):
        ids = []
        for platform in go_package.PLATFORMS:
            matches = [a["id"] for a in files if a["name"] == f"metricraft-go-{platform}"]
            if len(matches) != 1:
                raise ValueError(f"Expected one Go package for {platform} from the tag build")
            ids.append(str(matches[0]))
        inputs["go_ids"] = ",".join(ids)
    return inputs


def export_source(release, sha, side, dest):
    if subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() != sha:
        raise ValueError("Checkout does not match the release commit")
    # An archive excludes local modifications, caches and previous build outputs.
    archive = subprocess.check_output(["git", "archive", "--format=zip", sha])
    dest.mkdir(parents=True)
    with zipfile.ZipFile(io.BytesIO(archive)) as source:
        source.extractall(dest)
    if side == "npm":
        prepare_sdk(dest / "typescript", release, sha)
        return
    if side != "python":
        raise ValueError("Unknown export target")
    (dest / "metricraft-source.json").write_text(json.dumps(
        dict(source_commit=sha, source_dirty=False)), encoding="utf-8")
    project = dest / "pyproject.toml"
    init = dest / "python/metricraft/src/metricraft/__init__.py"
    old, = re.findall(r'^version = "([^"]+)"$', project.read_text("utf-8"), re.M)
    for path, key in ((project, "version"), (init, "__version__")):
        text = path.read_text("utf-8")
        field = f'{key} = "{old}"'
        if text.count(field) != 1:
            raise ValueError("Inconsistent Python version in " + str(path))
        path.write_text(text.replace(field, f'{key} = "{release["python"]}"'), encoding="utf-8")
    readme = dest / "python/metricraft/README.md"
    readme.write_text(readme.read_text("utf-8").replace("v" + old, release["tag"])
                      .replace(old, release["python"]), encoding="utf-8")


def prepare_sdk(sdk, release, sha):
    manifest = sdk / "package.json"
    package = json.loads(manifest.read_text("utf-8"))
    if package["name"] != "@metricraft/sdk" or package.pop("private") is not True:
        raise ValueError("Expected the private MetriCraft SDK source package")
    package.update(version=release["npm"], gitHead=sha)
    manifest.write_text(json.dumps(package, indent=2), encoding="utf-8")
    lock = sdk / "package-lock.json"
    data = json.loads(lock.read_text("utf-8"))
    data["version"] = data["packages"][""]["version"] = release["npm"]
    lock.write_text(json.dumps(data, indent=2), encoding="utf-8")
    readme = sdk / "README.md"
    body = readme.read_text("utf-8").split("## Build a range query", 1)[1]
    readme.write_text("# MetriCraft for TypeScript\n\n"
                      f'Install with `npm install @metricraft/sdk@{release["npm"]}`.\n\n'
                      "## Build a range query" + body, encoding="utf-8")


def python_files(dist, release, sha):
    version = release["python"]
    files = sorted(dist.iterdir())
    wheels = list(dist.glob("*.whl"))
    sdist = dist / f"metricraft-{version}.tar.gz"
    if len(files) != 5 or len(wheels) != 4 or not sdist.is_file():
        raise ValueError("Expected four wheels and one sdist")
    targets = set()
    for wheel in wheels:
        targets.add(verify(wheel, sha)["target"])
        with zipfile.ZipFile(wheel) as archive:
            metadata = BytesParser().parsebytes(archive.read(f"metricraft-{version}.dist-info/METADATA"))
            if (not wheel.name.startswith(f"metricraft-{version}-") or
                    metadata["Name"] != "metricraft" or metadata["Version"] != version):
                raise ValueError("Unexpected wheel identity")
    if targets != set(TARGETS):
        raise ValueError("Incomplete platform matrix")
    with tarfile.open(sdist) as archive:
        root = f"metricraft-{version}/"
        source = json.load(archive.extractfile(root + "metricraft-source.json"))
        info = BytesParser().parsebytes(archive.extractfile(root + "PKG-INFO").read())
        if (source != dict(source_commit=sha, source_dirty=False) or
                info["Name"] != "metricraft" or info["Version"] != version):
            raise ValueError("Unexpected source distribution identity")
    return files


def npm_file(dist, release, sha):
    path, = dist.glob("*.tgz")
    with tarfile.open(path) as archive:
        pkg = json.load(archive.extractfile("package/package.json"))
        if (pkg["name"] != "@metricraft/sdk" or pkg["version"] != release["npm"] or
                pkg["gitHead"] != sha or pkg.get("private") or
                pkg["repository"]["url"] != "git+https://github.com/NagareWorks/metricraft.git"):
            raise ValueError("Unexpected SDK identity")
        for name in ("index.js", "index.d.ts", "builder_bg.wasm"):
            if not archive.getmember("package/dist/" + name).size:
                raise ValueError("Missing SDK payload")
    return path


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def missing_python(files, response):
    existing = {} if response is None else {r["filename"]: r["digests"]["sha256"]
                                            for r in response["urls"]}
    local = {path.name: digest(path) for path in files}
    if any(local.get(name) != value for name, value in existing.items()):
        raise ValueError("PyPI files differ from this run. Resume the original run.")
    return [path for path in files if path.name not in existing]


def channel_key(version):
    # Compare the two supported SemVer forms numerically, with RCs below stable.
    match = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)(?:-rc\.([0-9]+))?", version)
    if not match:
        raise ValueError("Cannot compare npm channel version " + version)
    major, minor, patch, rc = match.groups()
    return int(major), int(minor), int(patch), rc is None, int(rc or 0)


def wait_for_visibility(label, read, *, timeout, step):
    """Poll read-only state after a write. A false result means the new state is not visible yet."""
    deadline = time.monotonic() + timeout
    delay = step
    while True:
        try:
            result = read()
            if result:
                return result
            reason = "not visible yet"
        except HTTPError as error:
            if error.code not in (404, 429) and not 500 <= error.code < 600:
                raise
            reason = f"HTTP {error.code} from {error.url}"
        except subprocess.CalledProcessError as error:
            if not re.search(rb"\bHTTP (429|5\d\d)\b", error.stderr or b""):
                raise
            reason = error.stderr.decode(errors="replace").strip()
        except (URLError, TimeoutError, ConnectionError, IncompleteRead, subprocess.TimeoutExpired) as error:
            reason = str(error)
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ValueError(f"Could not verify {label} after {timeout}s ({reason}). Check before retrying.")
        pause = min(delay, remaining)
        print(f"Waiting for {label} ({reason}). Checking again in {pause:.0f}s.", flush=True)
        time.sleep(pause)
        delay = min(delay + step, 30)


def github_release(tag):
    # The authenticated list includes drafts, including interrupted uploads.
    try:
        pages = json.loads(subprocess.check_output([
            "gh", "api", "--paginate", "--slurp", "repos/{owner}/{repo}/releases?per_page=100"],
            stderr=subprocess.PIPE, timeout=30))
    except subprocess.CalledProcessError as error:
        if error.stderr:
            print(error.stderr.decode(errors="replace").rstrip(), file=sys.stderr)
        raise
    matches = [item for page in pages for item in page if item["tag_name"] == tag]
    if len(matches) > 1:
        raise ValueError("Ambiguous release for " + tag)
    return matches[0] if matches else None


def empty_upload(asset):
    return asset["state"] == "starter" and asset["size"] == 0 and not asset.get("digest")


def clear_empty_upload(asset):
    # GitHub can leave a zero-byte starter after an upload returns 502.
    # Re-read that immutable asset ID. Never overwrite or delete by filename.
    endpoint = "repos/{owner}/{repo}/releases/assets/" + str(int(asset["id"]))
    current = json.loads(subprocess.check_output(["gh", "api", endpoint]))
    if current["name"] != asset["name"] or current["id"] != asset["id"] or not empty_upload(current):
        raise ValueError("GitHub upload state changed. Inspect the release before retrying.")
    subprocess.run(["gh", "api", "--method", "DELETE", endpoint], check=True)


def reconcile_github(files, release, sha):
    tag = release["tag"]
    rc = release["channel"] == "next"

    def missing(item, *, reading_back=False):
        if not item or item["prerelease"] != rc:
            raise ValueError("Missing release or unexpected prerelease status")
        assets = {a["name"]: a for a in item["assets"]}
        pending = []
        for path in files:
            asset = assets.get(path.name)
            if not asset or empty_upload(asset) or (
                    reading_back and asset["state"] == "uploaded" and asset.get("digest") is None):
                pending.append(path)
            elif asset["state"] != "uploaded" or asset["digest"] != "sha256:" + digest(path):
                raise ValueError("Conflicting GitHub asset " + path.name)
        return pending

    def read_back(stage, release_id=None):
        def observed():
            current = github_release(tag)
            if current is None:
                return None
            if release_id is not None and current["id"] != release_id:
                raise ValueError("GitHub release ID changed during publication")
            if missing(current, reading_back=True) and stage != "creation":
                return None
            if stage == "publication" and (current["draft"] or not current["published_at"]):
                return None
            return current

        return wait_for_visibility(f"GitHub {tag} {stage}", observed, timeout=120, step=2)

    item = github_release(tag)
    if not item:
        args = ["gh", "release", "create", tag, "--verify-tag", "--draft", "--generate-notes",
                "--notes", release_notes(release)]
        if rc:
            args.append("--prerelease")
        subprocess.run(args, check=True)
        item = read_back("creation")
    pending = missing(item)
    if pending:
        for asset in item["assets"]:
            if asset["name"] in {path.name for path in pending} and empty_upload(asset):
                clear_empty_upload(asset)
        subprocess.run(["gh", "release", "upload", tag, *pending], check=True)
        item = read_back("asset upload", item["id"])
    if item["draft"]:
        check_tag(tag, sha)
        subprocess.run(["gh", "release", "edit", tag, "--draft=false"], check=True)
        item = read_back("publication", item["id"])
    if not item["published_at"]:
        raise ValueError("GitHub release was not published with all expected files")


def missing_npm(path, release, response, *, allow_lag=False):
    if response is None:
        return [path]
    version = release["npm"]
    previous = response["versions"].get(version)
    if previous is not None:
        expected = "sha512-" + base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()
        if previous["dist"]["integrity"] != expected:
            raise ValueError("npm tarball differs from the checked artifact")
    current = response["dist-tags"].get(release["channel"])
    if release["channel"] == "next" and response["dist-tags"].get("latest") == version:
        raise ValueError("Unexpected npm dist-tags for a release candidate")
    if previous is None:
        if allow_lag and current == version:
            return [path]
        if current is not None and channel_key(current) >= channel_key(version):
            raise ValueError("Refusing to roll back or overwrite the npm channel")
        return [path]
    if current != version:
        if allow_lag and (current is None or channel_key(current) < channel_key(version)):
            return [path]
        raise ValueError("Existing npm version has unexpected dist-tags. Do not publish again.")
    return []


def registry(url):
    try:
        with urlopen(url, timeout=30) as response:
            return json.load(response)
    except HTTPError as error:
        if error.code == 404:
            return None
        raise


def wait_for_npm(path, release):
    # The version, dist-tag and tarball can become visible at different times.
    version = release["npm"]
    url = f"https://registry.npmjs.org/@metricraft/sdk/-/sdk-{version}.tgz"

    def available():
        metadata = registry(NPM_REGISTRY)
        if missing_npm(path, release, metadata, allow_lag=True):
            return False
        if metadata["versions"][version]["dist"]["tarball"] != url:
            raise ValueError("Unexpected npm tarball URL")
        expected = path.read_bytes()
        with urlopen(url, timeout=30) as response:
            # A bounded HTTPResponse.read(n) can silently return a truncated body.
            # read() enforces Content-Length when the advertised size matches our artifact.
            length = getattr(response, "length", None)
            if length is not None and length != len(expected):
                raise ValueError("Downloaded npm tarball size differs from the checked artifact")
            actual = response.read() if length is not None else response.read(len(expected) + 1)
        if actual != expected:
            raise ValueError("Downloaded npm tarball differs from the checked artifact")
        return True

    wait_for_visibility(f"npm {version}", available, timeout=600, step=10)


def check_tag(tag, sha):
    ref = "refs/tags/" + tag
    remote = subprocess.check_output(["git", "ls-remote", "origin", ref, ref + "^{}"], text=True)
    refs = {name: value for value, name in (line.split() for line in remote.splitlines())}
    if refs.get(ref + "^{}", refs.get(ref)) != sha:
        raise ValueError("Release tag missing or moved")


def pending_files(side, files, release):
    if side == "python":
        return missing_python(files, registry(
            "https://pypi.org/pypi/metricraft/" + release["python"] + "/json"))
    return missing_npm(files[0], release, registry(NPM_REGISTRY))


def wait_for_publication(side, files, release):
    if side == "npm":
        wait_for_npm(files[0], release)
    else:
        wait_for_visibility(f"PyPI {release['python']}", lambda: not pending_files(side, files, release),
                            timeout=600, step=10)


def finalize(dist, sdk, go_dist, release, sha):
    python = python_files(dist, release, sha)
    npm = npm_file(sdk, release, sha)
    go = go_package.release_files(go_dist, release["tag"], sha)
    wait_for_publication("python", python, release)
    wait_for_publication("npm", [npm], release)
    check_tag(release["tag"], sha)
    reconcile_github([*python, npm, *go], release, sha)


def release_notes(release):
    return (f"Install Python with `uv add metricraft=={release['python']}` or TypeScript with "
            f"`npm install @metricraft/sdk@{release['npm']}`.\n\n"
            f"For Go, run `go get github.com/NagareWorks/metricraft/go@{release['tag']}` "
            "and link the matching `metricraft-go-<os>-amd64.zip` archive. "
            f"[Build instructions](https://github.com/NagareWorks/metricraft/blob/{release['tag']}/go/README.md).\n\n"
            "All three SDKs use the same Rust core to build, parse and edit PromQL and MetricsQL. "
            "The attachments include four Python wheels, a source distribution, the TypeScript "
            "package with WebAssembly and two Go static libraries for Linux and Windows.\n\n")


def output(**values):
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
        for name, value in values.items():
            print(f"{name}={value}", file=stream)


def main():
    action = sys.argv[1]
    env = os.environ
    if action == "plan":
        result = plan(env["GITHUB_EVENT_NAME"], env["GITHUB_REF"], env["PUBLISH"] == "true",
                      env["REHEARSAL_TAG"], env["TARGET"])
        if result["live"] == "true":
            result.update(build_inputs(env["BUILD_RUN"], result["tag"], env["GITHUB_SHA"], result["target"]))
        output(**result)
        return
    release = versions(env["RELEASE_TAG"])
    sha = env["SOURCE_SHA"]
    if not re.fullmatch("[0-9a-f]{40}", sha):
        raise ValueError("Expected a full source SHA")
    if action in ("pending", "github"):
        # A rerun keeps the run ID. Revalidate after downloading the pinned artifact IDs.
        if check_build_run(env["BUILD_RUN"], release["tag"], sha) != env["BUILD_ATTEMPT"]:
            raise ValueError("Build attempt changed since planning. Inspect the original artifacts.")
    if action == "export":
        export_source(release, sha, sys.argv[2], Path(sys.argv[3]))
        return
    if action == "github":
        if env.get("GITHUB_REF") != "refs/tags/" + release["tag"]:
            raise ValueError("GitHub release requires the selected tag")
        finalize(Path(sys.argv[2]), Path(sys.argv[3]), Path(sys.argv[4]), release, sha)
        return
    side, dist = sys.argv[2], Path(sys.argv[3])
    if side == "python":
        files = python_files(dist, release, sha)
    elif side == "npm":
        files = [npm_file(dist, release, sha)]
    else:
        raise ValueError("Unexpected target")
    for path in files:
        print(sha, digest(path), path.name)
    if action == "check":
        return
    if action not in ("pending", "published"):
        raise ValueError("Unexpected release operation")
    check_tag(release["tag"], sha)
    if action == "published":
        wait_for_publication(side, files, release)
        return

    pending = pending_files(side, files, release)
    if pending and side == "python":
        folder = Path("missing")
        folder.mkdir()
        for path in pending:
            shutil.copyfile(path, folder / path.name)
    output(count=len(pending))


if __name__ == "__main__":
    main()
