"""Aggregate local CLI reservations for a closed-open UTC interval without reading prompts into reports."""
import datetime as dt
import json
import math
from pathlib import Path

SH = dt.timezone(dt.timedelta(hours=8))


def count(n):
    return type(n) is int and 0 <= n < 1 << 64


def totals():
    return dict(attempts=0, completed=0, failed=0, unfinished=0, superseded=0,
                usable=0, timeouts=0, zero_receipts=0, failed_receipts=0,
                receipts=0, unknown=0, input=None, output=None, cache_reads=None, cache_receipts=0,
                token_total=None, reserved_at_end=None, unknown_reservations=0,
                charged_units=None, priced=0, peak_tokens=None, comparable=0,
                above_reserve=None, excess_tokens=None, largest_excess=None)


def accumulate(out, value, end, pending):
    out["attempts"] += 1
    if count(value.get("cost_units")):
        out["priced"] += 1
        out["charged_units"] = (out["charged_units"] or 0) + value["cost_units"]
    finished = value.get("at")
    if pending or not count(finished) or finished < value["started"] or finished >= end:
        out["unfinished"] += 1
    else:
        out["completed"] += 1
        out["failed"] += int(value.get("ok") is False)
        out["superseded"] += int(value.get("superseded") is True)
        out["timeouts"] += int(value.get("ok") is False and value.get("failure")=="timeout")
        answer=value.get("answer")
        if (value.get("ok") is True and value.get("superseded") is not True
                and not value.get("failure") and isinstance(answer,str) and answer.strip()):
            out["usable"]+=1
        usage = value.get("usage")
        if (isinstance(usage,dict) and all(count(usage.get(k)) for k in ("input","output","total"))
                and usage["total"] >= usage["input"] + usage["output"]):
            out["receipts"] += 1
            out["zero_receipts"] += int(usage["total"]==0)
            out["failed_receipts"] += int(value.get("ok") is False)
            out["peak_tokens"] = max(out["peak_tokens"] or 0,usage["total"])
            if count(value.get("reserved_tokens")):
                gap = max(0,usage["total"]-value["reserved_tokens"])
                out["comparable"] += 1
                out["above_reserve"] = (out["above_reserve"] or 0)+int(gap>0)
                out["excess_tokens"] = (out["excess_tokens"] or 0)+gap
                out["largest_excess"] = max(out["largest_excess"] or 0,gap)
            for field, key in (("input","input"),("output","output"),("token_total","total")):
                out[field] = (out[field] or 0) + usage[key]
            if count(usage.get("cached")):
                out["cache_receipts"] += 1
                out["cache_reads"] = (out["cache_reads"] or 0)+usage["cached"]
            return
    out["unknown"] += 1
    if count(value.get("reserved_tokens")):
        out["reserved_at_end"] = (out["reserved_at_end"] or 0)+value["reserved_tokens"]
    else:
        out["unknown_reservations"] += 1


def report_usage(folder: Path, start: float, end: float) -> dict:
    if not (math.isfinite(start) and math.isfinite(end) and 0 <= end-start <= 86400):
        raise ValueError("invalid observation interval")
    total = totals()
    days = []
    day = dt.datetime.fromtimestamp(start, SH).date()
    while True:
        midnight = dt.datetime.combine(day,dt.time.min,SH).timestamp()
        if midnight >= end:
            break
        name = day.strftime("%Y%m%d")
        day += dt.timedelta(days=1)
        path = folder / f"{name}-agents.json"
        item = dict(day=name, state="absent", unassigned=0, before=0, after=0, boundary=0, **totals())
        days.append(item)
        if not path.exists():
            continue
        try:
            ledger=json.loads(path.read_text(encoding="utf-8"))
            calls=ledger["calls"]
            history=ledger.get("history",[])
            pending=ledger.get("pending",{})
            if (not count(calls) or not isinstance(history,list) or not isinstance(pending,dict)
                    or calls < len(history) + len(pending)):
                raise ValueError("invalid counters")
            events=[(row["result"],None) for row in history]+list((v,k) for k,v in pending.items())
            ids=set()
            for value,pending_id in events:
                if not isinstance(value,dict) or (pending_id is not None and "call_id" in value):
                    raise ValueError("invalid record")
                if pending_id is None and "call_id" not in value:
                    continue  # Unnumbered legacy history can still carry a recorded launch time.
                key=pending_id if pending_id is not None else value["call_id"]
                if (not isinstance(key,str) or not key.isascii() or not key.isdecimal()
                        or len(key)>20 or key.startswith("0") or int(key)>calls or key in ids):
                    raise ValueError("invalid identifier")
                ids.add(key)
        except (OSError,KeyError,ValueError,TypeError,AttributeError):
            item["state"]="invalid"
            continue
        item["state"]="read"
        item["unassigned"]=calls-len(events)
        for value,pending_id in events:
            is_pending=pending_id is not None
            timestamp=value.get("started")
            if not count(timestamp) or not (midnight <= timestamp < midnight+86400):
                item["unassigned"]+=1
                continue
            # CLI ledger timestamps have whole-second resolution. Never claim
            # attribution inside a partially covered second.
            if timestamp+1<=start:
                item["before"]+=1
            elif timestamp>=end:
                item["after"]+=1
            elif timestamp<start or timestamp+1>end:
                item["boundary"]+=1
            else:
                for out in (item,total):
                    accumulate(out,value,math.floor(end),is_pending)
    return {"period_seconds":int(end-start),"days":days,"totals":total,
            "scope":"local automatic calls, by launch time",
            "attribution_complete":bool(days) and all(d["state"]=="read" and
                    not d["unassigned"] and not d["boundary"] for d in days)}
