"""Pin an already built and tested local binary. No secrets in release directories."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from prepare_checks import verified, digest

ROOT=Path(__file__).resolve().parents[1]

def valid_id(value):
    if not re.fullmatch("[a-f0-9]{12}",value):
        raise ValueError("需要 12 位本地编译版本号")
    return value

def version(binary):
    return valid_id(subprocess.check_output([str(binary),"version"],text=True,
                        timeout=6,env={"PATH":"/usr/bin:/bin"}).strip())

def check(build,root=ROOT):
    folder=root/"state/releases"/valid_id(build)
    binary=folder/"fins"
    if any(p.is_symlink() for p in [folder.parent,folder,binary,folder/"release.json"]):
        raise ValueError("固定版本不能使用符号链接")
    manifest=json.loads((folder/"release.json").read_text())
    if manifest.get("build")!=build or digest(binary)!=manifest.get("digest"):
        raise ValueError("固定版本内容不匹配，未启动")
    if not verified(root/"state/checks"/build,build):
        raise ValueError("缺少同版本的独立回归文件")
    if version(binary)!=build:
        raise ValueError("固定版本号自检不一致")
    return binary

def prepare(root=ROOT):
    source=root/"target/release/fins"
    build=version(source)
    parent=root/"state/releases"
    parent.mkdir(parents=True,exist_ok=True)
    if parent.is_symlink():raise ValueError("不接受链接目录")
    dest=parent/build
    if not verified(root/"state/checks"/build,build):
        raise ValueError(f"请先运行 python3 scripts/prepare_checks.py {build}")
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            stage=Path(tmp)/"staged"
            stage.mkdir(mode=0o700)
            binary=stage/"fins"
            shutil.copy2(source,binary)
            binary.chmod(0o500)
            if version(binary)!=build:raise ValueError("编译版本在复制时发生变化")
            meta=dict(build=build,digest=digest(binary))
            (stage/"release.json").write_text(json.dumps(meta))
            stage.rename(dest)
    check(build,root)
    return build

if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser()
    parser.add_argument("action",choices=("prepare","check"))
    parser.add_argument("build",nargs="?")
    args=parser.parse_args()
    if args.action=="prepare":
        print(prepare())
    else:
        if not args.build:parser.error("check 需要版本号")
        try:check(args.build)
        except (ValueError,OSError,subprocess.SubprocessError) as e:
            raise SystemExit("指定版本或独立回归文件未就绪，无法校验") from e
        print(f"Verified {args.build}")
