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
from urllib.parse import unquote_to_bytes, urlsplit

REPO = "leawron/HexScope"
REMOTE = "https://cnb.cool/" + REPO + ".git"
DOWNLOAD = f"https://cnb.cool/{REPO}/-/releases/download"
BASE = "https://api.cnb.cool/" + REPO + "/-/releases"
EXE = "HexScope-Setup-x64.exe"
SUMS = "SHA256SUMS.txt"
FILES = (EXE, "manifest.json", "manifest.sig", SUMS)
SHA = r"[0-9a-f]{40}"
SECRET = "CNB_MIRROR_TOKEN"


class Validation(ValueError):
    """Only static labels, JSON types and HTTP status codes are safe to report."""


def field(row, key, kind, label):
    if type(row) is not dict:
        raise Validation(f"{label} parent type={type(row).__name__}")
    if key not in row:
        raise Validation(f"{label} missing")
    value = row[key]
    if type(value) is not kind:
        raise Validation(f"{label} type={type(value).__name__}")
    return value


def match(row, key, expected, label):
    require(field(row, key, type(expected), label) == expected, label + " conflict")


def release_id(row):
    value = field(row, "id", str, "release.id")
    require(re.fullmatch(r"[A-Za-z0-9_-]+", value), "release.id format")
    return value


