"""24-hour local sampler. No provider calls. Optional aggregate Issue #10 report."""
from prepare_checks import verified
from coverage_report import report, points, DAY, valid_build, isolated_start
import argparse
import fcntl
import math
import contextlib
import signal
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import http.client

os.chdir(Path(__file__).resolve().parents[1])
os.umask(0o077)
os.environ.pop("FUYAO_API_KEY", None)
root = Path("state")
root.mkdir(exist_ok=True)
log = root / "soak.jsonl"
def probe():
    # A plain loopback connection avoids proxy discovery, redirects and SSL context allocation.
    conn=http.client.HTTPConnection("127.0.0.1",17861,timeout=5)
    try:
        conn.request("GET","/feed",headers={"X-Fins":"desk","Connection":"close"})
        with conn.getresponse() as response:
            length=int(response.getheader("Content-Length","0"))
            if response.status!=200 or not 0<length<=4_194_304:
                return {"online":False}
            raw=response.read(length)
            if len(raw)!=length:
                return {"online":False}
        data=json.loads(raw)
        if not isinstance(data,dict) or not valid_build(data.get("build")):
            return {"online":False}
        due=data.get("due")
        if not isinstance(data.get("status"),str) or type(due) is not int:
            return {"online":False}
        return dict(online=True,build=data["build"],ready=data["status"]=="已同步",
                    bytes=length,late=time.time()*1000>due+120000)
    except (OSError,http.client.HTTPException,ValueError,TypeError,RecursionError):
        return {"online":False}
    finally:
        conn.close()


def sampler_memory():
    try:
        return int(subprocess.check_output(["/bin/ps","-o","rss=","-p",str(os.getpid())],
                                           timeout=3,stderr=subprocess.DEVNULL))
    except (OSError,ValueError,subprocess.SubprocessError):
        return None


def fixture(point):
    build=point.get("build")
    if not valid_build(build):
        return None
    base=root/"checks"/build
    return base.resolve() if len(build)==12 and verified(base,build) else None


def check_env():
    return {k:v for k,v in os.environ.items() if k in
            ("PATH","HOME","TMPDIR","LANG","LC_ALL","CHROME","USER","LOGNAME","SHELL")}


