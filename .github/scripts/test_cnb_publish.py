import json
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cnb_publish as c

TAG = "v1.2.3"
OLD, NEW = "a" * 40, "b" * 40
MAIN, REF = "refs/heads/main", "refs/tags/" + TAG
FILES = {n: n.encode() for n in c.FILES}
STORE = "https://storage.cnb.cool/object"


class Tests(unittest.TestCase):
    def test_rc_revision(self):
        suffixes = ("-alpha.1", "-alpha.65534.65534", "-beta.1", "-beta.2.1",
                    "-rc.7", "-rc.8", "-rc.8.1", "-rc.8.2", "-rc.8.10", "-rc.9",
                    "-rc.65534.65534", "")
        keys = [c.version("v0.2.8" + s) for s in suffixes]
        self.assertLess(c.version("v0.2.7"), keys[0])
        self.assertLess(keys[-1], c.version("v0.2.9-rc.1.1"))
        for left, right in zip(keys, keys[1:]):
            self.assertLess(left, right)
        for bad in ("8.", "8.0", "8.01", "8.１", "8.65535", "8.1.2", "8.1+x",
                    "8.1\n", "08.1", "0.1", "65535.1"):
            self.assertRaises(ValueError, c.version, "v0.2.8-rc." + bad)

    def test_windows_versions(self):
        for stage, channel in enumerate(("alpha", "beta", "rc")):
            prefix = "v1.2.3-" + channel + "."
            self.assertEqual(c.version(prefix + "1"), (1, 2, 3, stage, 1, 0))
            for bad in ("0", "01", "65535", "1.0", "1.01", "1.65535", "1.2.3"):
                self.assertRaises(ValueError, c.version, prefix + bad)
        self.assertLess(c.version("v65535.65535.65535-rc.65534"), c.version("v65535.65535.65535"))
        for tag in ("v65536.0.0", "v0.65536.0", "v0.0.65536", "v0.0.0-rc.65535",
                    "v0.0.0-rc.0", "v0.0.0-rc.01", "v0.00.0"):
            self.assertRaises(ValueError, c.version, tag)

    def test_confirmation(self):
        prefix = c.BASE + "/123/asset-upload-confirmation/"
        url = prefix + "abc%2Bdef=/file.zip?x=a%2Fb+c==&ttl=0"
        c.validate_confirmation(url, "123")
        for bad in (url.replace("https:", "http:"), url.replace("api.", "user@api."),
                    url.replace("cool/", "cool:444/"), url.replace("HexScope", "other"),
                    url.replace("123", "124"), url + "#", url + "%0a", url + "\r",
                    *(prefix + tail for tail in ("a/", "/b", "a/b?", "a/b/c", "a/..",
                                                  "%2e./b", "a/%252e", "a/%2f..%2fx", "%252e%252e%252fkey/b",
                                                  "a/%255c", "a/%2500", "a/b?q=%GG", "a/%xx"))):
            with self.assertRaises(c.Validation):
                c.validate_confirmation(bad, "123")

    @patch.object(c.http.client, "HTTPSConnection")
    def test_signed_target(self, connect):
        url = (c.BASE + "/123/asset-upload-confirmation/%2F%3F%23%25%2B%3D/"
               "%2fkey%252Fpart?x=+%2B&x=%25%23%3F==")
        c.validate_confirmation(url, "123")
        conn = connect.return_value
        response = conn.getresponse.return_value
        response.status = 200
        response.getheader.return_value = None
        response.read.return_value = b""
        c.request("PUT", STORE, data=b"bytes")
        self.assertNotIn("Authorization", conn.request.call_args.args[3])
        c.request("POST", url, token="dummy")
        self.assertEqual(conn.request.call_args.args[1], url.removeprefix("https://api.cnb.cool"))
        response.status = 307
        with self.assertRaisesRegex(c.Validation, "status=307"):
            c.request("POST", url, token="dummy")
        for bad in (url.replace("api.", "other."), url.replace("confirmation", "confirm"),
                    url.replace("cool/", "cool.invalid/"), url + chr(92)):
            self.assertRaises(c.Validation, c.validate_confirmation, bad, "123")

    @patch.object(c, "git")
    def test_commit_hints(self, git):
        refs = {REF: OLD, MAIN: OLD}
        args = ("hint", TAG, OLD, refs, ".", None)
        for hint in (TAG, REF, MAIN, "main", OLD):
            c.check_hint(hint, *args)
        for hint in ("--private", "HEAD~1", NEW, "aaa", "v1.2.4"):
            with self.assertRaises(c.Validation) as err:
                c.check_hint(hint, *args)
            self.assertNotIn("private", str(err.exception))
        git.assert_not_called()
        git.return_value = f"ref: {MAIN}\tHEAD\n{OLD}\tHEAD\n".encode()
        c.check_hint("HEAD", *args)
        git.return_value = (OLD + "\n").encode()
        self.assertRaises(c.Validation, c.check_hint, "HEAD", *args)
        c.check_hint(OLD[:8], *args)
        git.return_value += ("aaaaaaaa" + "b" * 32 + "\n").encode()
        self.assertRaises(c.Validation, c.check_hint, OLD[:8], *args)
        refs[MAIN] = NEW
        self.assertRaises(c.Validation, c.check_hint, "main", *args)
        refs[REF] = NEW
        self.assertRaises(c.Validation, c.check_hint, TAG, *args)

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

    def test_channels(self):
        rc = "refs/heads/rc"
        tag = "v0.2.8-rc."
        stable = {MAIN: OLD, "refs/tags/v0.2.7": OLD}
        refs = {**stable, rc: NEW, "refs/tags/" + tag + "2": NEW}
        third = "c" * 40
        def plan(state, name, oid):
            return c.plan(state, name, oid, lambda a, b: a <= b)
        for channel in ("alpha", "beta"):
            name = "v0.2.8-" + channel + ".1"
            self.assertEqual(plan(stable, name, NEW)[0], NEW + ":" + rc)
            self.assertRaises(ValueError, plan, refs, name, third)
        self.assertEqual(plan(stable, tag+"2", NEW), [NEW+":"+rc, NEW+":refs/tags/"+tag+"2"])
        self.assertEqual(plan(refs, tag+"2", NEW), [])
        revised = refs | {"refs/tags/" + tag + "2.2": NEW}
        self.assertEqual(plan(revised, tag+"2.2", NEW), [])
        self.assertEqual(plan(revised, tag+"2.10", third)[0], third+":"+rc)
        self.assertRaises(ValueError, plan, revised, tag+"2.1", third)
        self.assertEqual(plan(refs, tag+"10", third)[0], third+":"+rc)
        self.assertEqual(plan(refs, "v0.2.8", third)[0], third+":"+MAIN)
        self.assertEqual(plan(refs, tag+"1", "ab"*20), ["ab"*20+":refs/tags/"+tag+"1"])
        for state, name in [(refs, tag+"1"), (refs, tag+"2"), (refs, "v0.2.6"),
                            ({}, tag+"1"), (refs | {rc: OLD}, tag+"3")]:
            self.assertRaises(ValueError, plan, state, name, third)
        c.check_hint("rc", "hint", tag+"2", NEW, refs, ".", None)
        self.assertRaises(ValueError, c.check_hint, "main", "hint", tag+"2", NEW, refs, ".", None)

    def test_git(self):
        def plan(refs):
            return c.plan(refs, TAG, OLD, lambda a, b: a <= b)
        self.assertEqual(plan({}), [OLD + ":" + MAIN, OLD + ":" + REF])
        newer = {MAIN: NEW, "refs/tags/v1.2.4": NEW}
        self.assertEqual(plan(newer), [OLD + ":" + REF])
        self.assertEqual(plan(newer | {REF: OLD}), [])
        for bad in ({MAIN: NEW}, {MAIN: NEW, REF: OLD}, {MAIN: NEW, REF: NEW}, {REF: OLD}, {MAIN: NEW, "other": OLD}):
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
    def test_download_redirect(self, connect):
        source = f"{c.DOWNLOAD}/{TAG}/{c.EXE}"
        dest = "https://asset.cnb.cool/assets/a/b"
        response = connect.return_value.getresponse.return_value
        response.status = 302
        for bad in (STORE, dest + "?x", dest + "#fragment", dest + "/c",
                    dest.replace("/a/", "/../"), dest.replace("/a/", "/%2f/"),
                    dest.replace("https:", "http:"), dest.replace("asset.", "user@asset.")):
            response.getheader.return_value = bad
            self.assertRaises(ValueError, c.request, "GET", source, hops=1)
        response.getheader.return_value = dest
        self.assertRaises(ValueError, c.request, "GET", source, hops=2)
        success = Mock(status=200)
        success.getheader.return_value = None
        success.read.return_value = b"ok"
        connect.return_value.getresponse.side_effect = [response, success]
        self.assertEqual(c.request("GET", source, hops=1), b"ok")
        connect.return_value.request.assert_called_with("GET", "/assets/a/b", None, {})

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

    @patch.object(c.http.client, "HTTPSConnection")
    def test_status(self, connect):
        connect.return_value.getresponse.return_value.status = 403
        with self.assertRaisesRegex(c.Validation, "^HTTP GET status=403$"):
            c.request("GET", c.BASE)

    @patch.object(c, "publish_git")
    @patch.object(c, "request", side_effect=[b"[]", None])
    def test_known_draft_hidden(self, request, publish):
        publish.side_effect = lambda *args: args[-1]({"refs/tags/v0.2.7": OLD, MAIN: OLD})
        self.assertRaisesRegex(c.Validation, "known release missing",
                               c.write, "v0.2.7", OLD, FILES, "dummy")
        self.assertEqual([call.args[0] for call in request.call_args_list], ["GET", "GET"])

    def test_lifecycle(self):
        self.lifecycle(TAG, False)

    def test_rc_lifecycle(self):
        self.lifecycle("v0.2.8-alpha.1", True)
        self.lifecycle("v0.2.8-beta.1.2", True)
        self.lifecycle("v0.2.8-rc.1", True)
        self.lifecycle("v0.2.8-rc.8.1", True)

    def test_old_stable_backfill(self):
        self.lifecycle(TAG, False, old=True)

    def lifecycle(self, tag, candidate, old=False):
        ref = "refs/tags/" + tag
        state = {ref: OLD, MAIN: OLD}
        if old:
            state.update({MAIN: NEW, "refs/tags/v1.2.4": NEW})
        with patch.object(c, "refs_at", return_value=state) as refs:
            self.exercise_release(refs, tag, ref, candidate)

    def exercise_release(self, refs, tag, ref, candidate):
        state = refs.return_value
        promote = not candidate and state[MAIN] == OLD
        hide_list = hide_tag = False
        corrupt = {}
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
                    return json.dumps([row] if row and not hide_list and "?page=1&" in url else [])
                self.assertIn(url, (endpoint, c.BASE + "/tags/" + tag))
                if hide_tag and url != endpoint and row["draft"]:
                    return None
                return json.dumps(row) if row else None
            writes.append(method)
            if url == c.BASE or method == "PATCH":
                self.assertIs(data["prerelease"], candidate)
                self.assertEqual(data["make_latest"], "true" if promote and method == "PATCH" else "false")
            if url == c.BASE:
                if candidate:
                    self.assertIn("预发布", data["name"])
                    self.assertIn("测试", data["body"])
                self.assertFalse(row)
                self.assertEqual(status, 201)
                self.assertIn(f"https://cnb.cool/leawron/HexScope/-/releases/download/{tag}/{c.EXE}", data["body"])
                row.update(data, id="123", tag_commitish=data["target_commitish"], assets=[])
                return json.dumps(row)
            if url == endpoint + "/asset-upload-url":
                self.assertIs(data["overwrite"], False)
                self.name = data["asset_name"]
                return json.dumps(dict(expires_in_sec=5, upload_url=STORE,
                    verify_url=endpoint + "/asset-upload-confirmation/test%252F%2B/%2Fdir%2F" + self.name + "?x=a%2Fb+c==&ttl=0"))
            if method == "PATCH":
                self.assertEqual(len(row["assets"]), 4)
                row.update(data, is_latest=promote)
                row.update(corrupt)
                return
            self.assertEqual(url, endpoint + "/asset-upload-confirmation/test%252F%2B/%2Fdir%2F" + self.name + "?x=a%2Fb+c==&ttl=0")
            if row["assets"] is None:
                row["assets"] = []
            row["assets"].append(dict(name=self.name, size=len(FILES[self.name]),
                hash_algo="sha256", hash_value=c.digest(FILES[self.name])))

        def git(root, tag, commit, token, check):
            check(state if row else {})

        with patch.object(c, "request", api), patch.object(c, "publish_git", git):
            args = tag, OLD, FILES, "dummy"
            c.write(*args)
            self.assertEqual(writes.count("PUT"), 4)
            writes.clear()
            c.write(*args)
            self.assertFalse(writes)
            with patch.dict(row):
                del row["prerelease"], row["is_latest"]
                if candidate:
                    self.assertRaisesRegex(c.Validation, "prerelease", c.write, *args)
                else:
                    c.write(*args)
            for bad in ([1, "false"] if promote else [1, "false", True]):
                with patch.dict(row, is_latest=bad):
                    self.assertRaisesRegex(c.Validation, "is_latest", c.write, *args)
            self.assertFalse(writes)
            row["draft"] = True
            c.write(*args)
            self.assertEqual(writes, ["PATCH"])
            for change in (dict(id="456"), dict(tag_name="wrong"), dict(target_commitish=NEW),
                           dict(prerelease=not candidate), dict(is_latest=not promote)):
                with patch.dict(row, draft=True), patch.dict(corrupt, change):
                    self.assertRaises(c.Validation, c.write, *args)
            writes.clear()
            row["assets"].pop()
            self.assertRaises(ValueError, c.write, *args)
            self.assertFalse(writes)
            hide_tag = True
            row["draft"] = True
            c.write(*args)
            self.assertEqual(writes.count("PUT"), 1)
            writes.clear()
            hide_list, hide_tag = True, False
            row.update(draft=True, assets=None, tag_commitish="", target_commitish=OLD)
            for key, value in (("id", 1), ("body", "private"), ("name", "wrong"),
                               ("tag_commitish", NEW), ("target_commitish", NEW),
                               ("prerelease", not candidate), ("draft", 1), ("assets", {})):
                with self.subTest(key=key), patch.dict(row, {key: value}):
                    with self.assertRaisesRegex(c.Validation, "release[.]" + key) as err:
                        c.write(*args)
                    self.assertNotIn("private", str(err.exception))
                    self.assertFalse(writes)
            with patch.dict(row):
                del row["name"]
                self.assertRaisesRegex(c.Validation, "name missing", c.write, *args)
            refs.return_value = {ref: NEW, MAIN: OLD}
            self.assertRaisesRegex(c.Validation, "git.tag conflict", c.write, *args)
            self.assertFalse(writes)
            refs.return_value = state
            c.write(*args)
            self.assertEqual(writes, ["POST", "PUT", "POST"] * 4 + ["PATCH"])
            writes.clear()
            hide_list = False
            del row["tag_commitish"]
            c.write(*args)
            self.assertFalse(writes)
            for key, value in (("size", True), ("size", 0), ("hash_algo", "md5")):
                with patch.dict(row["assets"][0], {key: value}):
                    self.assertRaisesRegex(c.Validation, "asset[.]" + key, c.write, *args)
                    self.assertFalse(writes)
            row["assets"][0]["hash_value"] = "bad"
            self.assertRaises(ValueError, c.write, *args)
            self.assertFalse(writes)


if __name__ == "__main__":
    unittest.main()
