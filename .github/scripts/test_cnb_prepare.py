import hashlib
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.request import Request

spec = importlib.util.spec_from_file_location("prepare", Path(__file__).with_name("cnb_prepare.py"))
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)
TAG = "v0.2.7"
SHA = "a" * 40


class Prepare(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        env = patch.dict(os.environ, GITHUB_EVENT_NAME="release", RELEASE_ID="123", EVENT_PRERELEASE="false",
                         GITHUB_SHA=SHA, GITHUB_REF="refs/tags/" + TAG)
        env.start()
        self.addCleanup(env.stop)
        self.release = dict(id=123, draft=False, prerelease=False, published_at="today",
                            tag_name=TAG, assets=[
            dict(name=n, state="uploaded", size=1, digest="sha256:" + hashlib.sha256(b"x").hexdigest(),
                 browser_download_url=f"https://github.com/{p.REPO}/releases/download/{TAG}/{n}")
            for n in p.LIMIT])

    def download(self):
        with patch.object(p, "fetch", side_effect=[json.dumps(self.release)] + [b"x"] * 4):
            p.download(self.release["tag_name"], self.folder)

    def test_rc_revision(self):
        suffixes = ("-alpha.1", "-alpha.65534.65534", "-beta.1", "-beta.2.1",
                    "-rc.7", "-rc.8", "-rc.8.1", "-rc.8.2", "-rc.8.10", "-rc.9",
                    "-rc.65534.65534", "")
        keys = [p.version("v0.2.8" + s) for s in suffixes]
        self.assertLess(p.version("v0.2.7"), keys[0])
        self.assertLess(keys[-1], p.version("v0.2.9-rc.1.1"))
        for left, right in zip(keys, keys[1:]):
            self.assertLess(left, right)
        for bad in ("8.", "8.0", "8.01", "8.１", "8.65535", "8.1.2", "8.1+x",
                    "8.1\n", "08.1", "0.1", "65535.1"):
            self.assertRaises(ValueError, p.version, "v0.2.8-rc." + bad)

    def test_windows_versions(self):
        for stage, channel in enumerate(("alpha", "beta", "rc")):
            prefix = "v1.2.3-" + channel + "."
            self.assertEqual(p.version(prefix + "1"), (1, 2, 3, stage, 1, 0))
            for bad in ("0", "01", "65535", "1.0", "1.01", "1.65535", "1.2.3"):
                self.assertRaises(ValueError, p.version, prefix + bad)
        self.assertLess(p.version("v65535.65535.65535-rc.65534"), p.version("v65535.65535.65535"))
        for tag in ("v65536.0.0", "v0.65536.0", "v0.0.65536", "v0.0.0-rc.65535",
                    "v0.0.0-rc.0", "v0.0.0-rc.01", "v0.00.0"):
            self.assertRaises(ValueError, p.version, tag)

    def test_download(self):
        self.download()
        self.assertEqual({f.name for f in self.folder.iterdir()}, p.LIMIT.keys())

    def test_clean_redirect(self):
        req = Request("https://github.com/download", headers={"Authorization": "dummy"})
        dest = "https://release-assets.githubusercontent.com/github-production-release-asset/1510948945/x"
        redirected = p.AssetRedirect().redirect_request(req, None, 302, "", {}, dest)
        self.assertFalse(redirected.has_header("Authorization"))

    def test_bad_release(self):
        for field, value in dict(id=1, draft=True, prerelease=True, published_at=None,
                                 tag_name="v1.0.0", assets=[]).items():
            with patch.dict(self.release, {field: value}), self.assertRaises(ValueError):
                self.download()

    def test_bad_asset(self):
        for field, value in dict(name="../x", state="new", size=2**32,
                                 digest="bad", browser_download_url="https://example.org").items():
            with patch.dict(self.release["assets"][0], {field: value}), self.assertRaises(ValueError):
                self.download()

    def test_redirect(self):
        redirect = p.AssetRedirect().redirect_request
        req = Request("https://github.com/download")
        for host in ("http://release-assets.githubusercontent.com", "https://example.org",
                     "https://release-assets.githubusercontent.com@evil.example"):
            with self.assertRaises(ValueError):
                redirect(req, None, 302, "", {}, host + "/github-production-release-asset/1510948945/x")

    def test_alpha(self):
        self.check_rc("v0.2.8-alpha.1")

    def test_beta(self):
        self.check_rc("v0.2.8-beta.1.2")

    def test_rc(self):
        self.check_rc("v0.2.8-rc.1")

    def test_revised_rc(self):
        self.check_rc("v0.2.8-rc.8.1")

    def check_rc(self, tag):
        self.release.update(tag_name=tag, prerelease=True)
        for asset in self.release["assets"]:
            asset["browser_download_url"] = asset["browser_download_url"].replace(TAG, tag)
        self.assertRaises(ValueError, self.download)
        with patch.dict(os.environ, EVENT_PRERELEASE="true"):
            self.download()
            for change in (dict(draft=True), dict(prerelease=False), dict(prerelease=1)):
                with patch.dict(self.release, change):
                    self.assertRaises(ValueError, self.download)
        with patch.dict(os.environ, GITHUB_EVENT_NAME="workflow_dispatch"):
            self.download()

    def test_tags(self):
        for suffix in ("-rc.0", "-rc.01", "-RC.1", "-Beta.1", "-rc.1+x", "-rc.18446744073709551616"):
            self.assertRaises(ValueError, p.version, TAG + suffix)
        for tag in ("v01.2.3", "v1.2.3-rc", "v1.2.3\n", "../main", "v1.2.3;id"):
            with self.assertRaises(ValueError):
                p.source(tag)

    def test_refs(self):
        for event, ref, valid in [
                ("release", "refs/tags/" + TAG, True), ("release", "refs/tags/v1.0.0", False),
                ("workflow_dispatch", "refs/heads/main", True), ("workflow_dispatch", "refs/heads/dev", False)]:
            with patch.dict(os.environ, GITHUB_EVENT_NAME=event, GITHUB_REF=ref), patch.object(
                    p, "git", side_effect=["refs/heads/main", SHA, SHA, "false", SHA, "",
                                          '[package]\nversion="0.2.7"']) as git:
                if valid:
                    self.assertEqual(p.source(TAG), SHA)
                else:
                    with self.assertRaises(ValueError):
                        p.source(TAG)
                git.assert_any_call("merge-base", "--is-ancestor", SHA, "HEAD")

    @patch.object(p, "git", return_value="ab" * 32)
    @patch.object(p.subprocess, "run")
    def test_contract(self, run, git):
        files = {p.EXE: b"x", "manifest.sig": bytes(64)}
        manifest = dict(schema=1, product="lolhelper", target="windows-x86_64", version="0.2.7",
                        sequence=19000001, size=1, sha256=hashlib.sha256(b"x").hexdigest())
        for change in [{}, dict(sequence=True), dict(sequence=19000000), dict(version="0.2.8"),
                       dict(size=2), dict(sha256="0"*64), dict(schema=True), dict(extra=1)]:
            files["manifest.json"] = json.dumps(manifest | change, separators=(",", ":")).encode()
            for name, data in files.items():
                (self.folder / name).write_bytes(data)
            (self.folder / "SHA256SUMS.txt").write_text("".join(
                f"{hashlib.sha256(files[n]).hexdigest()}  {n}\n" for n in (p.EXE, "manifest.json", "manifest.sig")))
            if change:
                with self.assertRaises(ValueError):
                    p.verify(TAG, self.folder)
            else:
                p.verify(TAG, self.folder)
                (self.folder / "SHA256SUMS.txt").write_bytes(b"x")
                with self.assertRaises(ValueError):
                    p.verify(TAG, self.folder)


if __name__ == "__main__":
    unittest.main()
