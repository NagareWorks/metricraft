"""Stage and verify the static archives used with the Go module."""
import hashlib
import json
from pathlib import Path
import zipfile

ROOT = Path(__file__).resolve().parents[1]
MODULE = "github.com/NagareWorks/metricraft"
PLATFORMS = ("linux-amd64", "windows-amd64")
LIBRARY = "libmetricraft_ffi.a"
MANIFEST = "metricraft-go.json"


def metadata(platform, tag, sha, data):
    if platform not in PLATFORMS or not data.startswith(b"!<arch>\n") or len(data) <= 8:
        raise ValueError("Expected a supported Go target and a static archive")
    return dict(module=MODULE, tag=tag, source_commit=sha, platform=platform,
                library=LIBRARY, sha256=hashlib.sha256(data).hexdigest())


def notices():
    # The same source can be checked out with LF or CRLF on Windows.
    return {name: (ROOT / name).read_text("utf-8").encode("utf-8") for name in ("LICENSE", "NOTICE")}


def pack(library, dist, platform, tag, sha):
    data = library.read_bytes()
    info = metadata(platform, tag, sha, data)
    dist.mkdir(parents=True, exist_ok=True)
    path = dist / f"metricraft-go-{platform}.zip"
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr(LIBRARY, data)
        archive.writestr(MANIFEST, json.dumps(info, indent=2) + "\n")
        for name, content in notices().items():
            archive.writestr(name, content)
    return path


def verify(path, platform, tag, sha):
    with zipfile.ZipFile(path) as archive:
        expected = notices()
        if sorted(archive.namelist()) != sorted([LIBRARY, MANIFEST, *expected]):
            raise ValueError("Unexpected Go package contents")
        data = archive.read(LIBRARY)
        if json.loads(archive.read(MANIFEST)) != metadata(platform, tag, sha, data):
            raise ValueError("Go package identity or checksum mismatch")
        if any(archive.read(name) != content for name, content in expected.items()):
            raise ValueError("Go package license or notice mismatch")
        return data


def release_files(dist, tag, sha):
    files = [dist / f"metricraft-go-{platform}.zip" for platform in PLATFORMS]
    if sorted(dist.iterdir()) != sorted(files):
        raise ValueError("Expected both Go packages and no other files")
    for path, platform in zip(files, PLATFORMS):
        verify(path, platform, tag, sha)
    return files
