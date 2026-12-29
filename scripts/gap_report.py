"""Local gap diagnostics. Retain only bounded, categorized power evidence."""
import datetime as dt
import os
import re
import selectors
import subprocess
import time

from coverage_report import DAY, SH

EVENT = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d [+-]\d{4})\s+(Sleep|Wake|DarkWake)\s+")
POWER = {"ac": "外接", "battery": "电池", "unknown": "未知"}
CAUSE = {"clamshell": "合盖", "idle": "空闲", "maintenance": "维护",
         "software": "软件", "other": "其他休眠"}


def power(value):
    return value if isinstance(value,str) and value in ("ac","battery") else "unknown"


def parse_event(line):
    match=EVENT.match(line)
    if not match:
        return None
    try:
        stamp=dt.datetime.strptime(match[1],"%Y-%m-%d %H:%M:%S %z").timestamp()
    except (ValueError,OverflowError):
        return None
    source="ac" if "Using AC" in line else "battery" if "Using Batt" in line else "unknown"
    if match[2]!="Sleep":
        return stamp,"wake",source
    label=next((tag for key,tag in (("Clamshell Sleep","clamshell"),("Idle Sleep","idle"),
             ("Maintenance Sleep","maintenance"),("Software Sleep","software")) if key in line),"other")
    return stamp,label,source


def events(start,end):
    """Read only when explicitly requested. No shell or persistent log copy."""
    found=[]
    try:
        with subprocess.Popen(["/usr/bin/pmset","-g","log"],stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,
                              env={"PATH":"/usr/bin:/bin","LC_ALL":"C"}) as proc:
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(proc.stdout,selectors.EVENT_READ)
                    deadline=time.monotonic()+20
                    pending=b""
                    while True:
                        remaining=deadline-time.monotonic()
                        if remaining<=0 or not selector.select(remaining):
                            return None
                        chunk=os.read(proc.stdout.fileno(),64*1024)
                        if not chunk:
                            break
                        parts=(pending+chunk).split(b"\n")
                        pending=parts.pop()
                        if len(pending)>65536:
                            return None
                        for raw in parts:
                            event=parse_event(raw.decode("utf-8",errors="replace"))
                            if event and start<=event[0]<=end:
                                found.append(event)
                                if len(found)>8192:
                                    return None
                    if proc.wait(timeout=3)!=0:
                        return None
            finally:
                if proc.poll() is None:
                    proc.kill()
    except (OSError,subprocess.SubprocessError):
        return None
    return found


def details(samples,*,include_sleep=False):
    start=samples[0]["at"]
    stop=next((i for i,p in enumerate(samples) if p["at"]>=start+DAY),len(samples)-1)
    points=samples[:stop+1]
    if any(a["at"]>b["at"] for a,b in zip(points,points[1:])):
        return dict(state="clock_reversal",intervals=[],sleep="unavailable")
    gaps=[]
    for a,b in zip(points,points[1:]):
        left,right=a["at"],b["at"]
        index=int((left-start)//60)+1
        until=min(1440,int((right-start)//60))
        count=max(0,until-index)
        if count or right-left>120:
            gaps.append(dict(before=left,after=right,elapsed_s=round(right-left,3),
                missing=count,first_missing=start+index*60 if count else None,
                end_exclusive=start+until*60 if count else None,
                power_before=power(a.get("power")),power_after=power(b.get("power"))))
    observed=None
    status="not_requested"
    if include_sleep:
        if gaps:
            observed=events(start,points[-1]["at"])
            status="unavailable" if observed is None else "read" if observed else "no_records"
        else:
            status="no_gaps"
    for gap in gaps:
        if not observed:
            continue
        # Records have one-second precision. Never infer a cause merely from
        # the endpoint power state or from activity in another gap.
        nearby=[ev for ev in observed if int(gap["before"])<=ev[0]<=int(gap["after"])]
        gap["wake_events"]=sum(ev[1]=="wake" for ev in nearby)
        gap["sleep_events"]=[dict(at=int(at),kind=kind,power=source)
                             for at,kind,source in nearby if kind!="wake"]
    return dict(state="measured",intervals=gaps,missing=sum(g["missing"] for g in gaps),sleep=status)


def render(info):
    if info["state"]!="measured":
        print("存在时间回拨，无法定位连续缺口")
        return
    stamp=lambda value:dt.datetime.fromtimestamp(value,SH).strftime("%m-%d %H:%M:%S")
    print(f"探测间隔   {len(info['intervals'])} 段   缺失 {info['missing']} 分钟   供电按两端实测")
    for gap in info["intervals"]:
        first=POWER[gap["power_before"]]
        last=POWER[gap["power_after"]]
        print(f" {stamp(gap['before'])} → {stamp(gap['after'])}   间隔 {gap['elapsed_s']:.1f} 秒   "
              f"缺失 {gap['missing']} 分钟   {first} → {last}")
        if "sleep_events" in gap:
            names=sorted({CAUSE[item["kind"]] for item in gap["sleep_events"]})
            labels="、".join(names) or "未见休眠记录"
            print(f"    {labels}   睡眠 {len(gap['sleep_events'])} 条   唤醒 {gap['wake_events']} 条")
    if info["sleep"] in ("no_records","unavailable"):
        print("未取得该时段的系统电源记录，休眠情况未知")
    elif info["sleep"]=="read":
        print("系统记录仅按时间关联。短暂唤醒不等于服务恢复，不能据此回填缺口。")
