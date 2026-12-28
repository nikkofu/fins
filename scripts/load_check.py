"""Run the bounded synthetic refresh path without using private inputs."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT=Path(__file__).resolve().parents[1]
CASE="live::load::local_refresh"


def run(rounds,symbols):
    if not 20<=rounds<=2000 or not 1<=symbols<=20:
        raise ValueError("需要 20 至 2000 轮、1 至 20 个标的")
    safe={k:v for k,v in os.environ.items() if k in ("HOME","PATH","TMPDIR","CARGO_HOME","RUSTUP_HOME",
           "LANG","LC_ALL","DEVELOPER_DIR","SDKROOT","MACOSX_DEPLOYMENT_TARGET")}
    build=subprocess.run(["cargo","test","--release","--offline","--locked","--no-run","--message-format=json"],
                    cwd=ROOT,env=safe,capture_output=True,text=True,timeout=480)
    if build.returncode:
        raise SystemExit("独立回放编译失败，请用 cargo test --release --locked --offline --no-run 诊断")
    binaries=[v["executable"] for v in map(json.loads,build.stdout.splitlines())
              if v.get("executable") and v["target"]["name"]=="fins" and v["profile"]["test"]]
    binary,=binaries
    with tempfile.TemporaryDirectory(prefix="fins-load-") as name:
        folder=Path(name).resolve()
        result=subprocess.run([binary,"--ignored","--exact",CASE,"--nocapture"],cwd=folder,
                 env={"PATH":"/usr/bin:/bin","HOME":str(folder),"FINS_LOAD_DIR":str(folder),
                      "FINS_LOAD_ROUNDS":str(rounds),"FINS_LOAD_SYMBOLS":str(symbols)},
                 stdin=subprocess.DEVNULL,capture_output=True,text=True,timeout=600)
        if result.returncode or "1 passed" not in result.stdout:
            raise SystemExit("回放未通过\n"+result.stderr[-600:])
        line,=[v.removeprefix("FINS_LOAD ") for v in result.stdout.splitlines() if v.startswith("FINS_LOAD ")]
        report=json.loads(line)
        if report["rounds"]!=rounds or report["symbols"]!=symbols or report["sampled_peak_kib"]<=0:
            raise SystemExit("回放证据不完整")
        return report


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--rounds",type=int,default=200)
    parser.add_argument("--symbols",type=int,default=20)
    args=parser.parse_args()
    os.umask(0o077)
    print(json.dumps(run(args.rounds,args.symbols),indent=2))
