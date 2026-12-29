"""Read-only assessment of one named Fins acceptance window. No network, writes or publication."""
import argparse
import datetime as dt
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import time

from coverage_report import DAY, SH, points, report
from prepare_checks import digest, verified
from usage_window import report_usage
import gap_report

ROOT=Path(__file__).resolve().parents[1]
LABELS={"pass":"通过","wait":"等待","review":"复核","partial":"部分","unavailable":"未知"}
REASONS={
    "coverage":"分钟缺口或探测异常，核对休眠和网络记录",
    "schedule":"采集、就绪状态或下一轮期限异常，核对服务健康记录",
    "checks":"浏览器或模拟调度有失败、未固定版本或缺失小时",
    "build":"固定服务版本、发布副本或回归输入不匹配",
    "resources":"核对服务、浏览器、采样器与实际模型进程的内存证据",
    "model":"窗口内已结束的模型任务没有可用回答，核对超时、失败和过期状态",
    "usage":"用量归属、日账本或回执不完整，检查对应日期的 usage",
    "time":"最近探测超时或时钟异常，核对采样进程和供电",
}


def regular(path,cap):
    return not path.is_symlink() and path.is_file() and path.stat().st_size<=cap


def version(root):
    binary=root/"target/release/fins"
    try:
        out=subprocess.check_output([str(binary),"version"],cwd=root,timeout=5,
             stderr=subprocess.DEVNULL,env={"PATH":"/usr/bin:/bin"}).decode().strip()
        return out if re.fullmatch("[a-f0-9]{12}",out) else None
    except (OSError,subprocess.SubprocessError,ValueError):
        return None


def validate_files(root,build):
    if not isinstance(build,str) or not re.fullmatch("[a-f0-9]{12}",build):return False
    base=root/"state/releases"/build
    meta=base/"release.json"
    binary=base/"fins"
    try:
        if base.is_symlink() or base.parent.is_symlink() or not regular(meta,65536) or not regular(binary,134217728):
            return False
        manifest=json.loads(meta.read_text())
        return (manifest["build"]==build and digest(binary)==manifest["digest"]
                and verified(root/"state/checks"/build,build))
    except (OSError,ValueError,KeyError,TypeError):return False


def ledger_state(root,day):
    try:
        if not regular(root/f"state/{day}-agents.json",32*1024*1024):return "absent"
        cmd=[root/"target/release/fins","usage","--json",day]
        out=subprocess.run(cmd,cwd=root,env={"PATH":"/usr/bin:/bin"},capture_output=True,timeout=8)
        if out.returncode:return "conflict"
        value=json.loads(out.stdout)["integrity"]["state"]
        return value if value in ("matched","partial","conflict") else "unknown"
    except (OSError,ValueError,KeyError,TypeError,subprocess.SubprocessError):
        return "unknown"


def window_name(state,requested):
    if requested is not None:
        name=requested
    elif regular(state/"session-info.json",65536):
        cfg=json.loads((state/"session-info.json").read_text())
        name=cfg.get("window") or cfg.get("last_window")
    else:return None
    if name is None:return None
    if not isinstance(name,str) or not re.fullmatch("[A-Za-z0-9]{1,30}",name):
        raise ValueError("invalid window")
    return name


