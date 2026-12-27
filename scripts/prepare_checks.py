"""Prepare offline, immutable regression checks for a locally trusted Fins commit."""
import argparse
import hashlib
import io
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ("check", "tests/desk.py", "web/desk.html")
NAME = "agents::simulation::isolated_scheduler"


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def verified(base, revision):
    try:
        if (not re.fullmatch("[a-f0-9]{12}",revision)
                or any(p.is_symlink() for p in (base.parent,base,base/"web",base/"tests"))
                or any((base/k).is_symlink() or not (base/k).is_file() for k in (*FILES,"checks.json"))):
            return False
        meta = json.loads((base/"checks.json").read_text())
        return (bool(re.fullmatch("[a-f0-9]{40}",meta["commit"]))
                and meta["commit"].startswith(revision)
                and all(digest(base/key)==meta["files"][key] for key in FILES))
    except (OSError, KeyError, ValueError, TypeError, AttributeError):
        return False


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def prepare(revision):
    if revision != "HEAD" and not (12<=len(revision)<=40 and
                                   all(c in "0123456789abcdef" for c in revision)):
        raise SystemExit("Provide HEAD or a local commit ID (12–40 lowercase hex digits)")
    full=git("rev-parse","--verify",revision+"^{commit}").decode().strip()
    subprocess.run(["git","merge-base","--is-ancestor",full,"HEAD"],check=True,cwd=ROOT)
    short=full[:12]
    parent=ROOT/"state/checks"
    if parent.is_symlink():raise SystemExit("回归文件目录不能使用符号链接")
    parent.mkdir(exist_ok=True,parents=True)
    dest=parent/short
    if verified(dest,short) and json.loads((dest/"checks.json").read_text())["commit"]==full:
        print(f"Verified {short}")
        return
    if dest.is_symlink() or dest.exists():
        raise SystemExit(f"Review or move aside the unverified directory {dest} first")
    env={k:v for k,v in os.environ.items() if k in {
        "HOME","PATH","CARGO_HOME","RUSTUP_HOME","TMPDIR","LANG","LC_ALL","SDKROOT",
        "DEVELOPER_DIR","MACOSX_DEPLOYMENT_TARGET"}}
    with tempfile.TemporaryDirectory() as work, tempfile.TemporaryDirectory(dir=parent) as staging:
        source=Path(work)
        archive=git("archive",full,"src","web","tests","Cargo.toml","Cargo.lock",
                    "build.rs","agents.example.toml","fins.example.toml","examples")
        with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
            tar.extractall(source,filter="data")
        result=subprocess.run(["cargo","test","--locked","--offline","--no-run","--message-format=json"],
                              cwd=source,env=env,stdout=subprocess.PIPE,check=True,timeout=300)
        executables=[row["executable"] for row in map(json.loads,result.stdout.splitlines())
                     if row.get("executable") and row["profile"]["test"] and row["target"]["name"]=="fins"]
        binary,=executables
        stage=Path(staging)/"ready"
        for key in FILES:
            (stage/key).parent.mkdir(parents=True,exist_ok=True)
            shutil.copy2(binary if key=="check" else source/key,stage/key)
        run=subprocess.run([str(stage/"check"),"--exact",NAME],cwd=stage,env=env,
                           timeout=45,check=True,capture_output=True)
        if b"1 passed" not in run.stdout:
            raise SystemExit("Missing isolated scheduler test")
        manifest=dict(commit=full,files={key:digest(stage/key) for key in FILES})
        (stage/"checks.json").write_text(json.dumps(manifest,indent=2))
        stage.rename(dest)
        print(f"Prepared {short}")


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser()
    parser.add_argument("revision",nargs="?",default="HEAD")
    prepare(parser.parse_args().revision)