def require(ok, reason="mirror validation failed"):
    if not ok:
        raise Validation(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def local(path, tag, commit):
    version(tag)
    require(re.fullmatch(SHA, commit))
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
            require(url.startswith(DOWNLOAD + "/") and isinstance(dest, str)
                    and re.fullmatch(r"https://asset\.cnb\.cool/assets/[A-Za-z0-9._~-]+/[A-Za-z0-9._~-]+", dest)
                    and all(part not in (".", "..") for part in dest.split("/")[-2:]),
                    "unexpected download redirect")
            return request("GET", dest, limit=limit, hops=0)
        if missing_ok and response.status == 404:
            return None
        require(response.status == status or (method == "PUT" and response.status in (201, 204)), f"HTTP {method} status={response.status:d}")
        if method != "GET":
            print(f"HTTP {method} status={response.status:d}", flush=True)
        length = response.getheader("Content-Length")
        body = response.read(limit + 1)
        require(len(body) <= limit, "response too large")
        require(length is None or length.strip() == str(len(body)), "response length mismatch")
        return body
    finally:
        conn.close()


def validate_confirmation(url, rid):
    # Match the raw path before decoding. Never serialize the signed URL again.
    prefix = f"{BASE}/{rid}/asset-upload-confirmation/"
    require(len(url) <= 16384, "confirmation length")
    require(url.startswith(prefix), "confirmation origin or route")
    require("#" not in url, "confirmation fragment")
    require(chr(92) not in url, "confirmation backslash")
    path, sep, query = url[len(prefix):].partition("?")
    parts = path.split("/")
    require(len(parts) == 2, "confirmation segment count")
    require(all(parts), "confirmation empty segment")
    require(not sep or query, "confirmation empty query")
    for label, value in zip(("token", "asset", "query"), (*parts, query)):
        reason = "confirmation " + label
        chars = r"[A-Za-z0-9._~!$&'()*+,;=:@%-]*"
        if label == "query":
            chars = r"[A-Za-z0-9._~!$&'()*+,;=:@%/?-]*"
        require(re.fullmatch(chars, value), reason + " syntax")
        require(not re.search(r"%(?![0-9a-fA-F]{2})", value), reason + " escape")
        # Decode only a validation copy. A decoded percent can itself be data.
        raw = value.encode("ascii")
        while True:
            require(not re.search(rb"[\x00-\x1f\x7f\\]", raw), reason + " control or backslash")
            if label != "query":
                require(not any(piece in (b".", b"..") for piece in raw.split(b"/")),
                        reason + " dot segment")
            decoded = unquote_to_bytes(raw)
            if decoded == raw:
                break
            raw = decoded

def verify(tag, files):
    for name, expected in files.items():
        for delay in (0, 3, 7, 15, 30, 60):
            time.sleep(delay)
            try:
                require(request("GET", f"{DOWNLOAD}/{tag}/{name}",
                                limit=len(expected), hops=1) == expected)
                break
            except (OSError, http.client.HTTPException, ValueError):
                if delay == 60:
                    raise


def version(tag):
    match = re.fullmatch(r"v((?:0|[1-9][0-9]{0,19})(?:\.(?:0|[1-9][0-9]{0,19})){2})"
                         r"(?:-(alpha|beta|rc)\.([1-9][0-9]{0,19})(?:\.([1-9][0-9]{0,19}))?)?", tag)
    require(match, "invalid tag")
    base, channel, number, revision = match.groups()
    stage = {"alpha": 0, "beta": 1, "rc": 2, None: 3}[channel]
    parts = tuple(map(int, base.split("."))) + (stage, int(number or 0), int(revision or 0))
    require(max(parts[:3]) <= 65535 and max(parts[4:]) <= 65534, "version overflow")
    return parts


def plan(refs, tag, commit, ancestor):
    target = "refs/tags/" + tag
    main, rc = "refs/heads/main", "refs/heads/rc"
    requested = version(tag)
    branch = main if requested[3] == 3 else rc
    require(re.fullmatch(SHA, commit) and (main in refs or not refs and branch == main))
    require(refs.get(target, commit) == commit)
    highest = {}
    for ref, oid in refs.items():
        require(re.fullmatch(SHA, oid))
        if ref in (main, rc):
            continue
        require(ref.startswith("refs/tags/"))
        key = version(ref.removeprefix("refs/tags/"))
        channel = main if key[3] == 3 else rc
        require(channel in refs and ancestor(oid, refs[channel]))
        highest[channel] = max(highest.get(channel, ()), (key, oid))
    for channel, (_, tip) in highest.items():
        require(refs[channel] == tip, "branch does not match highest tag")
    require(not refs or main in highest, "missing stable baseline")
    require(rc not in refs or rc in highest)
    if branch == rc:
        stable = highest[main][0]
        require(ancestor(refs[main], commit) if requested > stable else ancestor(commit, refs[main]))
    updates = []
    if branch not in refs:
        updates.append(commit + ":" + branch)
    elif refs[branch] != commit:
        forward = ancestor(refs[branch], commit)
        require(forward or ancestor(commit, refs[branch]))
        if branch in highest:
            require(forward == (requested > highest[branch][0]), "version order conflict")
        if forward:
            updates.append(commit + ":" + branch)
    elif branch in highest:
        require(requested == highest[branch][0], "commit already tagged")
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


def check_hint(hint, label, tag, commit, refs, root, token):
    target = "refs/tags/" + tag
    main = "refs/heads/main"
    require(refs.get(target) == commit, "git.tag conflict")
    if not hint:
        return
    aliases = {tag: target, target: target, "main": main, main: main, "HEAD": main}
    if version(tag)[3] < 3:
        aliases = {tag: target, target: target, "rc": "refs/heads/rc", "refs/heads/rc": "refs/heads/rc"}
    value = hint.lower()
    hex_id = bool(re.fullmatch("[0-9a-fA-F]+", hint))
    prefix = hex_id and commit.startswith(value)
    kind = "hex" if hex_id else "symbol"
    matches = "unchecked"
    if hint in aliases:
        kind = "tag" if aliases[hint] == target else "branch"
        if hint == "HEAD":
            kind = "HEAD"
            lines = git(root, "ls-remote", "--symref", REMOTE, "HEAD",
                        token=token).decode().splitlines()
            require(lines == ["ref: refs/heads/main\tHEAD", commit + "\tHEAD"],
                    label + " conflict kind=HEAD length=4 resolution mismatch")
        if refs.get(aliases[hint]) == commit:
            return
    elif prefix and len(value) == 40:
        return
    elif prefix and 4 <= len(value) < 40:
        # Use only a derived prefix of the verified commit in the full checkout.
        ids = git(root, "rev-parse", "--disambiguate=" + commit[:len(value)]).decode().splitlines()
        matches = len(ids)
        if ids == [commit]:
            return
    raise Validation(f"{label} conflict kind={kind} length={len(hint)} prefix={prefix} "
                     f"candidates={matches} main_matches={refs.get(main) == commit} "
                     f"tag_matches=True known_ref={hint in aliases}")


def parse_response(body, stage):
    require(body, stage + " empty response")
    try:
        return json.loads(body)
    except ValueError:
        raise Validation(stage + " invalid JSON") from None


def write(tag, commit, files, token):
    require(token and re.fullmatch(r"[!-~]+", token))
    candidate = version(tag)[3] < 3
    title = "HexScope " + tag
    body = (f"[GitHub 正式发行说明](https://github.com/LeaWron/HexScope/releases/tag/{tag})\n\n"
            f"[CNB 直接下载安装包]({DOWNLOAD}/{tag}/{EXE})")

    if candidate:
        title += "（预发布测试版）"
        body = "公开测试候选版，可能存在问题。需要稳定版本请使用正式版。\n\n" + body.replace("正式发行", "预发布")

    def get(url):
        return parse_response(request("GET", url, token=token), "release read")

    require(set(files) == set(FILES), "local files conflict")
    remote = {}
    ref = "refs/tags/" + tag

    def identity(row):
        release_id(row)
        match(row, "tag_name", tag, "release.tag_name")
        require(remote.get(ref) == commit, "git.tag conflict")
        # The release schema does not require a commit hint. Never use it
        # in place of the verified lightweight tag, or accept a contrary hint.
        for key in ("tag_commitish", "target_commitish"):
            if key in row:
                hint = field(row, key, str, "release." + key)
                check_hint(hint, "release." + key, tag, commit, remote, Path(directory), token)

        if candidate or "prerelease" in row:
            match(row, "prerelease", candidate, "release.prerelease")
        if "is_latest" in row:
            latest = field(row, "is_latest", bool, "release.is_latest")
            require(not latest or (not candidate and remote.get("refs/heads/main") == commit),
                    "release.is_latest conflict")

    def inspect(row):
        identity(row)
        errors = []
        for key, expected in (("name", title), ("body", body)):
            try:
                match(row, key, expected, "release." + key)
            except Validation as exc:
                errors.append(str(exc))
        require(not errors, ", ".join(errors))
        draft = field(row, "draft", bool, "release.draft")
        seen = set()
        assets = [] if row.get("assets", False) is None else field(row, "assets", list, "release.assets")
        for asset in assets:
            name = field(asset, "name", str, "asset.name")
            require(name in files and name not in seen, "asset.name conflict")
            match(asset, "size", len(files[name]), "asset.size")
            algo = field(asset, "hash_algo", str, "asset.hash_algo").lower()
            checksum = field(asset, "hash_value", str, "asset.hash_value").lower()
            require(algo, "asset.hash_algo empty")
            require(checksum, "asset.hash_value empty")
            require(algo
                    in ("sha256", "sha-256"), f"asset.hash_algo conflict length={len(algo)}")
            require(checksum == digest(files[name]), "asset.hash_value conflict "
                    f"length={len(checksum)} hex={bool(re.fullmatch('[0-9a-f]+', checksum))}")
            seen.add(name)
        require(draft or seen == set(files), "published assets incomplete")
        return seen

    selected = None

    def preflight(refs):
        nonlocal selected
        remote.update(refs)
        ids = set()
        candidate = None
        for page in range(1, 1001):
            rows = get(f"{BASE}?page={page}&page_size=10")
            require(isinstance(rows, list), "release list type=" + type(rows).__name__)
            if not rows:
                break
            for row in rows:
                rid = release_id(row)
                name = field(row, "tag_name", str, "release.tag_name")
                require(rid not in ids, "release.id duplicate")
                require("refs/tags/" + name in refs, "release.tag_name unknown")
                ids.add(rid)
                if name == tag:
                    require(candidate is None, "release.tag_name duplicate")
                    identity(row)
                    candidate = row
        else:
            raise Validation("release pagination limit")
        result = request("GET", BASE + "/tags/" + tag, missing_ok=True, token=token)
        if result is not None:
            row = parse_response(result, "tag lookup")
            inspect(row)
            if candidate is None:
                require(row["draft"] and row["id"] not in ids, "release list conflict")
                candidate = row
            match(candidate, "id", row["id"], "release.id")
            match(candidate, "draft", row["draft"], "release.draft")
        if candidate is None:
            require(tag != "v0.2.7", "known release missing")
            return
        selected = get(BASE + "/" + candidate["id"])
        inspect(selected)
        match(selected, "id", candidate["id"], "release.id")
        match(candidate, "draft", selected["draft"], "release.draft")
        if result is None:
            require(selected["draft"], "published tag missing")
        else:
            require(inspect(row) == inspect(selected), "release.assets conflict")

    with tempfile.TemporaryDirectory() as directory:
        publish_git(Path(directory), tag, commit, token, preflight)
        # publish_git validated the post-push plan. Read actual refs again
        # before using any optional branch hint.
        current = refs_at(Path(directory), token)
        require(current.get(ref) == commit, "git.tag conflict")
        remote.clear()
        remote.update(current)
        if selected is None:
            form = dict(tag_name=tag, target_commitish=commit, name=title, body=body,
                        draft=True, prerelease=candidate, make_latest="false")
            selected = parse_response(request("POST", BASE, 201, form, token), "create")
            match(selected, "draft", True, "release.draft")
        inspect(selected)
        endpoint = BASE + "/" + selected["id"]

        def refresh():
            row = get(endpoint)
            match(row, "id", selected["id"], "release.id")
            match(row, "draft", selected["draft"], "release.draft")
            return inspect(row)

        promote = False
        seen = refresh()
        if selected["draft"]:
            require(tag != "v0.2.7", "protected release draft")
            for name, data in files.items():
                if name in seen:
                    continue
                form = dict(asset_name=name, size=len(data), overwrite=False, ttl=0)
                reply = request("POST", endpoint + "/asset-upload-url", 201, form, token)
                ticket = parse_response(reply, "upload ticket")
                confirm = field(ticket, "verify_url", str, "confirmation")
                field(ticket, "upload_url", str, "upload")
                require(field(ticket, "expires_in_sec", int, "expiry") > 0, "expiry invalid")
                validate_confirmation(confirm, selected["id"])
                try:
                    require(urlsplit(ticket["upload_url"]).hostname != "api.cnb.cool", "API host")
                    request("PUT", ticket["upload_url"], data=data)
                except Validation as exc:
                    raise Validation(f"upload {name} {exc}") from None
                print(f"PUT completed {name}", flush=True)
                try:
                    request("POST", confirm, token=token)
                except Validation as exc:
                    raise Validation(f"confirmation {name} {exc}") from None
                print(f"confirmation accepted {name}", flush=True)
                updated = refresh()
                require(updated == seen | {name}, "draft assets changed after confirmation")
                seen = updated
            require(seen == set(files), "draft assets incomplete")
            remote.clear()
            remote.update(refs_at(Path(directory), token))
            require(refresh() == seen, "draft assets changed")
            require(remote == current, "refs changed during upload")
            promote = (not candidate and current.get("refs/heads/main") == commit
                       and version(tag) == max(version(k.removeprefix("refs/tags/"))
                                               for k in current if k.startswith("refs/tags/")
                                               and version(k.removeprefix("refs/tags/"))[3] == 3))
            request("PATCH", endpoint, data=dict(draft=False, prerelease=candidate,
                    make_latest="true" if promote else "false"), token=token)
        final = get(BASE + "/tags/" + tag)
        match(final, "id", selected["id"], "release.id")
        match(final, "draft", False, "release.draft")
        inspect(final)
        if promote:
            match(final, "is_latest", True, "release.is_latest")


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
        if isinstance(exc, Validation):
            locations.append(str(exc))
        sys.exit(f"{Path(__file__).name} failed ({type(exc).__name__}) at {' > '.join(locations)}")