def benchmark(base):
    p=subprocess.Popen([sys.executable,"tests/desk.py"],cwd=base,env=check_env(),stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    peak=0
    while p.poll() is None:
        # Count only the isolated test's descendants, not personal browser windows.
        processes=subprocess.check_output(["/bin/ps","-axo","pid=,ppid=,rss="],text=True)
        table=[list(map(int,x.split())) for x in processes.splitlines() if len(x.split())==3]
        ids={p.pid}
        while True:
            old=len(ids)
            ids.update(pid for pid,parent,_ in table if parent in ids)
            if len(ids)==old:break
        peak=max(peak,sum(rss for pid,_,rss in table if pid in ids and pid!=p.pid))
        time.sleep(.15)
    return dict(browser_ok=p.returncode==0,browser_kib=peak or None)

def mock_cli(base):
    try:
        run=subprocess.run([str(base/"check"),"--exact","agents::simulation::isolated_scheduler"],
                           cwd=base,env=check_env(),
                           capture_output=True,timeout=45)
        return run.returncode==0 and b"1 passed" in run.stdout
    except (OSError,subprocess.TimeoutExpired):
        return False


def publish(issue,body,start):
    key=f"fins-soak-{int(start)}-{issue}"
    marker=root/(key+".sent")
    if marker.exists():return
    tag=f"<!-- {key} -->"
    repo="nikkofu/fins"
    for delay in (0,10,60,300):
        time.sleep(delay)
        try:
            # Also check the remote marker in case a previous POST lost its response.
            existing=subprocess.run(["gh","api",f"repos/{repo}/issues/{issue}/comments",
                "--paginate","--jq",'.[]|select(.body|contains("'+tag+'"))|.id'],
                capture_output=True,timeout=40,check=True)
            if not existing.stdout.strip():
                subprocess.run(["gh","issue","comment",str(issue),"--repo",repo,"--body",body+"\n"+tag],
                               timeout=40,check=True)
            marker.touch()
            return
        except (subprocess.SubprocessError,OSError):
            continue
    raise RuntimeError(f"请恢复 gh 后以相同窗口参数加 --sync 补发 #{issue}")


release_log=root/"release-soak.jsonl"


def finish(path,label,sync):
    result=report(path)
    print(label,result,flush=True)
    if not sync or result.get("duration_s",0)<DAY:
        return
    start=points(path)[0][0]["at"]
    tag=f"{label} · 本机 24 小时采样"
    body=tag+"。仅同步聚合指标，缺口与异常保留。\n\n```json\n"+json.dumps(result,indent=2)+"\n```"
    publish(10,body,start)
    publish(7,tag+"已结束，完整报告见 #10。"
            f"覆盖 {result['minutes']}/1440 分钟，最大间隔 {result['max_gap_s']} 秒，"
            f"离线 {result['offline']} 次，浏览器通过 {result['browser_hours']} 个小时，"
            f"模拟调度通过 {result['mock_hours']} 个小时。"
            f"核验状态 {result['verdict']}。",start)


def record(path,point):
    with path.open("a") as f:
        print(json.dumps(point),file=f)


def can_start(point):
    return (point.get("online") and point.get("ready") and not point.get("late")
            and valid_build(point.get("build")))


def sample(*, recovery=False):
    original,_=points(log)
    release,_=points(release_log)
    # During an upgrade, retain the original series and independently assess the first
    # versioned service. Never move either start forward to erase a failed probe.
    windows={log:original}
    if release or (original and not valid_build(original[0].get("build"))):
        windows[release_log]=release
    recovery_index=isolated_start(release) if recovery else None
    while True:
        pending={path:rows for path,rows in windows.items() if not rows or rows[-1]["at"]-rows[0]["at"]<DAY}
        if recovery_index is not None and release[-1]["at"]-release[recovery_index]["at"]<DAY:
            pending[release_log]=release
        if not pending or (log not in pending and release_log in pending and not pending[release_log]):
            return windows
        point=dict(at=time.time(),**probe())
        active={path:rows for path,rows in pending.items()
                if path==log or rows or can_start(point)}
        if recovery and recovery_index is None:
            recovery_index=isolated_start(release)
        def needed(key):
            for rows in active.values():
                if not rows:
                    return True
                hour=int((point["at"]-rows[0]["at"])//3600)
                if hour>=24:continue
                # One retry within the hour; retain the first failure for audit.
                attempts=[r for r in reversed(rows) if key in r and
                          int((r["at"]-rows[0]["at"])//3600)==hour]
                if not attempts or (len(attempts)==1 and not attempts[0][key]
                                    and point["at"]-attempts[0]["at"]>=120):
                    return True
            if recovery_index is not None and release_log in active:
                anchor=release[recovery_index]["at"]//60*60
                hour=int((point["at"]-anchor)//3600)
                if hour<24 and not any(key in r and (r["at"]-anchor)//3600==hour
                                       for r in reversed(release[recovery_index:])):
                    return True
            return False
        browser_due=needed("browser_ok")
        cli_due=needed("mock_ok")
        base=fixture(point) if browser_due or cli_due else None
        if browser_due or cli_due:
            point["check_build"]=point.get("build") if base else None
        if browser_due and not base:
            point.update(browser_ok=False)
        elif browser_due:
            try:point.update(benchmark(base))
            except (OSError,subprocess.SubprocessError):point["browser_ok"]=False
        if cli_due:
            point["mock_ok"]=mock_cli(base) if base else False
        for path,rows in active.items():
            record(path,point)
            rows.append(point)
        if all(rows and rows[-1]["at"]-rows[0]["at"]>=DAY for rows in pending.values()):
            if recovery_index is None or release[-1]["at"]-release[recovery_index]["at"]>=DAY:
                continue
        # Sample inside the minute, not exactly at the boundary. Preserve real
        # gaps after suspend and avoid compounding scheduler jitter every hour.
        anchor=(release or original)[0]["at"]
        tick=max(1,int((point["at"]-anchor)//60)+1)
        wait=anchor+tick*60+2-time.time()
        time.sleep(max(1,min(62,wait)))


def power_source():
    try:
        info=subprocess.check_output(["/usr/bin/pmset","-g","batt"],timeout=4,text=True)
        return "ac" if "'AC Power'" in info else "battery" if "'Battery Power'" in info else None
    except (OSError,subprocess.SubprocessError):
        return None


@contextlib.contextmanager
def ac_assertion(enabled,until):
    """Only -s has an OS-enforced AC constraint. Never request display wake."""
    seconds=math.ceil(until-time.time())
    guard=None
    if enabled and seconds>0:
        guard=subprocess.Popen(["/usr/bin/caffeinate","-s","-w",str(os.getpid()),"-t",str(seconds)],
                               stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL)
    try:
        yield guard
    finally:
        if guard is not None:
            if guard.poll() is None:guard.terminate()
            guard.wait(timeout=5)


def named_window(path,expected,ac):
    if not valid_build(expected) or not verified(root/"checks"/expected,expected):
        raise ValueError("缺少指定构建回归文件")
    existing,bad=points(path)
    if bad or (existing and existing[0].get("expected")!=expected):
        raise ValueError("窗口已绑定其他版本或记录损坏")
    if existing and existing[-1]["at"]>=existing[0]["at"]+DAY:return
    if not existing:
        for _ in range(60):
            current=probe()
            if can_start(current) and current.get("build")==expected:break
            time.sleep(2)
        else:raise RuntimeError("等待指定版本就绪超时")
    start=existing[0]["at"] if existing else time.time()
    deadline=start+DAY
    with ac_assertion(ac,deadline) as guard:
        while True:
            now=time.time()
            point=dict(at=now,expected=expected,**probe())
            point["sampler_pid"]=os.getpid()
            point["sampler_kib"]=sampler_memory()
            point["power"]=power_source()
            point["ac_guard"]=guard is not None and guard.poll() is None
            slot=int((now-start)//3600)
            tests=[item for item in existing if (item["at"]-start)//3600==slot and "mock_ok" in item]
            if slot<24 and (not tests or (len(tests)==1 and
                    not (tests[0]["mock_ok"] and tests[0]["browser_ok"]) and now-tests[0]["at"]>=120)):
                base=fixture({"build":expected})
                point.update(browser_ok=False,mock_ok=False)
                if base:
                    point["check_build"]=expected
                    try:point.update(benchmark(base))
                    except (OSError,subprocess.SubprocessError):pass
                    point["mock_ok"]=mock_cli(base)
            record(path,point)
            existing.append(point)
            if now>=deadline:break
            tick=max(1,int((now-start)//60)+1)
            wait=min(deadline,start+tick*60+2)-time.time()
            time.sleep(max(.1,min(62,wait)))


def finalize(windows,name,sync):
    if not windows or any(report(path).get("duration_s",0)<DAY for path,_ in windows):
        raise RuntimeError("窗口尚未结束，未写入完成标记")
    (root/f"{name}.complete").touch()
    for path,label in windows:
        finish(path,label,sync)
    if sync:
        (root/f"{name}.published").touch()
        (root/f"{name}.sent").touch()  # compatibility with supervisors already running


def main():
    parser=argparse.ArgumentParser()
    for key in ("report","sync","release","recovery","ac-only","audit"):
        parser.add_argument("--"+key,action="store_true")
    parser.add_argument("--window")
    parser.add_argument("--expect")
    args=parser.parse_args()
    if args.report and (args.sync or args.ac_only):
        parser.error("只读报告不接受同步与电源选项")
    if args.window is not None and (args.recovery or args.release):
        parser.error("独立窗口不接受旧窗口选项")
    if args.audit and (not args.report or not args.window or args.sync):
        parser.error("--audit 仅适用于本机 --report --window，不允许发布")
    if args.window is not None:
        if not args.window.isascii() or not args.window.isalnum() or len(args.window)>30:
            parser.error("窗口 ID 必须为 1 至 30 位字母数字")
        path=root/f"window-{args.window}.jsonl"
        if args.report:
            result=report(path)
            if args.audit:
                from usage_window import report_usage
                samples,_=points(path)
                if not samples:
                    raise SystemExit("没有本机窗口样本")
                start=samples[0]["at"]
                end=min(start+DAY,max(start,samples[-1]["at"]))
                result["local_usage"]=report_usage(path.parent,start,end)
            print(json.dumps(result,indent=2))
            return
        if args.window.lower()=="soak":
            parser.error("soak 为旧窗口保留名，只可读取")
        if not valid_build(args.expect) or len(args.expect)!=12:
            parser.error("--window 需要显式 --expect 12 位提交号")
        def terminate(*_):
            raise SystemExit(0)
        signal.signal(signal.SIGTERM,terminate)
        with (root/"soak.lock").open("a") as lock:
            fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
            named_window(path,args.expect,args.ac_only)
            finalize([(path,"独立固定版本复测")],args.window,args.sync)
        return
    if args.ac_only or args.expect:parser.error("请指定独立补测窗口")
    if args.report:
        print(json.dumps(report(release_log if args.release or args.recovery else log,
                                recovery=args.recovery),indent=2))
        return
    with (root/"soak.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        windows=sample(recovery=args.recovery or (root/"recovery-window").exists())
        finalize([(path,"稳定版本" if path==release_log else "连续性窗口")
                  for path,rows in windows.items() if rows],"soak",args.sync)


if __name__=="__main__":
    main()
