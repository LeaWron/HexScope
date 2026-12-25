"""Mirror an independently verified GitHub release. Default mode is offline."""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

REPO = "leawron/HexScope"
REMOTE = "https://cnb.cool/" + REPO + ".git"
DOWNLOAD = f"https://cnb.cool/{REPO}/-/releases/download"
BASE = "https://api.cnb.cool/" + REPO + "/-/releases"
EXE = "HexScope-Setup-x64.exe"
SUMS = "SHA256SUMS.txt"
FILES = (EXE, "manifest.json", "manifest.sig", SUMS)
VERSION = r"v(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"
SHA = r"[0-9a-f]{40}"
SECRET = "CNB_MIRROR_TOKEN"


def require(ok):
    if not ok:
        raise ValueError("mirror validation failed")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def local(path, tag, commit):
    require(re.fullmatch(VERSION, tag) and re.fullmatch(SHA, commit))
    require(all(not p.is_symlink() for p in (path, *path.parents)))
    require({p.name for p in path.iterdir()} == set(FILES))
    files = {}
    for name in FILES:
        p = path / name
        require(not p.is_symlink() and p.is_file() and p.stat().st_nlink == 1)
        files[name] = p.read_bytes()
        require(files[name])
    manifest = json.loads(files["manifest.json"])
    require(manifest["version"] == tag[1:] and manifest["size"] == len(files[EXE])
            and manifest["sha256"] == digest(files[EXE]) and len(files["manifest.sig"]) == 64)
    lines = files[SUMS].decode("ascii").splitlines()
    require(sorted(lines) == sorted(f"{digest(files[n])}  {n}" for n in FILES[:-1]))
    return files


def request(method, url, status=200, data=None, token=None, limit=2**20, hops=0, missing_ok=False):
    require(url.isascii() and len(url) <= 16384 and all(32 < ord(c) < 127 for c in url))
    u = urlsplit(url)
    require(url.startswith("https://") and u.netloc in (u.hostname, f"{u.hostname}:443")
            and u.path.startswith("/") and not u.path.startswith("//")
            and "#" not in url and "\\" not in url)
    headers = {}
    if url.startswith(BASE + "/") or url == BASE or url.startswith(BASE + "?"):
        headers["Accept"] = "application/vnd.cnb.api+json"
        if token:
            headers["Authorization"] = "Bearer " + token
    elif url.startswith(DOWNLOAD + "/"):
        require(method == "GET" and token is None and data is None)
    else:
        require(token is None and u.hostname != "api.cnb.cool" and re.fullmatch(
            r"(?:[a-z0-9][a-z0-9-]{0,62}\.)+(?:cnb\.cool|myqcloud\.com)", u.hostname))
    if isinstance(data, dict):
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    conn = http.client.HTTPSConnection(u.hostname, timeout=60)
    try:
        conn.request(method, url[8 + len(u.netloc):], data, headers)
        response = conn.getresponse()
        if hops and response.status in (301, 302, 303, 307, 308):
            require(method == "GET" and token is None)
            dest = response.getheader("Location")
            require(urlsplit(dest).hostname != "api.cnb.cool")
            return request("GET", dest, limit=limit, hops=hops - 1)
        if missing_ok and response.status == 404:
            return None
        require(response.status == status)
        length = response.getheader("Content-Length")
        body = response.read(limit + 1)
        require(len(body) <= limit and (length is None or int(length) == len(body)))
        return body
    finally:
        conn.close()


def verify(tag, files):
    for name, expected in files.items():
        for delay in (0, 3, 7, 15, 30, 60):
            time.sleep(delay)
            try:
                require(request("GET", f"{DOWNLOAD}/{tag}/{name}",
                                limit=len(expected), hops=4) == expected)
                break
            except (OSError, http.client.HTTPException, ValueError):
                if delay == 60:
                    raise


def plan(refs, tag, commit, ancestor):
    target = "refs/tags/" + tag
    main = "refs/heads/main"
    require(not refs or main in refs)
    require(not refs or re.fullmatch(SHA, refs[main]))
    for ref, oid in refs.items():
        require(re.fullmatch(SHA, oid))
        if ref != main:
            require(re.fullmatch("refs/tags/" + VERSION, ref) and ancestor(oid, refs[main]))
    require(refs.get(target, commit) == commit)
    updates = []
    if not refs or refs[main] != commit and ancestor(refs[main], commit):
        updates.append(commit + ":" + main)
    else:
        require(ancestor(commit, refs[main]))
    if target not in refs:
        updates.append(commit + ":" + target)
    return updates


# Git invokes this helper only for the fixed HTTPS endpoint. Never store credentials.
HELPER = """!f() { if test "$1" = get; then printf 'username=cnb\\npassword=%s\\n' "$CNB_MIRROR_TOKEN"; fi; }; f"""


def git(cwd, *args, token=None):
    env = dict(PATH=os.environ["PATH"], HOME="/dev/null", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT="0",
               GIT_ALLOW_PROTOCOL="https", GIT_NO_REPLACE_OBJECTS="1", LC_ALL="C")
    if token:
        env[SECRET] = token
    cmd = ["git", "-c", "credential.helper=" + HELPER, "-c", "http.followRedirects=false",
           "-c", "http.proxy=", "-c", "core.hooksPath=/dev/null", *args]
    return subprocess.run(cmd, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          timeout=300, check=True).stdout


def refs_at(root, token):
    refs = {}
    for line in git(root, "ls-remote", "--refs", REMOTE, token=token).decode().splitlines():
        oid, ref = line.split("\t")
        require(ref not in refs)
        refs[ref] = oid
    return refs


