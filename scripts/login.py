"""Opt-in macOS LaunchAgent. It never serializes credentials."""
import argparse
import os
from pathlib import Path
import plistlib
import shutil
import socket
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument("action", choices=("check","install","status","remove"))
action = parser.parse_args().action
root = Path(__file__).resolve().parents[1]
label = "io.github.nikkofu.fins"
path = Path.home()/"Library"/"LaunchAgents"/(label+".plist")
domain = f"gui/{os.getuid()}"
target = domain+"/"+label
os.umask(0o077)
bins = [str(Path(exe).parent) for name in ("codex","agy","opencode","node") if (exe:=shutil.which(name))]
job = dict(Label=label, ProgramArguments=[str(root/"start.sh"),"live"],
    WorkingDirectory=str(root), RunAtLoad=True, KeepAlive={"SuccessfulExit":False},
    ThrottleInterval=60, EnvironmentVariables={"FINS_HEADLESS":"1",
        "PATH":":".join(dict.fromkeys(bins+["/usr/local/bin","/opt/homebrew/bin","/usr/bin","/bin","/usr/sbin","/sbin"]))},
    StandardOutPath="/dev/null", StandardErrorPath=str(root/"state"/"login.log"))
def run(*args,check=True):
    return subprocess.run(["/bin/launchctl",*args],check=check,capture_output=True,text=True)
if action=="check":
    assert plistlib.loads(plistlib.dumps(job))==job
    for item in ("start.sh","target/release/fins"):
        if not os.access(root/item,os.X_OK):raise SystemExit("缺少可执行文件 "+item)
    print("启动配置校验通过，未安装")
elif action=="status":
    result=run("print",target,check=False)
    if result.returncode:print("当前没有加载此登录任务")
    else:
        for line in result.stdout.splitlines():
            if line.strip().startswith(("state =","pid =","last exit code =")):print(line.strip())
elif action=="install":
    if path.exists():raise SystemExit("已有配置，请先检查 status")
    with socket.socket() as sock:
        if sock.connect_ex(("127.0.0.1",17861))==0:raise SystemExit("请先停止前台服务再安装")
    path.parent.mkdir(parents=True,exist_ok=True)
    (root/"state").mkdir(exist_ok=True)
    with path.open("xb") as f:plistlib.dump(job,f)
    result=run("bootstrap",domain,str(path),check=False)
    if result.returncode:
        path.unlink()
        raise SystemExit(result.stderr)
    print("已启用登录启动")
else:
    if not path.exists():raise SystemExit("未安装")
    if plistlib.loads(path.read_bytes()).get("ProgramArguments")!=job["ProgramArguments"]:
        raise SystemExit("该配置属于另一工作目录，请核对")
    if run("print",target,check=False).returncode==0:run("bootout",target)
    path.unlink()
    print("已移除登录启动")