def assess(root,requested=None,now=None,*,hourly=False,gaps=False,sleep_events=False,sources=False):
    state=root/"state"
    name=window_name(state,requested)
    now=time.time() if now is None else now
    path=state/f"window-{name}.jsonl"
    result=dict(scope="named_window",window=name,status="wait",candidate=version(root),
                candidate_covered=False,gates={},actions=[])
    if name is None or (not path.exists() and not path.is_symlink()):
        result["actions"]=["没有该命名窗口记录，先核对 ./start.sh status 和运行手册"]
        return result
    if not regular(path,32*1024*1024):raise ValueError("not a readable file")
    samples,bad=points(path)
    if not samples:
        result.update(status="review" if bad else "wait",actions=["没有可核验的探测记录"])
        return result
    start=samples[0]["at"]
    last=next((row["at"] for row in samples if row["at"]>=start+DAY),samples[-1]["at"])
    if last<start:raise ValueError("clock reversal")
    for related in state.glob("????????-health.jsonl"):
        if related.is_symlink() or not related.is_file():raise ValueError("unexpected health file")
    summary=report(path,hourly=hourly,observations=(samples,bad),sources=sources)
    if sources:result["sources"]=summary["sources"]
    if gaps or sleep_events:
        result["gaps"]=gap_report.details(samples,include_sleep=sleep_events)
    if hourly:
        result["hours"]=summary["hours"]
        if "closing_probe" in summary:result["closing_probe"]=summary["closing_probe"]
    complete=summary["duration_s"]==DAY
    pin=samples[0].get("expected")
    if not isinstance(pin,str) or not re.fullmatch("[0-9a-f]{12}",pin):pin=None
    result.update(build=pin,elapsed_s=summary["duration_s"],remaining_s=max(0,math.ceil(start+DAY-now)),
        started=int(start),last=int(last),deadline=int(start+DAY),window_ended=complete)
    issues=set(summary["checks"])
    gates=result["gates"]
    def add(key,label,state,**details):
        gates[key]=dict(label=label,state=state,**details)
        if state=="review":result["actions"].append(REASONS[key])
    def progress(problem,done=complete):
        return "review" if problem else ("pass" if done else "wait")
    add("time","采样时钟",progress(last>now+10 or (not complete and now-last>120) or summary["clock_reversals"],True),
        since_last_s=round(now-last))
    add("build","版本和固定输入",progress(not validate_files(root,pin) or
        issues.intersection({"version_review","invalid_pin","unexpected_version","unpinned_checks"}),True))
    add("coverage","分钟覆盖",progress(issues.intersection({"offline","overdue","malformed","probe_gap","missing_minutes"})),
        minutes=summary["minutes"],expected=summary["minutes_expected"],missing=summary["missing_minutes"],
        longest_gap_s=summary["max_gap_s"],offline=summary["offline"])
    add("schedule","真实采集",progress(issues.intersection({"failed","degraded","cycle_deadline_misses",
        "not_ready","incomplete_probe","incomplete_cycles","timing_review","process_change"}) or
        (complete and not summary["cycles"])),cycles=summary["cycles"],failed=summary["failed"],
        degraded=summary["degraded"],late=summary["cycle_deadline_misses"],segments=summary["segments"],
        recovery=summary["recovery"])
    hours=min(24,int((last-start)//3600))
    add("checks","小时回归",progress(issues.intersection({"browser_failures","mock_failures","unpinned_checks"})
        or min(summary["mock_hours"],summary["browser_hours"])<hours),
        browser=summary["browser_hours"],mock=summary["mock_hours"])
    unmeasured=summary["unmeasured_sampler_samples"]
    resources=progress("missing_browser_measurements" in issues or
        (complete and ("resource_evidence" in issues or not summary["sampler_rss_kib"])))
    if resources=="pass" and unmeasured:resources="partial"
    add("resources","内存证据",resources,service_peak_kib=summary["rss_peak_kib"],
        browser_peak_kib=summary["browser_peak_kib"],cli_peak_kib=summary["cli_peak_kib"],
        sampler_peak_kib=max((v["peak"] for v in summary["sampler_rss_kib"]),default=None),
        unmeasured_sampler=unmeasured)
    # Exclude prompt/response text and aggregate only launches inside the window.
    end=min(last,start+DAY)
    for item in {dt.datetime.fromtimestamp(x,SH).strftime("%Y%m%d") for x in (start,end)}:
        f=state/f"{item}-agents.json"
        if f.is_symlink() or (f.exists() and not regular(f,32*1024*1024)):
            raise ValueError("invalid ledger")
    audit=report_usage(state,start,end)
    totals=audit["totals"]
    accounts=[{"day":d["day"],"state":ledger_state(root,d["day"])} for d in audit["days"]]
    conflict=any(d["state"] in ("conflict","partial","unknown") for d in accounts)
    missing=not audit["attribution_complete"] or any(d["state"]!="matched" for d in accounts)
    usage=progress(conflict or (complete and (missing or totals["unfinished"] or totals["unknown_reservations"])))
    if usage=="pass" and (totals["unknown"] or totals["attempts"]==0):usage="partial"
    model=progress(totals["completed"]>0 and totals["usable"]==0)
    if model=="pass" and totals["usable"]!=totals["attempts"]:model="partial"
    if model=="pass" and totals["attempts"]==0:model="partial"
    add("model","模型响应",model,**{k:totals[k] for k in ("completed","usable","failed","timeouts","superseded")})
    add("usage","窗口模型用量",usage,days=accounts,attributed=audit["attribution_complete"],
        **{k:totals[k] for k in ("attempts","receipts","unknown","unfinished","token_total","zero_receipts","failed_receipts",
                                "reserved_at_end","above_reserve","comparable","largest_excess")})
    if summary["verdict"]=="review" and not result["actions"]:
        result["actions"].append("原始采样报告有异常，请核对 --report 输出")
    if result["actions"]:result["status"]="review"
    elif not complete:result["status"]="wait"
    elif any(g["state"]=="partial" for g in gates.values()):result["status"]="partial"
    else:result["status"]="pass"
    result["candidate_covered"]=bool(pin and result["candidate"]==pin and result["status"]=="pass")
    if not complete:result["actions"].append("保留原采样进程，等待固定窗口结束再核验")
    if unmeasured:result["actions"].append("采样器存在缺测，保留原记录并按进程分段复查")
    if totals["attempts"]==0:result["actions"].append("窗口内没有已归属的自动推理，不能核验实际模型开销")
    if totals["failed_receipts"]:result["actions"].append("失败任务也可能有回执，不能用回执数量替代可用回答数")
    if totals["unknown"]:result["actions"].append("缺回执的用量未知，保留对应预留，不按零消耗结算")
    if result["candidate"]!=pin:result["actions"].append("本地客户端和受测版本不同，窗口结论只归属于所测构建")
    return result


def render_hours(hours):
    print("按起点逐小时核对 · 上海时间 · 内存 MiB · — 表示未测")
    print(" 起点        分钟     未同步  离线   轮次  请求  失败  降级    服务中位/峰值   采样峰值   CLI峰值   浏览器   回归")
    fmt=lambda n:"—" if n is None else f"{n/1024:.1f}"
    checks={"pass":"✓","fail":"×","mixed":"!","missing":"—"}
    for h in hours:
        stamp=dt.datetime.fromtimestamp(h["start"],SH).strftime("%m-%d %H:%M")
        pair=f"{fmt(h['service_kib']['median'])}/{fmt(h['service_kib']['peak'])}"
        state=checks[h["chrome"]]+checks[h["mock"]]
        count=lambda k:h[k] if h[k] is not None else "—"
        line=(f" {stamp}  {h['minutes']:2}/{h['expected']:<2}     {h['not_ready']:>3}    {h['offline']:>2}    "
              f"{h['cycles']:>3}   {count('requests'):>3}   {h['failed']:>3}   {h['degraded']:>3}    {pair:>13}"
              f"    {fmt(h['sampler_kib']['peak']):>6}   {fmt(h['cli_kib']['peak']):>6}"
              f"   {fmt(h['browser_kib']['peak']):>6}    {state}")
        if h["service_changes"]:line+="   服务切换"
        print(line)
    print("回归依次为 Chrome 与模拟调度。✓ 通过，× 失败，! 同时有成功和失败。最后一行按已观测时间统计。")


def render(r):
    print("FINS  /  运行验收   "+LABELS[r["status"]]+"   只读 · 上海时间")
    if r["gates"]:
        stamp=lambda t:dt.datetime.fromtimestamp(t,SH).strftime("%m-%d %H:%M:%S")
        seconds=r["remaining_s"]
        print(f"{r['window']}   {stamp(r['started'])} → {stamp(r['deadline'])}   剩余 {seconds//3600} 小时 {seconds%3600//60} 分")
        for key,g in r["gates"].items():
            value=lambda k:g[k] if g.get(k) is not None else "—"
            if key=="build":detail=f"受测 {r['build'] or '未知'}   客户端 {r['candidate'] or '未知'}"
            elif key=="time":detail=f"最近探测 {stamp(r['last'])}"
            elif key=="coverage":detail=f"{g['minutes']}/1440   应采 {g['expected']}   缺口 {g['missing']}   最大间隔 {g['longest_gap_s']} 秒"
            elif key=="checks":detail=f"浏览器 {g['browser']}/24   调度 {g['mock']}/24"
            elif key=="schedule":detail=f"{g['cycles']} 轮   失败 {g['failed']}   降级 {g['degraded']}   超期 {g['late']}"
            elif key=="resources":detail=f"服务 {value('service_peak_kib')}   采样器 {value('sampler_peak_kib')}   CLI {value('cli_peak_kib')}   浏览器 {value('browser_peak_kib')} KiB   采样器缺测 {g['unmeasured_sampler']} 条"
            elif key=="model":detail=f"已结束 {g['completed']}   可用 {g['usable']}   失败 {g['failed']}   其中超时 {g['timeouts']}   已失效 {g['superseded']}"
            else:detail=f"启动 {g['attempts']}   有回执 {g['receipts']}   其中零用量 {g['zero_receipts']}   未结算 {g['unfinished']}   已报 Token {value('token_total')}   超预留 {value('above_reserve')}/{g['comparable']}"
            print(f"[{LABELS[g['state']]}] {g['label']}   {detail}")
            if key=="schedule" and g["recovery"]["incidents"]:
                rec=g["recovery"]
                span=f"{rec['longest_s']} 秒" if rec["longest_s"] is not None else "未知"
                print(f"       异常 {rec['incidents']} 段   已见恢复 {rec['recovered']}   未见恢复 {rec['outstanding']}   最长恢复间隔 {span}")
    if "sources" in r:
        from source_report import render_sources
        render_sources(r["sources"])
    if r.get("hours"):
        render_hours(r["hours"])
        if closing:=r.get("closing_probe"):
            online="在线" if closing["online"] else "离线"
            print(f"结束探测单列   {online}   距原定终点 {closing['lag_s']} 秒   不补计分钟")
    if "gaps" in r:gap_report.render(r["gaps"])
    for action in r["actions"]:print("· "+action)
    print("只判断指定运行窗口。数据授权、交易研究和最终发布须另行审核。")


def main():
    parser=argparse.ArgumentParser(description="在本地只读核对命名窗口，不采样、不发布")
    parser.add_argument("window",nargs="?")
    parser.add_argument("--json",action="store_true")
    parser.add_argument("--hours",action="store_true",help="逐小时查看采集质量和内存")
    parser.add_argument("--gaps",action="store_true",help="列出漏采区间和两端供电状态")
    parser.add_argument("--sleep-events",action="store_true",help="本机只读关联 macOS 睡眠与唤醒记录，含 --gaps")
    parser.add_argument("--sources",action="store_true",help="核对窗口内来源请求与失败分类")
    args=parser.parse_args()
    try:r=assess(ROOT,args.window,hourly=args.hours,gaps=args.gaps,sleep_events=args.sleep_events,sources=args.sources)
    except (OSError,ValueError,TypeError,KeyError,AttributeError,OverflowError,RecursionError):
        r=dict(status="review",candidate_covered=False,gates={},actions=["窗口记录缺失、无效或不可读，请核对窗口名与本机原始文件"])
    if args.json:print(json.dumps(r,ensure_ascii=False,indent=2,allow_nan=False))
    else:render(r)
    if r["status"]=="review":sys.exit(2)


if __name__=="__main__":main()