def publish_git(root, tag, commit, token, preflight):
    objects = git(".", "rev-parse", "--path-format=absolute", "--git-path", "objects").decode().strip()
    require("\n" not in objects and Path(objects).is_absolute())
    require(git(".", "rev-parse", "refs/tags/" + tag).decode().strip() == commit)
    require(git(".", "cat-file", "-t", commit) == b"commit\n")
    git(root, "init", "--bare", "--template=")
    (root / "objects/info").mkdir(exist_ok=True)
    (root / "objects/info/alternates").write_text(objects + "\n")
    for oid in git(root, "rev-list", commit).decode().splitlines():
        for entry in git(root, "ls-tree", "-rz", oid).split(b"\0")[:-1]:
            meta, name = entry.split(b"\t", 1)
            require(meta.startswith((b"100644 ", b"100755 "))
                    and not name.lower().startswith(b".cnb"))

    def ancestor(a, b):
        return git(root, "merge-base", a, b).decode().strip() == a

    refs = refs_at(root, token)
    updates = plan(refs, tag, commit, ancestor)
    for ref, oid in refs.items():
        if ref.startswith("refs/tags/"):
            require(git(".", "rev-parse", ref).decode().strip() == oid)
    preflight(refs)
    if updates:
        git(root, "push", "--atomic", REMOTE, *updates, token=token)
    require(not plan(refs_at(root, token), tag, commit, ancestor))


def write(tag, commit, files, token):
    require(token and re.fullmatch(r"[!-~]+", token))
    title = "HexScope " + tag
    body = (f"[GitHub 正式发行说明](https://github.com/LeaWron/HexScope/releases/tag/{tag})\n\n"
            f"[CNB 直接下载安装包]({DOWNLOAD}/{tag}/{EXE})")

    def get(url):
        return json.loads(request("GET", url, token=token))

    def inspect(row):
        require(row["tag_name"] == tag and row["tag_commitish"] == commit
                and row["name"] == title and row["body"] == body
                and row["prerelease"] is False and type(row["draft"]) is bool
                and re.fullmatch(r"[A-Za-z0-9_-]+", row["id"]))
        seen = set()
        for asset in row["assets"] if row["assets"] is not None else []:
            name = asset["name"]
            require(name in files and name not in seen and asset["size"] == len(files[name])
                    and asset["hash_algo"].lower() in ("sha256", "sha-256")
                    and asset["hash_value"].lower() == digest(files[name]))
            seen.add(name)
        require(row["draft"] or seen == set(files))
        return seen

    selected = None

    def preflight(refs):
        nonlocal selected
        ids = set()
        for page in range(1, 1001):
            rows = get(f"{BASE}?page={page}&page_size=10")
            require(isinstance(rows, list))
            if not rows:
                break
            for row in rows:
                require(row["id"] not in ids and "refs/tags/" + row["tag_name"] in refs)
                ids.add(row["id"])
                if row["tag_name"] == tag:
                    require(selected is None)
                    require(re.fullmatch(r"[A-Za-z0-9_-]+", row["id"]))
                    selected = get(BASE + "/" + row["id"])
                    require(selected["id"] == row["id"])
                    inspect(selected)
        else:
            raise ValueError()
        result = request("GET", BASE + "/tags/" + tag, missing_ok=True, token=token)
        if result is not None:
            row = json.loads(result)
            inspect(row)
            require("refs/tags/" + tag in refs and selected is not None
                    and selected["id"] == row["id"] and selected["draft"] is row["draft"])
        else:
            require(selected is None or selected["draft"])

    with tempfile.TemporaryDirectory() as directory:
        publish_git(Path(directory), tag, commit, token, preflight)
    if selected is None:
        form = dict(tag_name=tag, target_commitish=commit, name=title, body=body,
                    draft=True, prerelease=False, make_latest="false")
        selected = json.loads(request("POST", BASE, 201, form, token))
        require(selected["draft"] is True)
    inspect(selected)
    endpoint = BASE + "/" + selected["id"]

    def refresh():
        row = get(endpoint)
        require(row["id"] == selected["id"] and row["draft"] is selected["draft"])
        return inspect(row)

    seen = refresh()
    if selected["draft"]:
        for name, data in files.items():
            if name in seen:
                continue
            form = dict(asset_name=name, size=len(data), overwrite=False, ttl=0)
            ticket = json.loads(request("POST", endpoint + "/asset-upload-url", 201, form, token))
            confirm = ticket["verify_url"]
            require(ticket["expires_in_sec"] > 0 and re.fullmatch(
                re.escape(endpoint + "/asset-upload-confirmation/") +
                r"[\w-][\w.~-]*/[\w-][\w.~-]*(?:\?ttl=0)?", confirm, re.ASCII))
            require(urlsplit(ticket["upload_url"]).hostname != "api.cnb.cool")
            request("PUT", ticket["upload_url"], data=data)
            request("POST", confirm, token=token)
            seen = refresh()
            require(name in seen)
        require(seen == set(files))
        request("PATCH", endpoint, data=dict(draft=False, make_latest="false"), token=token)
    final = get(BASE + "/tags/" + tag)
    require(final["id"] == selected["id"] and final["draft"] is False)
    inspect(final)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--tag", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--verify-remote", action="store_true")
    args = parser.parse_args()
    files = local(args.assets, args.tag, args.commit)
    if args.write:
        write(args.tag, args.commit, files, os.environ.pop(SECRET, None))
    elif args.verify_remote:
        verify(args.tag, files)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        # Report only script locations, never headers, URLs or response bodies.
        tb = exc.__traceback__
        locations = []
        while tb:
            code = tb.tb_frame.f_code
            if code.co_filename == __file__:
                locations.append(f"{code.co_name}:{tb.tb_lineno}")
            tb = tb.tb_next
        sys.exit(f"{Path(__file__).name} failed ({type(exc).__name__}) at {' > '.join(locations)}")
