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
        env = patch.dict(os.environ, GITHUB_EVENT_NAME="release", RELEASE_ID="123",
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
            p.download(TAG, self.folder)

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

    def test_tags(self):
        for tag in ("v01.2.3", "v1.2.3-rc", "v1.2.3\n", "../main", "v1.2.3;id"):
            with self.assertRaises(ValueError):
                p.source(tag)

    def test_refs(self):
        for event, ref, valid in [
                ("release", "refs/tags/" + TAG, True), ("release", "refs/tags/v1.0.0", False),
                ("workflow_dispatch", "refs/heads/main", True), ("workflow_dispatch", "refs/heads/dev", False)]:
            with patch.dict(os.environ, GITHUB_EVENT_NAME=event, GITHUB_REF=ref), patch.object(
                    p, "git", side_effect=["refs/heads/main", SHA, SHA, "false", SHA, ""]) as git:
                if valid:
                    self.assertEqual(p.source(TAG), SHA)
                else:
                    with self.assertRaises(ValueError):
                        p.source(TAG)
                git.assert_called_with("merge-base", "--is-ancestor", SHA, "HEAD")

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
