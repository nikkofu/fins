"""Manage an opt-in user session without a login item or a copied credential."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
import urllib.request
import release

ROOT = Path(__file__).resolve().parents[1]
STATE = ROOT/"state"
PID = STATE/"session.pid"
JOBS = {"live": ["./start.sh","live"],
        "soak": [sys.executable,"scripts/soak.py","--sync"]}
LOCKS = {"live":"writer.lock","soak":"soak.lock"}


def locked(path):
    with path.open("a") as f:
        try:
            fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB)
            return False
        except BlockingIOError:
            return True


def supervisor_pid():
    if not PID.exists() or not locked(PID):
        return None
    try:
        pid=int(PID.read_text())
        cmd=subprocess.run(["/bin/ps","-p",str(pid),"-o","command="],
                           capture_output=True,text=True,check=True).stdout
        return pid if str(Path(__file__).resolve())+" supervise" in cmd else None
    except (ValueError,subprocess.CalledProcessError):
        return None


def active():
    if not supervisor_pid():return {}
    try:return json.loads((STATE/"session-info.json").read_text())
    except (ValueError,OSError):return {}


def status():
    try:
        req=urllib.request.Request("http://127.0.0.1:17861/feed",headers={"X-Fins":"desk"})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req,timeout=3) as resp:
            feed=json.load(resp)
        service=feed.get("status","unknown")
        build=feed.get("build","unverified")
    except (OSError,ValueError):
        service="unreachable"
        build=None
    config=active()
    print(json.dumps(dict(supervisor=supervisor_pid(),feed=service,
          pin=config.get("pin"),window=config.get("window"),
          build=build,writer=locked(STATE/"writer.lock"),sampler=locked(STATE/"soak.lock")),
          ensure_ascii=False))


def supervise(pin=None,window=None,ac=False):
    with PID.open("a+") as pid:
        fcntl.flock(pid,fcntl.LOCK_EX|fcntl.LOCK_NB)
        pid.truncate(0)
        print(os.getpid(),file=pid,flush=True)
        info={"pin":pin,"window":window}
        (STATE/"session-info.json").write_text(json.dumps(info))
        tasks=dict(JOBS)
        completed=STATE/"soak.sent"
        if window:
            tasks["soak"]=[*tasks["soak"],"--window",window,"--expect",pin]
            if ac:tasks["soak"].append("--ac-only")
            completed=STATE/f"{window}.sent"
        running=True
        def stop(*_):
            nonlocal running
            running=False
        signal.signal(signal.SIGTERM,stop)
        signal.signal(signal.SIGINT,stop)
        jobs={}
        retry={}
        try:
            while running:
                for name,cmd in tasks.items():
                    if name in jobs:
                        code=jobs[name].poll()
                        if code is None:
                            continue
                        del jobs[name]
                        print(int(time.time()),name,"exit",code,flush=True)
                        retry[name]=time.monotonic()+30
                    if name=="soak" and completed.exists():
                        continue
                    if time.monotonic()<retry.get(name,0) or locked(STATE/LOCKS[name]):
                        continue
                    try:
                        child_env=os.environ.copy()
                        child_env.pop("FINS_SESSION_BUILD",None)
                        if name=="live" and pin:
                            release.check(pin)
                            child_env["FINS_SESSION_BUILD"]=pin
                        if name=="soak":
                            child_env.pop("FUYAO_API_KEY",None)
                        jobs[name]=subprocess.Popen(cmd,stdin=subprocess.DEVNULL,env=child_env)
                        print(int(time.time()),name,"started",jobs[name].pid,flush=True)
                    except (OSError,ValueError,subprocess.SubprocessError) as exc:
                        print(name,"launch error",type(exc).__name__,flush=True)
                        retry[name]=time.monotonic()+60
                time.sleep(1)
        finally:
            for job in jobs.values():
                if job.poll() is None:
                    job.terminate()
            for job in jobs.values():
                try:job.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    job.kill()
                    job.wait()


def main():
    os.chdir(ROOT)
    os.umask(0o077)
    STATE.mkdir(exist_ok=True)
    parser=argparse.ArgumentParser()
    parser.add_argument("action",choices=["start","status","stop","supervise"])
    parser.add_argument("--pin")
    parser.add_argument("--window")
    parser.add_argument("--ac-only",action="store_true")
    args=parser.parse_args()
    action=args.action
    if args.ac_only and not args.window:parser.error("--ac-only 仅用于指定的新窗口")
    if args.window and (not args.pin or not args.window.isascii() or not args.window.isalnum() or len(args.window)>30):
        parser.error("命名窗口需要 --pin 与简短字母数字 ID")
    if action=="start" and supervisor_pid() and args.pin and (args.pin!=active().get("pin") or args.window!=active().get("window")):
        raise SystemExit("已有托管会话，不会覆盖运行中的进程")
    if args.pin and action in ("start","supervise"):
        try:release.check(args.pin)
        except (ValueError,OSError,subprocess.SubprocessError) as e:
            raise SystemExit("无法校验指定构建，请检查已准备的版本和回归文件") from e
    if action=="start" and not supervisor_pid() and args.pin and (locked(STATE/"writer.lock") or locked(STATE/"soak.lock")):
        raise SystemExit("已有独立采集或采样进程，未启动固定版本")
    if action=="supervise":
        supervise(args.pin,args.window,args.ac_only)
    elif action=="start":
        if not supervisor_pid():
            with (STATE/"session.log").open("ab") as out:
                proc=subprocess.Popen([sys.executable,str(Path(__file__).resolve()),"supervise",*sys.argv[2:]],
                    stdin=subprocess.DEVNULL,stdout=out,stderr=out,start_new_session=True,
                    env=dict(os.environ,FINS_HEADLESS="1"))
                for _ in range(50):
                    if supervisor_pid()==proc.pid:break
                    if proc.poll() is not None:raise SystemExit("启动失败，请检查 state/session.log")
                    time.sleep(.1)
                else:raise SystemExit("后台进程未就绪")
        status()
    elif action=="stop":
        pid=supervisor_pid()
        if pid:
            os.kill(pid,signal.SIGTERM)
            for _ in range(80):
                if not supervisor_pid():break
                time.sleep(.1)
        status()
    else:
        status()


if __name__=="__main__":
    main()
