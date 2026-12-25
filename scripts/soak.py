"""24-hour local sampler. No provider calls. Optional aggregate Issue #10 report."""
import datetime as dt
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

def report():
    points=[json.loads(s) for s in log.read_text().splitlines() if s] if log.exists() else []
    if not points:return {"samples":0}
    gaps=[b["at"]-a["at"] for a,b in zip(points,points[1:])]
    runs=[]
    for path in sorted(root.glob("????????-health.jsonl")):
        for line in path.read_text().splitlines():
            v=json.loads(line)
            if points[0]["at"]<=dt.datetime.fromisoformat(v["at"]).timestamp()<=points[-1]["at"]:runs.append(v)
    def values(key):return [r[key] for r in runs if r.get(key)!=None]
    samples=values("rss_kib")
    return dict(duration_s=int(points[-1]["at"]-points[0]["at"]),samples=len(points),
        max_gap_s=round(max(gaps,default=0)),offline=sum(not p["online"] for p in points),
        overdue=sum(p.get("late",False) for p in points),
        mock_batches=sum("mock_ok" in p for p in points),mock_failures=sum(p.get("mock_ok") is False for p in points),
        browser_tests=sum("browser_ok" in p for p in points),browser_failures=sum(p.get("browser_ok") is False for p in points),
        browser_peak_kib=max((p.get("browser_kib") or 0 for p in points),default=0) or None,
        cycles=len(runs),failed=sum(not r["success"] for r in runs),requests=sum(values("requests")),
        rss_start_kib=samples[0] if samples else None,rss_end_kib=samples[-1] if samples else None,
        rss_peak_kib=max(samples,default=None),history_peak_bytes=max(values("history_bytes"),default=None),
        cli_peak_kib=max(values("cli_peak_kib"),default=None))

if __name__=="__main__":
    if "--report" in sys.argv:
        print(json.dumps(report(),indent=2))
        sys.exit()
    with (root/"soak.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        previous=log.read_text().splitlines() if log.exists() else []
        started=json.loads(previous[0])["at"] if previous else time.time()
        last_browser=max((json.loads(s)["at"] for s in previous if 'browser_ok' in s),default=0)
        last_mock=max((json.loads(s)["at"] for s in previous if "mock_ok" in s),default=0)
        while True:
            point=dict(at=time.time(),**probe())
            if point["at"]-last_browser>=3600:
                point.update(benchmark())
                last_browser=point["at"]
            if point["at"]-last_mock>=3600:
                point["mock_ok"]=mock_cli()
                last_mock=point["at"]
            with log.open("a") as f:print(json.dumps(point),file=f)
            if point["at"]-started>=86400:break
            time.sleep(max(1,60-(time.time()-point["at"])))
        result=report()
        print(result)
        if "--sync" in sys.argv and not (root/"soak.sent").exists():
            body="本机 24 小时采样窗口结束。仅同步统计，离线与缺口计入结果，尚需复核。\n\n```json\n"+json.dumps(result,indent=2)+"\n```"
            # Publish just aggregate numbers. Do not overwrite an issue edited during sampling.
            for issue,message in [("10",body),("7","24 小时本地采样窗口已结束，完整报告见 #10。"
                                       f"采样 {result['samples']} 次，最大间隔 {result['max_gap_s']} 秒，"
                                       f"离线 {result['offline']} 次，浏览器失败 {result['browser_failures']} 次，"
                                       f"模拟调度失败 {result['mock_failures']} 次。实际覆盖待核验。")]:
                marker=root/("soak-"+issue+".sent")
                if marker.exists():continue
                subprocess.run(["gh","issue","comment",issue,"--repo","nikkofu/fins","--body",message],check=True)
                marker.touch()
            (root/"soak.sent").touch()
