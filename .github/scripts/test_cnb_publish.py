import json
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cnb_publish as c

TAG = "v1.2.3"
OLD, NEW = "a" * 40, "b" * 40
MAIN, REF = "refs/heads/main", "refs/tags/" + TAG
FILES = {n: n.encode() for n in c.FILES}
STORE = "https://storage.cnb.cool/object"


class Tests(unittest.TestCase):
    @patch.object(c, "local", return_value=FILES)
    @patch.object(c, "verify")
    @patch.object(c, "write")
    def test_dry_run(self, write, verify, local):
        with patch.object(sys, "argv", ["mirror", "--tag", TAG, "--commit", OLD, "--assets", "."]):
            c.main()
        local.assert_called_once()
        write.assert_not_called()
        verify.assert_not_called()
        workflow = (Path(__file__).resolve().parents[1] / "workflows/cnb.yml").read_text()
        steps = workflow.split("      - name: ")
        remote = [s for s in steps if "--write" in s or "--verify-remote" in s]
        self.assertEqual(len(remote), 2)
        for step in remote:
            self.assertIn("if: github.event_name == 'release' || inputs.write == true\n", step)
        self.assertEqual([s for s in steps if c.SECRET in s], remote[:1])

    @patch.object(c.http.client, "HTTPSConnection")
    def test_public_download(self, connect):
        response = connect.return_value.getresponse.return_value
        response.status = 302
        response.getheader.return_value = STORE
        self.assertRaises(ValueError, c.request, "GET", c.BASE, token="dummy", hops=1)
        connect.assert_called_once()
        connect.reset_mock()
        response.status = 200
        response.getheader.return_value = None
        response.read.side_effect = FILES.values()
        c.verify(TAG, FILES)
        for call, req, name in zip(connect.call_args_list, connect.return_value.request.call_args_list,
                                   FILES, strict=True):
            self.assertEqual(call.args, ("cnb.cool",))
            self.assertEqual(req.args, ("GET", f"/leawron/HexScope/-/releases/download/{TAG}/{name}", None, {}))

    def test_git(self):
        def plan(refs):
            return c.plan(refs, TAG, OLD, lambda a, b: a <= b)
        self.assertEqual(plan({}), [OLD + ":" + MAIN, OLD + ":" + REF])
        self.assertEqual(plan({MAIN: NEW}), [OLD + ":" + REF])
        self.assertEqual(plan({MAIN: NEW, REF: OLD}), [])
        for bad in ({MAIN: NEW, REF: NEW}, {REF: OLD}, {MAIN: NEW, "other": OLD}):
            self.assertRaises(ValueError, plan, bad)
        self.assertRaises(ValueError, c.plan, {MAIN: NEW}, TAG, OLD, lambda *_: False)

    @patch.object(c.subprocess, "run")
    def test_credentials(self, run):
        with patch.dict(os.environ, GIT_TRACE="1", HTTPS_PROXY="proxy"):
            c.git(".", "ls-remote", c.REMOTE, token="dummy-value")
        args, kw = run.call_args
        self.assertNotIn("dummy-value", repr(args))
        self.assertEqual(kw["env"].pop(c.SECRET), "dummy-value")
        self.assertNotIn("GIT_TRACE", kw["env"])
        self.assertNotIn("HTTPS_PROXY", kw["env"])
        self.assertIn("http.followRedirects=false", args[0])
        self.assertEqual(kw["stderr"], c.subprocess.DEVNULL)

    @patch.object(c.http.client, "HTTPSConnection")
    def test_redirects(self, connect):
        response = connect.return_value.getresponse.return_value
        response.status = 302
        for dest in ("https://evil.example/x", "https://storage.cnb.cool.evil.example/x",
                     "http://storage.cnb.cool/x", "https://storage.cnb.cool:444/x",
                     "https://storage.cnb.cool@evil.example/x", c.BASE):
            response.getheader.return_value = dest
            self.assertRaises(ValueError, c.request, "GET", c.BASE, hops=1)
        self.assertRaises(ValueError, c.request, "POST", c.BASE, token="test")
        self.assertRaises(ValueError, c.request, "PUT", STORE, token="test")

    @patch.object(c.time, "sleep")
    @patch.object(c, "request")
    def test_retry(self, request, sleep):
        request.side_effect = [ValueError(), b"wrong", *FILES.values()]
        c.verify(TAG, FILES)
        self.assertEqual(request.call_count, 6)
        self.assertTrue(all("token" not in call.kwargs for call in request.call_args_list))

    @patch.object(c, "publish_git")
    def test_no_token(self, git):
        self.assertRaises(ValueError, c.write, TAG, OLD, FILES, None)
        git.assert_not_called()

    def test_lifecycle(self):
        row = {}
        writes = []
        endpoint = c.BASE + "/123"

        def api(method, url, status=200, data=None, token=None, missing_ok=False):
            if method == "PUT":
                self.assertIsNone(token)
                self.assertEqual((url, data), (STORE, FILES[self.name]))
                writes.append(method)
                return
            self.assertEqual(token, "dummy")
            if method == "GET":
                if "?page=" in url:
                    return json.dumps([row] if row and "?page=1&" in url else [])
                self.assertIn(url, (endpoint, c.BASE + "/tags/" + TAG))
                return json.dumps(row) if row else None
            writes.append(method)
            if url == c.BASE:
                self.assertFalse(row)
                self.assertEqual(status, 201)
                self.assertIn(f"https://cnb.cool/leawron/HexScope/-/releases/download/{TAG}/{c.EXE}", data["body"])
                row.update(data, id="123", tag_commitish=data["target_commitish"], assets=[])
                return json.dumps(row)
            if url == endpoint + "/asset-upload-url":
                self.assertIs(data["overwrite"], False)
                self.name = data["asset_name"]
                return json.dumps(dict(expires_in_sec=5, upload_url=STORE,
                    verify_url=endpoint + "/asset-upload-confirmation/test/" + self.name))
            if method == "PATCH":
                self.assertEqual(len(row["assets"]), 4)
                row.update(data)
                return
            self.assertEqual(url, endpoint + "/asset-upload-confirmation/test/" + self.name)
            row["assets"].append(dict(name=self.name, size=len(FILES[self.name]),
                hash_algo="sha256", hash_value=c.digest(FILES[self.name])))

        def git(root, tag, commit, token, check):
            check({REF: OLD, MAIN: OLD} if row else {})

        with patch.object(c, "request", api), patch.object(c, "publish_git", git):
            args = TAG, OLD, FILES, "dummy"
            c.write(*args)
            self.assertEqual(writes.count("PUT"), 4)
            writes.clear()
            c.write(*args)
            self.assertFalse(writes)
            row["assets"].pop()
            self.assertRaises(ValueError, c.write, *args)
            self.assertFalse(writes)
            row["draft"] = True
            c.write(*args)
            self.assertEqual(writes.count("PUT"), 1)
            writes.clear()
            row["assets"][0]["hash_value"] = "bad"
            self.assertRaises(ValueError, c.write, *args)
            self.assertFalse(writes)


if __name__ == "__main__":
    unittest.main()
