"""24-hour local sampler. No provider calls. Optional aggregate Issue #10 report."""
from prepare_checks import verified
from coverage_report import report, points, DAY, valid_build, isolated_start
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import urllib.request

os.chdir(Path(__file__).resolve().parents[1])
os.umask(0o077)
os.environ.pop("FUYAO_API_KEY", None)
root = Path("state")
root.mkdir(exist_ok=True)
log = root / "soak.jsonl"
def probe():
    try:
        request = urllib.request.Request("http://127.0.0.1:17861/feed",headers={"X-Fins":"desk"})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request,timeout=5) as r:
            data=json.load(r)
        return dict(online=True,build=data.get("build"),ready=data.get("status")=="已同步",bytes=int(r.headers["Content-Length"]),late=time.time()*1000>data.get("due",0)+120000)
    except (OSError,ValueError,TypeError,KeyError):
        return dict(online=False)

def fixture(point):
    build=point.get("build")
    if not valid_build(build):
        return None
    base=root/"checks"/build
    return base.resolve() if len(build)==12 and verified(base,build) else None


def benchmark(base):
    p=subprocess.Popen([sys.executable,"tests/desk.py"],cwd=base,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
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
                           cwd=base,env={k:v for k,v in os.environ.items() if k!="FINS_TEST_CHILD"},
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
    raise RuntimeError(f"请恢复 gh 后运行 python3 scripts/soak.py --sync 补发 #{issue}")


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


if __name__=="__main__":
    if "--report" in sys.argv:
        recovery="--recovery" in sys.argv
        print(json.dumps(report(release_log if "--release" in sys.argv or recovery else log,
                                recovery=recovery),indent=2))
        sys.exit()
    with (root/"soak.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        windows=sample(recovery="--recovery" in sys.argv or (root/"recovery-window").exists())
        for path,rows in windows.items():
            if rows:
                finish(path,"稳定版本" if path==release_log else "连续性窗口","--sync" in sys.argv)
        if "--sync" in sys.argv:
            (root/"soak.sent").touch()
