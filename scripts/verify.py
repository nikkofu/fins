"""Check the Fins working tree using isolated configs, synthetic data and offline Cargo."""
import csv
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = Path(__file__).resolve().parents[1]
INCLUDE = ("src", "web", "examples", "scripts", "tests", "Cargo.toml", "Cargo.lock",
           "build.rs", "agents.example.toml", "fins.example.toml", "start.sh", "Fins.command")
SAFE_ENV = ("PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "CARGO_HOME", "RUSTUP_HOME",
            "SDKROOT", "DEVELOPER_DIR", "MACOSX_DEPLOYMENT_TARGET", "CHROME")


def copy_tree(work):
    # Copy only the files Git knows about; never recursively copy the working directory.
    files = subprocess.check_output(["git", "ls-files", "-z", "--", *INCLUDE], cwd=ROOT)
    for raw in files.split(b"\0"):
        if not raw:
            continue
        name = Path(os.fsdecode(raw))
        source = ROOT / name
        if name.is_absolute() or ".." in name.parts or source.resolve()!=source or not source.is_file():
            raise SystemExit(f"非普通源文件 {name}")
        target = work / name
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copy2(source, target)
    for prefix in ("fins", "agents"):
        shutil.copy2(work / f"{prefix}.example.toml", work / f"{prefix}.toml")
    cfg = tomllib.loads((work / "fins.toml").read_text())
    symbols = cfg["symbols"]
    state = work / "state"
    state.mkdir(mode=0o700)
    for template, name in [("flows", "supplement-flows"), ("flow_levels", "supplement-flow-levels")]:
        with (state / f"{name}.csv").open("w", newline="") as out:
            out.write((work / "examples" / f"{template}.csv").read_text().rstrip()+"\n")
            writer = csv.writer(out)
            for i,s in enumerate(symbols):
                header = ["fixture", s, "2024-06-07"]
                if template=="flows":
                    writer.writerow(header+[i-1])
                else:
                    for key in ("super_large", "large", "medium", "small"):
                        writer.writerow(header+[key, 2+i, 3, i-1])


def run():
    if sys.version_info < (3, 12):
        raise SystemExit("验收使用 Python 3.12 或更高版本")
    env = {k:os.environ[k] for k in SAFE_ENV if k in os.environ}
    env.update(CARGO_NET_OFFLINE="true", FINS_HEADLESS="1", FINS_CHECK_BROWSER="1")
    os.umask(0o077)
    steps = [
        ("Rust 格式", ["cargo", "fmt", "--check"]),
        ("Rust 静态检查", ["cargo", "clippy", "--offline", "--locked", "--all-targets", "--", "-D", "warnings"]),
        ("Rust + 本机浏览器端到端", ["cargo","test","--offline","--locked","--quiet"]),
        ("独立 Release 构建", ["cargo","build","--offline","--locked","--release"]),
        ("采样、覆盖、发布、数据源", [sys.executable,"-m","unittest","discover","-s","tests","-p","*_test.py"]),
        ("历史实验重放", [sys.executable,"tests/validation.py"]),
        ("终端", [sys.executable,"tests/tui.py"]),
        ("交互图表", [sys.executable,"tests/desk.py"]),
        ("净额 CSV", [sys.executable,"tests/flow_import.py"]),
        ("分档 CSV", [sys.executable,"tests/levels_import.py"]),
        ("主动买卖金额", [sys.executable,"tests/moneyflow.py"]),
    ]
    with tempfile.TemporaryDirectory(prefix="fins-offline-") as tmp:
        work=Path(tmp)
        copy_tree(work)
        env["GIT_CEILING_DIRECTORIES"]=str(work.parent)
        for index,(name,command) in enumerate(steps,1):
            print(f"[{index}/{len(steps)}] {name}",flush=True)
            started=time.monotonic()
            try:
                result=subprocess.run(command,cwd=work,env=env,capture_output=True,text=True,
                                      stdin=subprocess.DEVNULL,timeout=480)
            except subprocess.TimeoutExpired as e:
                raise SystemExit(f"{name} 超时") from e
            if result.returncode:
                print(result.stderr[-3500:],file=sys.stderr)
                print(result.stdout[-3500:],file=sys.stderr)
                raise SystemExit(f"未通过 {name}")
            print(f"  完成 {time.monotonic()-started:.1f}s",flush=True)
    print("离线回归完成。真实接口授权、长测覆盖及发布结论请另行核验。")


if __name__=="__main__":
    run()
