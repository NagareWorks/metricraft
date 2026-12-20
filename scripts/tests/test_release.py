"""Offline contracts for the shared Python and npm release workflow."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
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
            self.assertIn("github.event_name != 'pull_request'", block)
            self.assertIn("needs.plan.outputs.live == 'true'", block)
        self.assertIn('npm publish ./sdk/*.tgz', workflow)
        self.assertIn('--tag "$CHANNEL"', workflow)
        self.assertNotIn("npm stage", workflow)
        publisher = workflow.split("\n  publish-npm:\n")[1].split("\n  verify-published:")[0]
        self.assertIn("group: metricraft-npm-${{ needs.plan.outputs.channel }}", publisher)
