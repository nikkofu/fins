"""Aggregate numeric evidence only. Never publish raw feed values or log lines."""
import datetime as dt
import json
import math
SH = dt.timezone(dt.timedelta(hours=8))

DAY = 86400


def records(path):
    with path.open(encoding="utf-8", errors="replace") as src:
        for line in src:
            if line.strip():
                try:
                    row = json.loads(line)
                    yield row if isinstance(row, dict) else {}
                except ValueError:
                    yield {}


def number(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def positive(value):
    return type(value) is int and value>0


def points(path):
    if not path.exists():
        return [], 0
    valid, bad = [], 0
    for item in records(path):
        if number(item.get("at")) and isinstance(item.get("online"), bool):
            valid.append(item)
        else:
            bad += 1
    return valid, bad


def valid_build(value):
    return isinstance(value,str) and 7<=len(value)<=40 and all(c in "0123456789abcdef" for c in value)


def isolated_start(samples):
    """Pin to the very first full pair. Never slide forward after later failures."""
    for index,p in enumerate(samples):
        if (p.get("online") is True and p.get("ready") is True and not p.get("late")
                and valid_build(p.get("build")) and p.get("check_build")==p.get("build")
                and p.get("mock_ok") is True and p.get("browser_ok") is True):
            return index
    return None


def recovery_stats(runs,cycle_times):
    """Use ordered completion evidence only. A new PID is reported separately."""
    count=restored=changed=0
    active=None
    durations=[]
    for row,at in zip(runs,cycle_times):
        if row.get("success") is False or row.get("degraded") is True:
            if active is None:
                active=(at,row.get("pid"),row.get("build"))
                count+=1
            continue
        if active is None or row.get("success") is not True or row.get("degraded") is not False:
            continue
        since,pid,version=active
        if at<since:continue
        restored+=1
        changed+=int(positive(pid) and positive(row.get("pid")) and
                     (pid!=row["pid"] or version!=row.get("build")))
        durations.append(at-since)
        active=None
    return dict(incidents=count,recovered=restored,outstanding=count-restored,
                changed_process=changed,longest_s=round(max(durations)) if durations else None)


def hourly_evidence(samples,runs,cycle_times,anchor,expected):
    """Fixed, elapsed-hour slices. The closing probe cannot add minute 1441."""
    latest=min(anchor+DAY,max(row["at"] for row in samples))
    count=min(24,1+int((latest-anchor)//3600))
    probes=[[] for _ in range(count)]
    cycles=[[] for _ in range(count)]
    for point in samples:
        index=int((point["at"]-anchor)//3600)
        if 0<=index<count:probes[index].append(point)
    for row,stamp in zip(runs,cycle_times):
        index=min(23,int((stamp-anchor)//3600))
        if 0<=index<count:cycles[index].append(row)

    def memory(group,key):
        values=sorted(p[key] for p in group if positive(p.get(key)))
        if not values:return dict(samples=0,median=None,peak=None)
        n=len(values)
        return dict(samples=n,median=(values[(n-1)//2]+values[n//2])/2,peak=values[-1])

    def regression(group,key):
        passed=any(p.get(key) is True for p in group)
        failed=any(p.get(key) is False for p in group)
        if failed:return "mixed" if passed else "fail"
        return "pass" if passed else "missing"

    hours=[]
    previous=None
    for index,(group,actual) in enumerate(zip(probes,cycles)):
        minutes=len({int((p["at"]-anchor)//60) for p in group})
        due=max(0,min(60,expected-60*index))
        changes=0
        for row in actual:
            if positive(row.get("pid")) and valid_build(row.get("build")):
                key=(row["pid"],row["build"])
                changes+=int(previous is not None and key!=previous)
                previous=key
        hours.append(dict(start=int(anchor+index*3600),expected=due,minutes=minutes,
            missing=max(0,due-minutes),offline=sum(not p["online"] for p in group),
            not_ready=sum(p["online"] and p.get("ready") is False for p in group),
            probes=len(group),cycles=len(actual),service_changes=changes,
            requests=sum(p["requests"] for p in actual) if actual else None,
            failed=sum(not p["success"] for p in actual),
            degraded=sum(p.get("degraded") is True for p in actual),
            service_kib=memory(actual,"rss_kib"),sampler_kib=memory(group,"sampler_kib"),
            cli_kib=memory(actual,"cli_peak_kib"),browser_kib=memory(group,"browser_kib"),
            chrome=regression(group,"browser_ok"),mock=regression(group,"mock_ok")))
    return hours


def report(log, *, recovery=False, hourly=False, observations=None, sources=False):
    samples, bad = points(log) if observations is None else observations
    if not samples:
        return dict(samples=0, malformed=bad, verdict="pending")
    if recovery:
        index=isolated_start(samples)
        if index is None:
            return dict(samples=0, malformed=bad, verdict="pending",checks=["no_verified_pair"])
        samples=samples[index:]
    start = samples[0]["at"]
    end = start + DAY
    # Keep the first closing measurement, even when resuming after a gap.
    done = next((i for i,p in enumerate(samples) if p["at"]>=end), None)
    if done is not None:
        samples = samples[:done+1]
    last = samples[-1]["at"]
    gaps = [b["at"]-a["at"] for a,b in zip(samples,samples[1:])]
    # Recovery windows use whole Shanghai minute buckets so sub-second clock
    # variance between aligned probes does not erase a real minute. Elapsed
    # time and report completion always use the exact first measurement.
    anchor = (start//60)*60 if recovery else start
    def bins(width, key=None):
        return len({int((p["at"]-anchor)//width) for p in samples
                    if start<=p["at"]<anchor+DAY and (key is None or p.get(key) is True)})
    elapsed = max(0,min(DAY,last-start))
    minutes = bins(60)
    expected = min(1440,int((last-anchor)//60)+1)
    runs = []
    cycle_times = []
    first_file = dt.datetime.fromtimestamp(start, SH).strftime("%Y%m%d")
    last_file = dt.datetime.fromtimestamp(min(last,end), SH).strftime("%Y%m%d")
    for path in sorted(log.parent.glob("????????-health.jsonl")):
        if not first_file <= path.name[:8] <= last_file:
            continue
        for row in records(path):
            try:
                parsed = dt.datetime.fromisoformat(row["at"])
                if parsed.tzinfo is None:
                    raise ValueError("missing time zone")
                stamp = parsed.timestamp()
            except (KeyError, ValueError, TypeError, OverflowError):
                bad += 1
                continue
            if start<=stamp<=min(last,end):
                if isinstance(row.get("success"),bool) and number(row.get("requests")):
                    runs.append(row)
                    cycle_times.append(stamp)
                else:
                    bad += 1
    # A successful HTTP response may be an old cache. Require actual service cycles
    # throughout the window. Account for duration of the incoming collection.
    boundaries = [start, *cycle_times, min(last,end)]
    cycle_gaps = [b-a for a,b in zip(boundaries,boundaries[1:])]
    missed = 0
    for j,gap in enumerate(cycle_gaps):
        delay = runs[j-1].get("next_delay_s") if j else None
        elapsed_ms = runs[j].get("elapsed_ms") if j<len(runs) else None
        # Legacy writers do not persist their deadline. An hour is the longest
        # normal phase interval. Mark explicit unusually long schedules for review.
        allowed = min(3600,delay) if number(delay) else 3600
        if gap < 0 or gap > allowed+120+(elapsed_ms/1000 if number(elapsed_ms) else 0):
            missed += 1
    def values(k):
        return [r[k] for r in runs if number(r.get(k))]
    durations = sorted(values("elapsed_ms"))
    segments = []
    for row in runs:
        pid, rss = row.get("pid"), row.get("rss_kib")
        key = (pid,row.get("build"))
        if number(pid) and number(rss):
            if not segments or key!=segments[-1][0]:
                segments.append((key,[]))
            segments[-1][1].append(rss)
    # Historical logs with no PID must not be interpreted as a single process.
    rss = values("rss_kib")
    stats = dict(first_sample=int(start), last_sample=int(last), duration_s=int(elapsed), samples=len(samples), minutes=minutes,
        minutes_expected=expected, missing_minutes=max(0,expected-minutes),
        max_gap_s=round(max(gaps,default=0)), clock_reversals=sum(x<0 for x in gaps),
        offline=sum(not p["online"] for p in samples), overdue=sum(bool(p.get("late")) for p in samples),
        mock_hours=bins(3600,"mock_ok"), browser_hours=bins(3600,"browser_ok"),
        browser_failures=sum(p.get("browser_ok") is False for p in samples),
        mock_failures=sum(p.get("mock_ok") is False for p in samples),
        browser_peak_kib=max((p["browser_kib"] for p in samples if number(p.get("browser_kib"))),default=None),
        max_cycle_gap_s=round(max(cycle_gaps)),cycle_deadline_misses=missed,
        legacy_deadlines=sum(not number(r.get("next_delay_s")) for r in runs),
        builds=sorted({p["build"] for p in runs+samples if valid_build(p.get("build"))}),
        unlabeled_cycles=sum(not valid_build(r.get("build")) for r in runs),
        cycles=len(runs),failed=sum(not r["success"] for r in runs),requests=sum(values("requests")),
        degraded=sum(r.get("degraded") is True for r in runs),
        elapsed_p95_ms=durations[math.ceil(.95*len(durations))-1] if durations else None,
        rss_start_kib=rss[0] if rss else None,rss_end_kib=rss[-1] if rss else None,
        rss_peak_kib=max(rss,default=None),segments=len(segments),
        segment_delta_kib=[v[-1]-v[0] for _,v in segments if len(v)>1],
        history_peak_bytes=max(values("history_bytes"),default=None),
        cli_peak_kib=max(values("cli_peak_kib"),default=None),malformed=bad)
    issues = [k for k in ("missing_minutes","cycle_deadline_misses","clock_reversals","offline","overdue","browser_failures",
              "mock_failures","failed","degraded","malformed") if stats[k]]
    stats["recovery"]=recovery_stats(runs,cycle_times)
    if sources:
        from source_report import summarize
        stats["sources"]=summarize(runs)
    if hourly:
        stats["hours"]=hourly_evidence(samples,runs,cycle_times,anchor,expected)
        # A late closing probe is real evidence, but cannot fill an earlier minute.
        if done is not None:
            closing=samples[-1]
            stats["closing_probe"]=dict(lag_s=round(last-end),online=closing["online"],
                ready=closing.get("ready") if isinstance(closing.get("ready"),bool) else None,
                sampler_kib=closing["sampler_kib"] if positive(closing.get("sampler_kib")) else None)
    expected_build=samples[0].get("expected")
    named=log.name.startswith("window-") or any("expected" in p for p in samples)
    # A health response can be an old cache. Keep online, ready, deadline
    # and resource observations separate, even when every minute was logged.
    if named:
        stats["not_ready"]=sum(p["online"] and p.get("ready") is False for p in samples)
        stats["incomplete_probe"]=sum(p["online"] and
            (type(p.get("ready")) is not bool or type(p.get("late")) is not bool)
            for p in samples)
        stats["incomplete_cycles"]=sum(
            not all(positive(r.get(k)) for k in ("pid","rss_kib","requests","next_delay_s"))
            or type(r.get("degraded")) is not bool for r in runs)
        stats["measured_browser_hours"]=len({int((p["at"]-anchor)//3600) for p in samples
            if start<=p["at"]<anchor+DAY and p.get("browser_ok") is True and positive(p.get("browser_kib"))})
        stats["cli_measured_cycles"]=sum(positive(r.get("cli_peak_kib")) for r in runs)
        stats["missing_browser_measurements"]=stats["browser_hours"]-stats["measured_browser_hours"]
        for key in ("not_ready","incomplete_probe","incomplete_cycles","missing_browser_measurements"):
            if stats[key]:issues.append(key)
        if not valid_build(expected_build) or len(expected_build)!=12:
            issues.append("invalid_pin")

    monitors=[]
    for sample in samples:
        pid=sample.get("sampler_pid")
        rss=sample.get("sampler_kib")
        if positive(pid) and positive(rss):
            if not monitors or monitors[-1][0]!=pid:
                monitors.append((pid,[]))
            monitors[-1][1].append(rss)
    stats["sampler_rss_kib"]=[{"observations":len(series),"first":series[0],
                              "last":series[-1],"peak":max(series)}
                             for _,series in monitors]
    stats["unmeasured_sampler_samples"]=len(samples)-sum(len(series) for _,series in monitors)
    if valid_build(expected_build):
        stats["ac_samples"]=sum(p.get("power")=="ac" for p in samples)
        stats["battery_samples"]=sum(p.get("power")=="battery" for p in samples)
        stats["guard_samples"]=sum(p.get("ac_guard") is True for p in samples)
        if any(p.get("expected")!=expected_build or p.get("build")!=expected_build for p in samples):
            issues.append("unexpected_version")
    if recovery or named:
        stats["unpinned_tests"]=sum(("mock_ok" in p or "browser_ok" in p)
                            and p.get("check_build")!=samples[0].get("build") for p in samples)
        if stats["unpinned_tests"] or any(p.get("build")!=samples[0].get("build") for p in samples):
            issues.append("unpinned_checks")
        if stats["max_gap_s"]>120:
            issues.append("probe_gap")
        if stats["segments"]>1 or (done is not None and stats["segments"]!=1):
            issues.append("process_change")
    if len(stats["builds"])>1 or stats["unlabeled_cycles"]:
        issues.append("version_review")
    if stats["legacy_deadlines"] or len(durations)!=len(runs):
        issues.append("timing_review")
    if stats["browser_hours"]<24 or stats["mock_hours"]<24:
        issues.append("hourly_coverage")
    if (not runs or not stats["segment_delta_kib"] or not stats["browser_peak_kib"]
            or not stats["cli_peak_kib"] or (named and not stats["cli_measured_cycles"])):
        issues.append("resource_evidence")
    stats["verdict"] = "pending" if done is None else "review" if issues else "complete"
    stats["checks"] = issues
    return stats
