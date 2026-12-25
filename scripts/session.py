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
    print(json.dumps(dict(supervisor=supervisor_pid(),feed=service,
          build=build,writer=locked(STATE/"writer.lock"),sampler=locked(STATE/"soak.lock")),
          ensure_ascii=False))


def supervise():
    with PID.open("a+") as pid:
        fcntl.flock(pid,fcntl.LOCK_EX|fcntl.LOCK_NB)
        pid.truncate(0)
        print(os.getpid(),file=pid,flush=True)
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
                for name,cmd in JOBS.items():
                    if name in jobs:
                        code=jobs[name].poll()
                        if code is None:
                            continue
                        del jobs[name]
                        print(int(time.time()),name,"exit",code,flush=True)
                        retry[name]=time.monotonic()+30
                    if name=="soak" and (STATE/"soak.sent").exists():
                        continue
                    if time.monotonic()<retry.get(name,0) or locked(STATE/LOCKS[name]):
                        continue
                    try:
                        jobs[name]=subprocess.Popen(cmd,stdin=subprocess.DEVNULL)
                        print(int(time.time()),name,"started",jobs[name].pid,flush=True)
                    except OSError as exc:
                        print(name,"launch error",exc.errno,flush=True)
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
    action=parser.parse_args().action
    if action=="supervise":
        supervise()
    elif action=="start":
        if not supervisor_pid():
            with (STATE/"session.log").open("ab") as out:
                proc=subprocess.Popen([sys.executable,str(Path(__file__).resolve()),"supervise"],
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
