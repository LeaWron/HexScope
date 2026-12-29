"""Prepare only public, signed GitHub release bytes. No credentials needed."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import urllib.parse
import urllib.request

REPO = "LeaWron/HexScope"
API = f"https://api.github.com/repos/{REPO}"
KEY = "tools/installer/release/public-key.hex"
EXE = "HexScope-Setup-x64.exe"
LIMIT = {EXE: 256 << 20, "manifest.json": 4096, "manifest.sig": 64, "SHA256SUMS.txt": 1024}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


class AssetRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        url = urllib.parse.urlsplit(newurl)
        require(req.host == "github.com" and url.scheme == "https"
                and url.netloc == "release-assets.githubusercontent.com"
                and url.path.startswith("/github-production-release-asset/1510948945/"),
                "unexpected redirect")
        return urllib.request.Request(newurl)


def fetch(url, limit):
    with urllib.request.build_opener(AssetRedirect()).open(url, timeout=30) as response:
        require(response.status == 200, "HTTP status")
        data = response.read(limit + 1)
        require(0 < len(data) <= limit, "download size")
        return data


def git(*args):
    return subprocess.check_output(["git", *args], stderr=subprocess.DEVNULL,
                                   timeout=60).decode().strip()


def version(tag):
    match = re.fullmatch(r"v((?:0|[1-9][0-9]{0,19})(?:\.(?:0|[1-9][0-9]{0,19})){2})"
                         r"(?:-(alpha|beta|rc)\.([1-9][0-9]{0,19})(?:\.([1-9][0-9]{0,19}))?)?", tag)
    require(match, "invalid tag")
    base, channel, number, revision = match.groups()
    stage = {"alpha": 0, "beta": 1, "rc": 2, None: 3}[channel]
    parts = tuple(map(int, base.split("."))) + (stage, int(number or 0), int(revision or 0))
    require(max(parts[:3]) <= 65535 and max(parts[4:]) <= 65534, "version overflow")
    return parts


def source(tag):
    version(tag)
    require(git("symbolic-ref", "HEAD") == "refs/heads/main"
            and git("rev-parse", "HEAD") == git("rev-parse", "refs/remotes/origin/main")
            and git("rev-parse", "--is-shallow-repository") == "false", "expected full main")
    sha = git("rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}")
    require(re.fullmatch("[0-9a-f]{40}", sha), "commit")
    git("merge-base", "--is-ancestor", sha, "HEAD")
    app = tomllib.loads(git("show", sha + ":crates/app/Cargo.toml"))
    require(app["package"]["version"] == tag[1:], "source version mismatch")
    event = os.environ["GITHUB_EVENT_NAME"]
    ref = os.environ["GITHUB_REF"]
    if event == "release":
        require(ref == "refs/tags/" + tag and os.environ["GITHUB_SHA"] == sha, "event mismatch")
    else:
        require(event == "workflow_dispatch" and ref == "refs/heads/main", "dispatch ref")
    return sha


def download(tag, folder):
    candidate = version(tag)[3] < 3
    release = json.loads(fetch(f"{API}/releases/tags/{tag}", 2 << 20))
    require(release["tag_name"] == tag and release["draft"] is False
            and release["prerelease"] is candidate and release["published_at"]
            and type(release["id"]) is int and release["id"] > 0, "unpublished release")
    if os.environ["GITHUB_EVENT_NAME"] == "release":
        require(os.environ["EVENT_PRERELEASE"] == json.dumps(candidate), "event prerelease")
        require(str(release["id"]) == os.environ["RELEASE_ID"], "release ID")
    assets = release["assets"]
    require(len(assets) == 4 and {a["name"] for a in assets} == LIMIT.keys(), "asset list")
    for asset in assets:
        name = asset["name"]
        url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
        size = asset["size"]
        require(asset["state"] == "uploaded" and asset["browser_download_url"] == url
                and type(size) is int and 0 < size <= LIMIT[name], "asset metadata")
        data = fetch(url, size)
        require(len(data) == size and asset["digest"] == "sha256:" + hashlib.sha256(data).hexdigest(),
                "GitHub digest or length")
        (folder / name).write_bytes(data)


def verify(tag, folder):
    require({p.name for p in folder.iterdir()} == LIMIT.keys(), "unexpected files")
    key = git("show", "HEAD:" + KEY)
    require(re.fullmatch("[0-9a-f]{64}", key), "public key")
    with tempfile.TemporaryDirectory() as tmp:
        der = Path(tmp) / "public.der"
        der.write_bytes(bytes.fromhex("302a300506032b6570032100" + key))
        subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform",
                        "DER", "-inkey", der, "-in", folder / "manifest.json",
                        "-sigfile", folder / "manifest.sig"], check=True, timeout=10,
                       capture_output=True)
    raw = (folder / "manifest.json").read_bytes()
    seq = json.loads(raw)["sequence"]
    require(type(seq) is int and 1000000 < seq < 2**64 and seq % 1000000, "sequence")
    hashes = {}
    for name in (EXE, "manifest.json", "manifest.sig"):
        with (folder / name).open("rb") as stream:
            hashes[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    expected = dict(schema=1, product="lolhelper", target="windows-x86_64", version=tag[1:],
                    sequence=seq, size=(folder / EXE).stat().st_size, sha256=hashes[EXE])
    require(raw == json.dumps(expected, separators=(",", ":")).encode(), "manifest contract")
    sums = "".join(f"{digest}  {name}\n" for name, digest in hashes.items())
    require((folder / "SHA256SUMS.txt").read_bytes() == sums.encode(), "checksums")
    print(f"{tag} sequence={seq} sha256={hashes[EXE]}")


def main():
    tag = os.environ["REQUEST_TAG"]
    sha = source(tag)
    folder = Path(os.environ["RUNNER_TEMP"]) / "hexscope-assets"
    folder.mkdir(mode=0o700)
    download(tag, folder)
    verify(tag, folder)
    with open(os.environ["GITHUB_ENV"], "a", encoding="ascii") as out:
        out.write(f"VERIFIED_TAG={tag}\nVERIFIED_SHA={sha}\n")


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
