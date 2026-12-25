"""24-hour local sampler. No provider calls. Optional aggregate Issue #10 report."""
from coverage_report import report, points, DAY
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
        return dict(online=True,bytes=int(r.headers["Content-Length"]),late=time.time()*1000>data.get("due",0)+120000)
    except (OSError,ValueError,TypeError,KeyError):
        return dict(online=False)

def benchmark():
    p=subprocess.Popen([sys.executable,"tests/desk.py"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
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

def mock_cli():
    # Only run the isolated mock scheduler. No user's configuration or live CLI.
    try:
        run=subprocess.run(["cargo","test","--locked","--offline","--quiet",
                            "agents::simulation::isolated_scheduler","--","--exact"],
                           env={k:v for k,v in os.environ.items() if k!="FINS_TEST_CHILD"},
                           capture_output=True, timeout=90)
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


if __name__=="__main__":
    if "--report" in sys.argv:
        print(json.dumps(report(log),indent=2))
        sys.exit()
    with (root/"soak.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        previous,_=points(log)
        started=previous[0]["at"] if previous else time.time()
        last_browser=max((s["at"] for s in previous if 'browser_ok' in s),default=0)
        last_mock=max((s["at"] for s in previous if "mock_ok" in s),default=0)
        while not previous or previous[-1]["at"]<started+DAY:
            point=dict(at=time.time(),**probe())
            if point["at"]-last_browser>=3600:
                try:point.update(benchmark())
                except (OSError,subprocess.SubprocessError):point["browser_ok"]=False
                last_browser=point["at"]
            if point["at"]-last_mock>=3600:
                point["mock_ok"]=mock_cli()
                last_mock=point["at"]
            with log.open("a") as f:print(json.dumps(point),file=f)
            if point["at"]-started>=DAY:break
            time.sleep(max(1,60-(time.time()-point["at"])))
        result=report(log)
        print(result)
        if "--sync" in sys.argv and result["duration_s"]>=DAY:
            body="本机 24 小时采样窗口结束。仅同步聚合指标，缺口与异常保留。\n\n```json\n"+json.dumps(result,indent=2)+"\n```"
            publish(10,body,started)
            publish(7,"24 小时采样已结束，完整报告见 #10。"
                    f"覆盖 {result['minutes']}/1440 分钟，最大间隔 {result['max_gap_s']} 秒，"
                    f"离线 {result['offline']} 次，浏览器通过 {result['browser_hours']} 个小时，"
                    f"模拟调度通过 {result['mock_hours']} 个小时。"
                    f"核验状态 {result['verdict']}。",started)
