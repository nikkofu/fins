"""Aggregate numeric evidence only. Never publish raw feed values or log lines."""
import datetime as dt
import json
import math
from pathlib import Path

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


def report(log):
    samples, bad = points(log)
    if not samples:
        return dict(samples=0, malformed=bad, verdict="pending")
    start = samples[0]["at"]
    end = start + DAY
    # Keep the first closing measurement, even when resuming after a gap.
    done = next((i for i,p in enumerate(samples) if p["at"]>=end), None)
    if done is not None:
        samples = samples[:done+1]
    last = samples[-1]["at"]
    gaps = [b["at"]-a["at"] for a,b in zip(samples,samples[1:])]
    def bins(width, key=None):
        return len({int((p["at"]-start)//width) for p in samples
                    if start<=p["at"]<end and (key is None or p.get(key) is True)})
    elapsed = max(0,min(DAY,last-start))
    minutes = bins(60)
    expected = min(1440,int(elapsed//60)+1)
    runs = []
    for path in sorted(log.parent.glob("????????-health.jsonl")):
        for row in records(path):
            try:
                stamp = dt.datetime.fromisoformat(row["at"]).timestamp()
            except (KeyError, ValueError, TypeError, OverflowError):
                bad += 1
                continue
            if start<=stamp<=min(last,end):
                if isinstance(row.get("success"),bool) and number(row.get("requests")):
                    runs.append(row)
                else:
                    bad += 1
    def values(k):
        return [r[k] for r in runs if number(r.get(k))]
    durations = sorted(values("elapsed_ms"))
    segments = []
    for row in runs:
        pid, rss = row.get("pid"), row.get("rss_kib")
        if number(pid) and number(rss):
            if not segments or pid!=segments[-1][0]:
                segments.append((pid,[]))
            segments[-1][1].append(rss)
    # Historical logs with no PID must not be interpreted as a single process.
    rss = values("rss_kib")
    stats = dict(duration_s=int(elapsed), samples=len(samples), minutes=minutes,
        minutes_expected=expected, missing_minutes=max(0,expected-minutes),
        max_gap_s=round(max(gaps,default=0)), clock_reversals=sum(x<0 for x in gaps),
        offline=sum(not p["online"] for p in samples), overdue=sum(bool(p.get("late")) for p in samples),
        mock_hours=bins(3600,"mock_ok"), browser_hours=bins(3600,"browser_ok"),
        browser_failures=sum(p.get("browser_ok") is False for p in samples),
        mock_failures=sum(p.get("mock_ok") is False for p in samples),
        browser_peak_kib=max((p["browser_kib"] for p in samples if number(p.get("browser_kib"))),default=None),
        cycles=len(runs),failed=sum(not r["success"] for r in runs),requests=sum(values("requests")),
        degraded=sum(r.get("degraded") is True for r in runs),
        elapsed_p95_ms=durations[math.ceil(.95*len(durations))-1] if durations else None,
        rss_start_kib=rss[0] if rss else None,rss_end_kib=rss[-1] if rss else None,
        rss_peak_kib=max(rss,default=None),segments=len(segments),
        segment_delta_kib=[v[-1]-v[0] for _,v in segments if len(v)>1],
        history_peak_bytes=max(values("history_bytes"),default=None),
        cli_peak_kib=max(values("cli_peak_kib"),default=None),malformed=bad)
    issues = [k for k in ("missing_minutes","clock_reversals","offline","overdue","browser_failures",
              "mock_failures","failed","degraded","malformed") if stats[k]]
    if stats["browser_hours"]<24 or stats["mock_hours"]<24:
        issues.append("hourly_coverage")
    if not runs or not stats["segment_delta_kib"] or not stats["browser_peak_kib"] or not stats["cli_peak_kib"]:
        issues.append("resource_evidence")
    stats["verdict"] = "pending" if done is None else "review" if issues else "complete"
    stats["checks"] = issues
    return stats
