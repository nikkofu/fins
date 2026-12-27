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
import tempfile
import http.client
import release

ROOT = Path(__file__).resolve().parents[1]
STATE = ROOT/"state"
PID = STATE/"session.pid"
JOBS = {"live": ["./start.sh","live"],
        "soak": [sys.executable,"scripts/soak.py"]}
LOCKS = {"live":"writer.lock","soak":"soak.lock"}
RESTART_DELAY = 30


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
    conn=http.client.HTTPConnection("127.0.0.1",17861,timeout=3)
    try:
        conn.request("GET","/feed",headers={"X-Fins":"desk","Connection":"close"})
        with conn.getresponse() as response:
            length=int(response.getheader("Content-Length","0"))
            if response.status!=200 or not 0<length<=4_194_304:
                raise ValueError("unexpected response")
            raw=response.read(length)
        if len(raw)!=length:raise ValueError("truncated response")
        feed=json.loads(raw)
        if not isinstance(feed,dict):raise ValueError("invalid feed")
        service=feed.get("status","unknown")
        build=feed.get("build","unverified")
    except (OSError,http.client.HTTPException,TypeError,ValueError,RecursionError):
        service="unreachable"
        build=None
    finally:
        conn.close()
    config=active()
    print(json.dumps(dict(supervisor=supervisor_pid(),feed=service,
          pin=config.get("pin"),window=config.get("window"),
          service_only=config.get("service_only"),sync=config.get("sync"),build=build,writer=locked(STATE/"writer.lock"),sampler=locked(STATE/"soak.lock")),
          ensure_ascii=False))


def sampling(pin=None,window=None,ac=False,sync=False):
    args=list(JOBS["soak"])
    if window:
        args.extend(["--window",window,"--expect",pin])
        if ac:args.append("--ac-only")
    if sync:args.append("--sync")
    # A legacy .sent marker may only mean the local sampler reached its end.
    prefix=window or "soak"
    return args,STATE/f"{prefix}.{'published' if sync else 'complete'}"


def write_session_info(pin,window,ac,sync,service_only):
    path=STATE/"session-info.json"
    info=dict(pin=pin,window=window,sync=sync,service_only=service_only,ac_only=ac)
    # Keep the last named window discoverable across service-only restarts.
    if not window:
        try:
            if path.is_file() and not path.is_symlink() and path.stat().st_size<=65536:
                previous=json.loads(path.read_text())
                key="window" if previous.get("window") else "last_window"
                old=previous.get(key)
                if isinstance(old,str) and old.isascii() and old.isalnum() and len(old)<=30:
                    info["last_window"]=old
        except (OSError,ValueError,TypeError,AttributeError):pass
    with tempfile.NamedTemporaryFile(dir=STATE,mode="w",delete=False) as out:
        json.dump(info,out)
    os.replace(out.name,path)


def supervise(pin=None,window=None,ac=False,sync=False,service_only=False):
    if service_only and (window is not None or ac or sync):
        raise ValueError("仅服务模式不能启动采样、同步或防睡眠")
    with PID.open("a+") as pid:
        fcntl.flock(pid,fcntl.LOCK_EX|fcntl.LOCK_NB)
        pid.truncate(0)
        print(os.getpid(),file=pid,flush=True)
        write_session_info(pin,window,ac,sync,service_only)
        tasks={"live":JOBS["live"]}
        completed=None
        if not service_only:
            tasks["soak"],completed=sampling(pin,window,ac,sync)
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
                        retry[name]=time.monotonic()+RESTART_DELAY
                    if name=="soak" and completed is not None and completed.exists():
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
                            for name_of_key in ("FUYAO_API_KEY","TUSHARE_TOKEN","FINS_TEST_CHILD"):
                                child_env.pop(name_of_key,None)
                            if not sync:
                                for name_of_key in ("GH_TOKEN","GITHUB_TOKEN"):
                                    child_env.pop(name_of_key,None)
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
    parser.add_argument("--service-only",action="store_true",help="仅托管行情服务，不运行采样及报告发布")
    parser.add_argument("--sync",action="store_true",help="将采样汇总发布至公开仓库 nikkofu/fins 的 #10 和 #7")
    args=parser.parse_args()
    action=args.action
    if action in ("stop","status") and (args.service_only or args.sync or args.ac_only or args.pin or args.window is not None):
        parser.error("查看与停止已有会话不接受启动选项")
    if args.service_only and (args.window is not None or args.sync or args.ac_only):
        parser.error("--service-only 不与 --window、--sync 或 --ac-only 同用")
    if args.ac_only and not args.window:parser.error("--ac-only 仅用于指定的新窗口")
    if args.window is not None and (args.window.lower()=="soak" or not args.pin or not args.window.isascii() or not args.window.isalnum() or len(args.window)>30):
        parser.error("命名窗口需要 --pin 与简短字母数字 ID，保留名 soak 不可用")
    if action=="start" and supervisor_pid():
        current=active()
        if ((args.pin and args.pin!=current.get("pin")) or (args.window and args.window!=current.get("window"))
                or (args.service_only and not current.get("service_only"))
                or (args.sync and not current.get("sync")) or (args.ac_only and not current.get("ac_only"))):
            raise SystemExit("已有托管会话，不会覆盖运行中的进程")
        status()
        return
    if args.pin and action in ("start","supervise"):
        try:release.check(args.pin)
        except (ValueError,OSError,subprocess.SubprocessError) as e:
            raise SystemExit("无法校验指定构建，请检查已准备的版本和回归文件") from e
    if action=="start" and not supervisor_pid() and (args.pin or args.service_only) and (locked(STATE/"writer.lock") or locked(STATE/"soak.lock")):
        raise SystemExit("已有独立采集或采样进程，未启动固定版本")
    if action=="supervise":
        supervise(args.pin,args.window,args.ac_only,args.sync,args.service_only)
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
