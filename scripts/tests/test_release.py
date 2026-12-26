"""Offline contracts for the shared Python, npm and Go release workflow."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile
from unittest.mock import patch
from urllib.error import HTTPError

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import go_package
import release


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        self.sha = "a" * 40
        self.tag = "v0.4.0-rc.2"
        self.rc = release.versions(self.tag)

    def test_shared_tag_and_source(self):
        sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
        for tag, version, channel in [(self.tag, "0.4.0rc2", "next"), ("v0.4.0", "0.4.0", "latest")]:
            info = release.plan("pull_request", "refs/pull/7/merge", True, tag, "npm")
            self.assertEqual((info["channel"], info["live"], info["target"]), (channel, "false", "both"))
            python, npm = self.dir / tag / "python", self.dir / tag / "npm"
            release.export_source(info, sha, "python", python)
            release.export_source(info, sha, "npm", npm)
            self.assertIn(f'version = "{version}"', (python / "pyproject.toml").read_text("utf-8"))
            init = python / "python/metricraft/src/metricraft/__init__.py"
            self.assertIn(f'__version__ = "{version}"', init.read_text("utf-8"))
            self.assertEqual(json.loads((python / "metricraft-source.json").read_text())["source_commit"], sha)
            pkg = json.loads((npm / "typescript/package.json").read_text("utf-8"))
            self.assertEqual((pkg["version"], pkg["gitHead"]), (tag[1:], sha))
            self.assertNotIn("private", pkg)
        with self.assertRaises(ValueError):
            release.export_source(self.rc, "0" * 40, "npm", self.dir / "wrong")

    def test_reject_legacy_and_malformed_tags(self):
        for tag in ["", "0.4.0", "npm-v0.4.0", "v0.3.0", "v0.4.0rc1", "v0.4.0-rc.1",
                    "v0.4.0-rc.0", "v1.2", "v01.2.3", "v1.2.3-rc.04", "v1.2.3-dev",
                    "v1.2.3+meta", "v1.2.3\nlive=true", "v1.2.3\n"]:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.versions(tag)

    def test_branch_cannot_publish_and_recovery_uses_the_ref(self):
        ref = "refs/tags/" + self.tag
        with self.assertRaises(ValueError):
            release.plan("workflow_dispatch", "refs/heads/main", True, self.tag, "both")
        with self.assertRaises(ValueError):
            release.plan("push", "refs/heads/v0.4.0", False, self.tag, "both")
        for side in ["python", "npm"]:
            result = release.plan("workflow_dispatch", ref, True, "v0.4.0", side)
            self.assertEqual((result["live"], result["tag"], result["target"]), ("true", self.tag, side))
        self.assertEqual(release.plan("workflow_dispatch", ref, False, "", "both")["live"], "false")
        self.assertEqual(release.plan("push", ref, False, "", "")["target"], "both")

    def test_tag_recheck_accepts_annotated_tags_and_rejects_moved_refs(self):
        ref = "refs/tags/" + self.tag
        with patch("release.subprocess.check_output") as remote:
            remote.return_value = f"{self.sha}\t{ref}\n"
            release.check_tag(self.tag, self.sha)
            remote.return_value = f"object\t{ref}\n{self.sha}\t{ref}^{{}}\n"
            release.check_tag(self.tag, self.sha)
            for invalid in ["", f"other\t{ref}\n", f"{self.sha}\t{ref}\nother\t{ref}^{{}}\n"]:
                remote.return_value = invalid
                with self.assertRaises(ValueError):
                    release.check_tag(self.tag, self.sha)

    def test_independent_missing_files_after_either_side_fails(self):
        wheels = [self.dir / name for name in ("a.whl", "b.whl", "c.whl", "d.whl", "s.tar.gz")]
        sdk = self.dir / "sdk.tgz"
        for file in wheels + [sdk]:
            file.write_bytes(file.name.encode())
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(sdk.read_bytes()).digest()).decode()
        npm = {"versions": {self.rc["npm"]: {"dist": {"integrity": integrity}}},
               "dist-tags": {"latest": "0.3.0", "next": self.rc["npm"]}}
        pypi = {"urls": [{"filename": f.name, "digests": {"sha256": release.digest(f)}} for f in wheels]}
        for count in range(6):
            self.assertEqual(release.missing_python(wheels, {"urls": pypi["urls"][:count]}), wheels[count:])
            self.assertEqual(release.missing_npm(sdk, self.rc, npm), [])
        self.assertEqual(release.missing_python(wheels, pypi), [])
        self.assertEqual(release.missing_npm(sdk, self.rc, None), [sdk])
        npm["dist-tags"]["latest"] = self.rc["npm"]
        with self.assertRaisesRegex(ValueError, "dist-tags"):
            release.missing_npm(sdk, self.rc, npm)
        sdk.write_bytes(b"different")
        wheels[0].write_bytes(b"different")
        with self.assertRaisesRegex(ValueError, "differs"):
            release.missing_npm(sdk, self.rc, npm)
        with self.assertRaisesRegex(ValueError, "differ"):
            release.missing_python(wheels, pypi)

    def test_recovery_cannot_roll_back_an_npm_channel(self):
        for tag, current, blocked in [
            ("v0.4.0", "0.4.1", True), ("v0.4.0", "0.4.0-rc.9", False),
            ("v0.4.0-rc.2", "0.4.0-rc.10", True), ("v0.4.0-rc.2", "0.4.0", True),
            ("v0.4.0-rc.10", "0.4.0-rc.2", False), ("v0.4.0", "unknown", True),
        ]:
            info = release.versions(tag)
            response = {"versions": {}, "dist-tags": {info["channel"]: current}}
            with self.subTest(tag=tag, current=current):
                if blocked:
                    with self.assertRaises(ValueError):
                        release.missing_npm(self.dir, info, response)
                else:
                    self.assertEqual(release.missing_npm(self.dir, info, response), [self.dir])

    @patch("release.check_tag")
    @patch("release.github_release")
    @patch("release.subprocess.run")
    def test_github_recovery_only_uploads_missing_assets(self, run, lookup, check):
        files = [self.dir / name for name in ("a.whl", "b.whl")]
        for path in files:
            path.write_bytes(path.name.encode())
        assets = [dict(name=p.name, state="uploaded", digest="sha256:" + release.digest(p)) for p in files]
        draft = dict(assets=assets, draft=True, prerelease=True, published_at=None)
        complete = dict(draft, draft=False, published_at="2026-12-01")
        for initial, commands in [(None, ["create", "upload", "edit"]),
                                  (dict(draft, assets=assets[:1]), ["upload", "edit"]),
                                  (draft, ["edit"]), (complete, [])]:
            run.reset_mock()
            lookup.side_effect = ([None, dict(draft, assets=[]), draft, complete] if initial is None else
                                  [initial, draft, complete] if len(commands) == 2 else [initial, complete])
            release.reconcile_github(files, self.rc, self.sha)
            calls = [call.args[0] for call in run.call_args_list]
            self.assertEqual([cmd[2] for cmd in calls], commands)
            if initial is None:
                self.assertIn("--verify-tag", calls[0])
                self.assertIn("--prerelease", calls[0])
            elif len(commands) == 2:
                self.assertEqual(calls[0][4:], files[1:])
        for bad in (dict(draft, assets=[dict(assets[0], digest="bad")]), dict(draft, prerelease=False)):
            run.reset_mock()
            lookup.side_effect = [bad]
            with self.assertRaises(ValueError):
                release.reconcile_github(files, self.rc, self.sha)
            run.assert_not_called()
        lookup.side_effect = [draft, draft]
        with self.assertRaisesRegex(ValueError, "not published"):
            release.reconcile_github(files, self.rc, self.sha)
        check.assert_called_with(self.tag, self.sha)

    @patch("release.check_tag")
    @patch("release.github_release")
    @patch("release.subprocess.check_output")
    @patch("release.subprocess.run")
    def test_only_a_confirmed_empty_upload_is_recoverable(self, run, read, lookup, check):
        file = self.dir / "a.whl"
        file.write_bytes(b"wheel")
        empty = dict(id=7, name=file.name, state="starter", size=0, digest=None)
        full = dict(empty, state="uploaded", size=5, digest="sha256:" + release.digest(file))
        item = dict(prerelease=True, draft=False, published_at="2026-12-01", assets=[empty])
        for changed in [full, dict(empty, id=8), dict(empty, size=5), dict(empty, name="other")]:
            read.return_value = json.dumps(changed)
            lookup.return_value = item
            with self.assertRaisesRegex(ValueError, "state changed"):
                release.reconcile_github([file], self.rc, self.sha)
            run.assert_not_called()
        read.return_value = json.dumps(empty)
        lookup.side_effect = [item, dict(item, assets=[full])]
        release.reconcile_github([file], self.rc, self.sha)
        self.assertEqual([call.args[0] for call in run.call_args_list], [
            ["gh", "api", "--method", "DELETE", "repos/{owner}/{repo}/releases/assets/7"],
            ["gh", "release", "upload", self.tag, file],
        ])

    def test_push_builds_only_and_live_dispatch_requires_a_tag_build(self):
        tag = "v0.4.0"
        ref = "refs/tags/" + tag
        push = release.plan("push", ref, True, "", "npm")
        self.assertEqual((push["live"], push["target"], push["channel"]), ("false", "both", "latest"))
        self.assertEqual(release.plan("workflow_dispatch", ref, True, "", "github")["live"], "true")
        with self.assertRaises(ValueError):
            release.plan("workflow_dispatch", ref, False, "", "github")
        run = dict(id=42, run_attempt=1, event="push", path=".github/workflows/release.yml", head_branch=tag,
                   head_sha=self.sha, status="completed", conclusion="success")
        with patch("release.check_tag") as check, patch("release.subprocess.check_output") as gh:
            for invalid in ("", "0", "42/attempts/1"):
                with self.assertRaises(ValueError):
                    release.check_build_run(invalid, tag, self.sha)
            gh.assert_not_called()
            for key, bad in (("id", 43), ("event", "workflow_dispatch"), ("event", "pull_request"),
                             ("path", "other.yml"), ("head_branch", self.tag), ("head_sha", "0" * 40),
                             ("status", "in_progress"), ("conclusion", "failure")):
                gh.return_value = json.dumps(dict(run, **{key: bad}))
                with self.subTest(key=key), self.assertRaises(ValueError):
                    release.check_build_run("42", tag, self.sha)
            gh.return_value = json.dumps(run)
            self.assertEqual(release.check_build_run("42", tag, self.sha), "1")
            check.assert_called_with(tag, self.sha)

    def test_live_jobs_pin_artifact_ids_and_reject_a_different_attempt(self):
        files = [dict(name=f"metricraft-dist-{i}", id=i, expired=False) for i in range(1, 6)]
        files.append(dict(name="metricraft-sdk", id=6, expired=False))
        files.append(dict(name="metricraft-go-linux-amd64", id=7, expired=False))
        files.append(dict(name="metricraft-go-windows-amd64", id=8, expired=False))
        with patch("release.check_build_run", return_value="1") as check, \
                patch("release.subprocess.check_output") as gh:
            gh.return_value = json.dumps(dict(artifacts=files))
            inputs = release.build_inputs("42", self.tag, self.sha, "both")
            self.assertEqual(inputs, dict(build_run="42", attempt="1", python_ids="1,2,3,4,5",
                                          npm_id=6, go_ids="7,8"))
            for invalid in (files[:-1], files + [dict(files[6], id=9)],
                            files[:6] + [dict(files[6], expired=True), files[7]]):
                gh.return_value = json.dumps(dict(artifacts=invalid))
                for target in ("both", "github"):
                    with self.subTest(target=target), self.assertRaisesRegex(ValueError, "Go package"):
                        release.build_inputs("42", self.tag, self.sha, target)
                for target in ("python", "npm"):
                    self.assertNotIn("go_ids", release.build_inputs("42", self.tag, self.sha, target))
            for i in (0, 5):
                gh.return_value = json.dumps(dict(artifacts=files[:i] + files[i + 1:]))
                missing, remaining = ("python", "npm") if i == 0 else ("npm", "python")
                for target in ("both", "github", missing):
                    with self.subTest(target=target), self.assertRaises(ValueError):
                        release.build_inputs("42", self.tag, self.sha, target)
                chosen = release.build_inputs("42", self.tag, self.sha, remaining)
                key = "npm_id" if remaining == "npm" else "python_ids"
                self.assertEqual(chosen, {"build_run": "42", "attempt": "1", key: inputs[key]})
            check.return_value = "2"
            for action in ("pending", "github"):
                with patch.dict(os.environ, BUILD_RUN="42", BUILD_ATTEMPT="1",
                                RELEASE_TAG=self.tag, SOURCE_SHA=self.sha), \
                        patch.object(sys, "argv", ["release.py", action, "python", "dist"]), \
                        self.assertRaisesRegex(ValueError, "attempt changed"):
                    release.main()
                check.assert_called_with("42", self.tag, self.sha)

    def go_files(self, tag):
        dist = self.dir / "go-dist"
        library = self.dir / go_package.LIBRARY
        library.write_bytes(b"!<arch>\nfixture")
        return [go_package.pack(library, dist, platform, tag, self.sha)
                for platform in go_package.PLATFORMS]

    def test_go_packages_match_platform_tag_commit_and_bytes(self):
        paths = self.go_files(self.tag)
        dist = paths[0].parent
        self.assertEqual(go_package.release_files(dist, self.tag, self.sha), paths)
        for tag, sha in (("v0.5.1", self.sha), (self.tag, "b" * 40)):
            with self.assertRaisesRegex(ValueError, "identity"):
                go_package.release_files(dist, tag, sha)
        with self.assertRaisesRegex(ValueError, "identity"):
            go_package.verify(paths[1], "linux-amd64", self.tag, self.sha)
        with zipfile.ZipFile(paths[0]) as archive:
            original = {name: archive.read(name) for name in archive.namelist()}
        for key, value in [(go_package.LIBRARY, b"!<arch>\nchanged"), ("NOTICE", b""), ("extra", b"")]:
            with zipfile.ZipFile(paths[0], "w") as archive:
                for name, data in {**original, key: value}.items():
                    archive.writestr(name, data)
            with self.assertRaises(ValueError):
                go_package.release_files(dist, self.tag, self.sha)
        paths[0].unlink()
        with self.assertRaisesRegex(ValueError, "both Go packages"):
            go_package.release_files(dist, self.tag, self.sha)

    @patch("release.check_tag")
    @patch("release.github_release")
    @patch("release.subprocess.run")
    def test_publish_one_release_only_after_both_registries_match(self, run, lookup, check):
        info = release.versions("v0.5.0")
        files = [self.dir / name for name in ("a.whl", "b.whl", "c.whl", "d.whl", "s.tar.gz", "sdk.tgz")]
        for file in files:
            file.write_bytes(file.name.encode())
        pypi = {"urls": [{"filename": f.name, "digests": {"sha256": release.digest(f)}} for f in files[:-1]]}
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(files[-1].read_bytes()).digest()).decode()
        npm = {"versions": {"0.5.0": {"dist": {"integrity": integrity}}}, "dist-tags": {"latest": "0.5.0"}}
        go = self.go_files(info["tag"])
        assets = [dict(name=p.name, state="uploaded", digest="sha256:" + release.digest(p))
                  for p in files + go]
        draft = dict(assets=assets, draft=True, prerelease=False, published_at=None)
        complete = dict(draft, draft=False, published_at="2026-12-20")
        with patch("release.python_files", return_value=files[:-1]), \
                patch("release.npm_file", return_value=files[-1]), patch("release.registry") as registry:
            for responses in ([None], [pypi, None], [pypi, dict(npm, **{"dist-tags": {}})],
                              [pypi, dict(npm, versions={"0.5.0": {"dist": {"integrity": "bad"}}})]):
                registry.side_effect = responses
                with self.assertRaises(ValueError):
                    release.finalize(self.dir, self.dir, go[0].parent, info, self.sha)
                run.assert_not_called()
                lookup.assert_not_called()
            # A manual npm upload has the exact integrity. Finalize twice without publishing again.
            registry.side_effect = [pypi, npm, pypi, npm]
            lookup.side_effect = [None, dict(draft, assets=[]), draft, complete, complete]
            for _ in range(2):
                release.finalize(self.dir, self.dir, go[0].parent, info, self.sha)
            calls = [call.args[0] for call in run.call_args_list]
            self.assertEqual([cmd[2] for cmd in calls], ["create", "upload", "edit"])
            self.assertNotIn("--prerelease", calls[0])
            self.assertIn("npm install @metricraft/sdk@0.5.0", calls[0][-1])
            self.assertIn("go get github.com/NagareWorks/metricraft/go@v0.5.0", calls[0][-1])
            self.assertEqual(calls[1][4:], files + go)
            self.assertIn("--draft=false", calls[2])
            check.assert_called_with(info["tag"], self.sha)

    def test_lookup_failures_are_not_absence(self):
        for status in (401, 403, 429, 500):
            with patch("release.urlopen", side_effect=HTTPError("url", status, "error", {}, None)):
                with self.assertRaises(HTTPError):
                    release.registry("url")

    def test_rehearsal_does_not_consult_registries_or_request_tokens(self):
        output = self.dir / "output"
        with patch.dict(os.environ, GITHUB_EVENT_NAME="pull_request", GITHUB_REF="refs/pull/7/merge",
                        GITHUB_OUTPUT=str(output), REHEARSAL_TAG=self.tag, PUBLISH="true", TARGET="both"), \
                patch.object(sys, "argv", ["release.py", "plan"]), \
                patch("release.urlopen", side_effect=AssertionError("unexpected network request")):
            release.main()
        self.assertIn("live=false", output.read_text())
        workflow = (ROOT / ".github/workflows/release.yml").read_text("utf-8")
        for job in ("publish", "publish-npm", "github-release"):
            block = workflow.split("\n  " + job + ":\n")[1].split("\n\n")[0]
            self.assertIn("github.ref_type == 'tag'", block)
            self.assertIn("github.event_name == 'workflow_dispatch'", block)
            self.assertIn("needs.plan.outputs.live == 'true'", block)
        self.assertEqual(workflow.count("run-id: ${{ needs.plan.outputs.build-run }}"), 3)
        self.assertEqual(workflow.count("artifact-ids: ${{ needs.plan.outputs."), 3)
        self.assertIn("needs.publish-npm.result == 'success'", workflow)
        self.assertIn("scripts/release.py github dist sdk go-dist", workflow)
        self.assertIn('npm publish ./sdk/*.tgz', workflow)
        self.assertIn('--tag "$CHANNEL"', workflow)
        self.assertNotIn("npm stage", workflow)
        publisher = workflow.split("\n  publish-npm:\n")[1].split("\n  verify-published:")[0]
        self.assertIn("group: metricraft-npm-${{ needs.plan.outputs.channel }}", publisher)
