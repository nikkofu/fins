"""Optional, one-shot A-share daily cross-check. No credentials or LLM calls."""
import argparse
import csv
import datetime as dt
from decimal import Decimal, InvalidOperation
import fcntl
import io
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import tomllib
from zoneinfo import ZoneInfo

SH=ZoneInfo("Asia/Shanghai")
TIERS={"super_large":"超大单","large":"大单","medium":"中单","small":"小单"}
SOURCE="AkShare / 东方财富"
ROOT=Path(__file__).resolve().parents[1]
STATE=ROOT/"state"


def atomic(path,text):
    with tempfile.NamedTemporaryFile(dir=path.parent,mode="w",encoding="utf8",delete=False) as stream:
        stream.write(text)
    os.replace(stream.name,path)


def close_evidence(checked,symbols):
    """One self-contained local snapshot. Never stitch dates or quotes across files."""
    if checked.tzinfo is None:return None
    checked=checked.astimezone(SH)
    day=checked.strftime("%Y%m%d")
    if checked.hour<15:return None
    for suffix,kind in (("-close","archive"),("","latest")):
        path=STATE/f"{day}{suffix}.json"
        try:
            if path.is_symlink() or not path.is_file() or path.stat().st_size>4_194_304:continue
            data=json.loads(path.read_text())
            plan=data["plan"]
            if plan["day"]!=day or plan["confirmed"] is not True or plan["open"] is not True:
                continue
            capture=dt.datetime.fromisoformat(data["captured"])
            if capture.tzinfo is None or capture>checked:continue
            capture=capture.astimezone(SH)
            if capture.date()!=checked.date() or capture.hour<15:continue
            inputs=data if suffix else data["inputs"]
            calendar=inputs["calendar"] if suffix else inputs["calendar"]["item"]
            available={r["date"] for r in calendar}
            if not all(re.fullmatch("[0-9]{8}",v) for v in available):continue
            for session in available:
                dt.date.fromisoformat(session)
            if day not in available or plan["next"]!=min(d for d in available if d>day):continue
            quotes=inputs["quotes"]["item"]
            if len(quotes)!=len(symbols) or {row["thscode"] for row in quotes}!=set(symbols):
                continue
            valid=True
            for row in quotes:
                at=row["asof"]
                if type(at) is not int:valid=False;break
                stamp=dt.datetime.fromtimestamp(at/1000,SH)
                values=[row[key] for key in ("last_price","high_price","low_price","volume","price_change_ratio_pct")]
                price,high,low,volume,_=values
                if (stamp.date()!=checked.date() or stamp.hour<15 or
                        stamp>capture+dt.timedelta(seconds=10) or
                        any(type(v) not in (int,float) or not math.isfinite(v) for v in values)
                        or not 0<low<=price<=high or volume<=0):
                    valid=False
                    break
            if (valid and type(inputs["quotes"]["timestamp"]) is int
                    and inputs["quotes"]["timestamp"]==min(r["asof"] for r in quotes)):
                return {"kind":kind,"captured":capture.isoformat(),"next":plan["next"]}
        except (OSError,ValueError,KeyError,TypeError,OverflowError,AttributeError):
            continue
    return None


def closed_day(checked,symbols):
    return close_evidence(checked,symbols) is not None


def validate_bars(rows,today):
    by_day={}
    for row in rows:
        day=dt.date.fromisoformat(str(row[0]))
        if day>=today:
            continue
        o,h,l,c,v=map(float,row[1:])
        if not all(map(math.isfinite,[o,h,l,c,v])) or not (0<l<=min(o,c)<=max(o,c)<=h and v>0):
            continue
        if day in by_day:
            raise ValueError("duplicate")
        by_day[day]=[int(dt.datetime.combine(day,dt.time(),SH).timestamp()*1000),o,h,l,c,v]
    if not by_day:
        raise ValueError("empty")
    return [by_day[k] for k in sorted(by_day)]


def worker(provider,symbol,exclusive_end):
    code,market=symbol.lower().split(".")
    start=exclusive_end-dt.timedelta(days=400)
    end=exclusive_end-dt.timedelta(days=1)
    if provider=="baostock":
        import baostock as bs
        if bs.login().error_code!="0":
            raise RuntimeError("login")
        try:
            r=bs.query_history_k_data_plus(market+"."+code,"date,open,high,low,close,volume",
                start_date=str(start),end_date=str(end),frequency="d",adjustflag="3")
            rows=[]
            while r.error_code=="0" and r.next():
                rows.append(r.get_row_data())
            if r.error_code!="0":
                raise RuntimeError("incomplete")
            return validate_bars(rows,exclusive_end)
        finally:
            bs.logout()
    import akshare as ak
    if provider=="tencent":
        frame=ak.stock_zh_a_hist_tx(symbol=market+code,start_date=str(start),end_date=str(end),adjust="")
        return validate_bars(frame[["date","open","high","low","close","volume"]].values.tolist(),exclusive_end)
    if provider!="eastmoney":
        raise ValueError("unsupported")
    frame=ak.stock_fund_flow_individual_hist_em(symbol=code,market=market)
    return flow_rows(frame.to_dict(orient="records"),exclusive_end)


def flow_rows(records,today):
    def money(value):
        if value is None:
            return None
        number=float(value)
        if math.isnan(number):
            return None
        if not math.isfinite(number) or abs(number)>1e15:
            raise ValueError("invalid amount")
        return number
    data={}
    for row in records:
        date=row.get("日期")
        if type(date) is not dt.date or date>=today:
            continue
        main=money(row["主力净流入-净额"])
        if main is None:
            continue
        if date in data:
            raise ValueError("duplicate date")
        levels={key:money(row.get(label+"净流入-净额")) for key,label in TIERS.items()}
        data[date]={"main":main,"levels":levels}
    return {str(d):data[d] for d in sorted(data)[-10:]}


def request(source,symbol,exclusive_end):
    try:
        result=subprocess.run([sys.executable,"-I",__file__,"--worker",source,symbol,str(exclusive_end)],
             capture_output=True,text=True,timeout=40,check=True)
        return json.loads(result.stdout.splitlines()[-1])
    except subprocess.TimeoutExpired:
        return {"error":"timeout"}
    except (subprocess.SubprocessError,ValueError,IndexError):
        return {"error":"unavailable"}


def merge_flow(series):
    available=[max(data) for data in series.values() if data]
    if not available:
        return None,None
    day=max(available)
    out=io.StringIO()
    writer=csv.writer(out)
    writer.writerow(["source","thscode","asof","main_net_yuan"])
    for symbol,data in series.items():
        selected=data.get(day)
        writer.writerow([SOURCE,symbol,day,selected.get("main") if isinstance(selected,dict) else selected])
    return day,out.getvalue()


def level_file(series,day):
    out=io.StringIO()
    writer=csv.writer(out)
    writer.writerow(["source","thscode","asof","tier","inflow_yuan","outflow_yuan","net_yuan"])
    count=0
    for symbol,history in series.items():
        values=history.get(day,{})
        for tier in TIERS:
            net=values.get("levels",{}).get(tier) if isinstance(values,dict) else None
            if net is not None:
                writer.writerow([SOURCE,symbol,day,tier,None,None,net])
                count+=1
    return count,out.getvalue()


def index_bars(bars,*,allow_zero=False):
    """Compare Shanghai session dates, not the provider's time of day."""
    indexed={}
    previous=None
    for row in bars:
        if (not isinstance(row,(list,tuple)) or len(row)!=6 or
                not all(type(n) in (int,float) and math.isfinite(n) for n in row)):
            raise ValueError("invalid bar")
        ms,o,h,l,c,volume=row
        if not (0<ms<1e14 and int(ms)==ms and 0<l<=min(o,c)<=max(o,c)<=h
                and (volume>=0 if allow_zero else volume>0)):
            raise ValueError("invalid bar")
        day=dt.datetime.fromtimestamp(ms/1000,SH).date()
        if previous and previous>=day:
            raise ValueError("ambiguous date")
        indexed[day]=row
        previous=day
    return indexed


def compare(bars,primary):
    reference=index_bars(primary,allow_zero=True)
    candidate=index_bars(bars)
    shared=reference.keys() & candidate.keys()
    def conflict(day):
        return any(abs(reference[day][i]-candidate[day][i])>.010001 for i in (1,2,3,4))
    mismatches=sum(conflict(day) for day in shared)
    return dict(overlap=len(shared),mismatches=mismatches,
                matched_day=str(max(shared)) if shared and not mismatches else None,
                last_day=str(max(candidate)))


def daily_cache(path):
    if not path.exists():return {}
    if path.is_symlink() or not path.is_file() or path.stat().st_size>4_194_304:
        raise ValueError("invalid daily cache")
    store=json.loads(path.read_text())
    if not isinstance(store,dict) or not isinstance(store.get("data"),dict):
        raise ValueError("invalid daily cache")
    return store


def daily_candidate(row,checked,exclusive_end,primary):
    if not isinstance(row,dict) or row.get("source") not in ("tencent","baostock"):
        raise ValueError("unavailable")
    stamp=dt.datetime.fromisoformat(row["checked"])
    if stamp.tzinfo is None or stamp>checked:raise ValueError("invalid cache time")
    bars=row["bars"]
    metrics=compare(bars,primary)
    final=dt.date.fromisoformat(metrics["last_day"])
    if (final>=exclusive_end or (checked.date()-final).days>10 or metrics["mismatches"]
            or final>stamp.astimezone(SH).date()
            or (final==stamp.astimezone(SH).date() and stamp.astimezone(SH).hour<15)):
        raise ValueError("stale_or_conflict")
    return dict(source=row["source"],bars=bars,checked=row["checked"],**metrics)


def fetch_daily(symbols,checked,exclusive_end,primary,meta):
    path=STATE/"supplement-daily.json"
    try:
        prior=daily_cache(path)
    except (OSError,ValueError):
        meta["errors"].append(["daily","invalid_cache"])
        return
    output={}
    attempts={}
    today=checked.astimezone(SH).date()
    same_day=meta.get("close_verified") is True and exclusive_end==today+dt.timedelta(days=1)
    for symbol in symbols:
        reference=primary.get(symbol,[])
        previous=prior.get("data",{}).get(symbol)
        old=None
        errors=[]
        if previous is not None:
            try:
                if not isinstance(previous,dict):raise ValueError("invalid cache")
                previous.setdefault("checked",prior.get("checked"))
                old=daily_candidate(previous,checked,exclusive_end,reference)
            except (ValueError,KeyError,TypeError,OverflowError,OSError):
                errors.append("invalid_cache")
        best=old
        observed={}
        checks={}
        for source in ("tencent","baostock"):
            response=request(source,symbol,exclusive_end)
            # Local completion time only. The provider did not supply a ready time.
            finished=dt.datetime.now(SH)
            checks[source]={"finished":finished.isoformat(),"last_day":None,"days_behind":None}
            if not isinstance(response,list) or not response:
                reason=response.get("error","empty") if isinstance(response,dict) else "empty"
            else:
                try:
                    candidate=daily_candidate(dict(source=source,bars=response,checked=meta["checked"]),
                                              checked,exclusive_end,reference)
                    observed[source]=candidate["last_day"]
                    checks[source]["last_day"]=candidate["last_day"]
                    if same_day:
                        checks[source]["days_behind"]=(today-dt.date.fromisoformat(candidate["last_day"])).days
                    # A valid prior-day response can still lag today's verified
                    # close. Keep it as an option while consulting the next source.
                    rank=(candidate["last_day"],len(response))
                    prior_rank=(best["last_day"],len(best["bars"])) if best else None
                    if prior_rank and (rank<prior_rank or (rank==prior_rank and best is not old)):
                        reason="kept_better_cache" if best is old else "kept_preferred_series"
                    else:
                        best=candidate
                        if not same_day or candidate["last_day"]==str(today):
                            break
                        reason="missing_close_day"
                except (KeyError,ValueError,TypeError,OverflowError,OSError):
                    reason="stale_or_conflict"
            errors.append(reason)
            meta["errors"].append([symbol,source,reason])
        attempts[symbol]={"checks":checks,"checked":meta["checked"],"retained":best is not None and best is old,
                          "issues":errors,"observed":observed,
                          "target":str(today) if same_day else None}
        if best is not None:
            output[symbol]=best
            meta["days"][symbol]={k:v for k,v in best.items() if k!="bars"}
            meta["days"][symbol]["retained"]=best is old
        time.sleep(1)
    if output:
        atomic(path,json.dumps(dict(checked=meta["checked"],data=output),allow_nan=False))
    meta["daily_checks"]=attempts
    atomic(STATE/"supplement-daily-status.json",json.dumps(attempts))


def read_flows(symbols):
    """Load only our own same-source daily files. Never merge personal inputs."""
    path=STATE/"supplement-flows.csv"
    tiers=STATE/"supplement-flow-levels.csv"
    series={s:{} for s in symbols}
    pair=STATE/"supplement-flow-pair.json"
    if pair.exists() or pair.is_symlink():
        if not pair.is_file() or pair.is_symlink() or pair.stat().st_size>65536:
            raise ValueError("invalid pair")
        payload=json.loads(pair.read_text())
        if not isinstance(payload,dict) or not isinstance(payload.get("main"),str):
            raise ValueError("invalid pair")
    elif not path.exists():
        return series,None
    else:
        payload=None

    def records(p):
        if payload is not None:
            content=payload["main" if p==path else "tiers"]
            if p==tiers and content is None:return []
        else:
            if not p.is_file() or p.is_symlink() or p.stat().st_size>65536:
                raise ValueError("bad flow file")
            content=p.read_text(encoding="utf-8-sig")
        expected=["source","thscode","asof"]+(["main_net_yuan"] if p==path else
                       ["tier","inflow_yuan","outflow_yuan","net_yuan"])
        reader=csv.DictReader(io.StringIO(content),strict=True)
        if reader.fieldnames!=expected:raise ValueError("unexpected columns")
        data=list(reader)
        if not data or any(None in row or None in row.values() for row in data):
            raise ValueError("invalid cached records")
        return data

    def money(value):
        x=float(value)
        try:
            if not math.isfinite(x) or abs(x)>1e15 or Decimal(str(x))!=Decimal(value):
                raise ValueError("invalid money")
        except InvalidOperation as error:
            raise ValueError("invalid decimal") from error
        return x

    day=None
    seen=set()
    complete=set()
    for row in records(path):
        name=row["thscode"]
        if row["source"]!=SOURCE or name in seen:
            raise ValueError("conflicting observations")
        seen.add(name)
        current=dt.date.fromisoformat(row["asof"]).isoformat()
        if day and current!=day:
            raise ValueError("mixed dates")
        day=current
        if row["main_net_yuan"]:
            value=money(row["main_net_yuan"])
            complete.add(name)
            if name in series:
                series[name][day]={"main":value,"levels":{}}
    if day and (payload is not None or tiers.is_file()):
        present=set()
        for row in records(tiers):
            name=row["thscode"]
            tier=row["tier"]
            if (row["source"]!=SOURCE or row["asof"]!=day or name not in complete
                    or tier not in TIERS or (name,tier) in present
                    or row["inflow_yuan"] or row["outflow_yuan"] or not row["net_yuan"]):
                raise ValueError("invalid tier or snapshot")
            present.add((name,tier))
            amount=money(row["net_yuan"])
            if name in series:
                series[name][day]["levels"][tier]=amount
    return series,day


def fill_missing(series,day,fetched,errors=None):
    """Within one session keep fields from an earlier request only for the same snapshot."""
    filled=0
    for symbol,history in fetched.items():
        if day not in history:
            continue
        incoming=history[day]
        old=series[symbol].get(day)
        if old is None:
            series[symbol][day]=incoming
            filled+=1
            continue
        # Either a changed total or a changed known tier marks a different revision.
        revised=old["main"]!=incoming["main"] or any(
            incoming["levels"].get(k) is not None and incoming["levels"][k]!=amount
            for k,amount in old["levels"].items())
        if revised:
            if all(incoming["levels"].get(k) is not None for k in old["levels"]):
                series[symbol][day]=incoming
                filled+=1
            elif errors is not None:
                errors.append([symbol,"eastmoney","partial_revision"])
            continue
        for k,amount in incoming["levels"].items():
            if k in TIERS and amount is not None and old["levels"].get(k)!=amount:
                old["levels"][k]=amount
                filled+=1
    return filled


# One provider-wide limit across ordinary refresh and missing-only fills.
# The numeric file stays readable by older Rust clients. On an interrupted
# write honor the later deadline; never use a diagnostic refresh to reset it.
BACKOFF_HOURS=(1,2,4,8,16,24)


def flow_limit():
    epoch=STATE/"eastmoney.cooldown"
    history=STATE/"eastmoney-backoff.json"
    deadline=0.
    if epoch.exists() or epoch.is_symlink():
        if epoch.is_symlink() or not epoch.is_file() or epoch.stat().st_size>64:
            raise ValueError("invalid numeric cooldown")
        deadline=float(epoch.read_text())
        if not math.isfinite(deadline) or deadline<0:
            raise ValueError("invalid deadline")
        dt.datetime.fromtimestamp(deadline,SH)
    if not (history.exists() or history.is_symlink()):
        # Old clients recorded at most one observable limit. Never reconstruct
        # an earlier streak from a persisted deadline alone.
        status=STATE/"supplement-flow-status.json"
        try:
            if deadline and status.is_file() and not status.is_symlink() and status.stat().st_size<=65536:
                prior=json.loads(status.read_text())
                requested=dt.datetime.fromisoformat(prior["last_requested"])
                limited=("Push2RateLimitError" in prior["issues"] or
                         ("cooldown" in prior["issues"] and prior.get("backoff_level")==1))
                if (requested.tzinfo and limited and 3600<=deadline-requested.timestamp()<=3660):
                    return deadline,1
        except (KeyError,ValueError,TypeError,OverflowError,OSError,RecursionError):
            pass
        return deadline,0
    if history.is_symlink() or not history.is_file() or history.stat().st_size>1024:
        raise ValueError("invalid cooldown state")
    value=json.loads(history.read_text())
    if not isinstance(value,dict) or set(value)!={"backoff_level","until"}:
        raise ValueError("invalid cooldown state")
    streak,until=value["backoff_level"],value["until"]
    if (type(streak) is not int or not 0<=streak<=len(BACKOFF_HOURS)
            or type(until) not in (int,float) or not math.isfinite(until) or until<0
            or (streak and not until)):
        raise ValueError("invalid cooldown state")
    dt.datetime.fromtimestamp(until,SH)
    return max(deadline,until),streak


def save_limit(until,streak):
    # A stricter restriction is persisted before updating the compatibility mirror.
    atomic(STATE/"eastmoney-backoff.json",json.dumps(dict(until=until,backoff_level=streak)))
    atomic(STATE/"eastmoney.cooldown",str(until))


def fetch_flow(mode,symbols,exclusive_end,meta):
    meta["attempts"]=0
    try:
        boundary,streak=flow_limit()
    except (ValueError,OSError,OverflowError,RecursionError):
        meta["errors"].append(["eastmoney","invalid_cooldown"])
        return
    meta["backoff_level"]=streak
    if boundary>time.time():
        meta["cooldown_until"]=dt.datetime.fromtimestamp(boundary,SH).isoformat()
        meta["errors"].append(["eastmoney","cooldown"])
        return
    try:
        existing,previous=read_flows(symbols)
    except (KeyError,ValueError,TypeError,OSError,csv.Error):
        meta["errors"].append(["eastmoney","invalid_cache"])
        return
    missing=[s for s in symbols if not existing[s]]
    incomplete=[s for s in symbols if existing[s] and len(existing[s][previous]["levels"])<len(TIERS)]
    wanted=[*missing,*incomplete]
    if mode=="fill" and not previous:
        meta["errors"].append(["eastmoney","no_target_date"])
        return
    if previous and dt.date.fromisoformat(previous)>=exclusive_end:
        meta["errors"].append(["eastmoney","unverified_cache_date"])
        return
    order=wanted if mode=="fill" else wanted+[s for s in symbols if s not in wanted]
    results={s:{} for s in symbols}
    for name in order:
        if meta["attempts"]:time.sleep(5)
        meta["attempts"]+=1
        meta["last_requested"]=dt.datetime.now(SH).isoformat()
        value=request("eastmoney",name,exclusive_end)
        if not value or "error" in value:
            error=value.get("error","empty") if value else "empty"
            meta["errors"].append([name,"eastmoney",error])
            if error in ("Push2RateLimitError","timeout","unavailable","ConnectionError"):
                if error=="Push2RateLimitError":
                    streak=min(streak+1,len(BACKOFF_HOURS))
                hours=BACKOFF_HOURS[streak-1] if streak else 1
                until=time.time()+hours*3600
                save_limit(until,streak)
                meta["backoff_level"]=streak
                meta["cooldown_until"]=dt.datetime.fromtimestamp(until,SH).isoformat()
                break
        elif mode=="fill" and previous not in value:
            meta["errors"].append([name,"eastmoney","missing_target_date"])
        else:
            results[name]=value
    target=previous if mode=="fill" else max((max(h) for h in results.values() if h),default=None)
    if not target:
        return
    if previous and target<previous:
        meta["errors"].append(["eastmoney","kept_newer_cache"])
        return
    merged=existing if target==previous else {s:{} for s in symbols}
    changed=fill_missing(merged,target,results,meta["errors"])
    if order and not any(target in h for h in results.values()):
        return
    day,text=merge_flow(merged)
    if day!=target or not text:
        meta["errors"].append(["eastmoney","missing_target_date"])
        return
    count,details=level_file(merged,day)
    coverage=sum(day in h for h in merged.values())
    meta["flow"]=dict(day=day,covered=coverage,total=len(symbols),net_cells=count,
                      expected_cells=len(symbols)*len(TIERS),changed=changed)
    def reset_limit():
        if meta["attempts"] and not any("eastmoney" in e for e in meta["errors"]) and boundary:
            save_limit(0,0)
            meta["backoff_level"]=0
    if not changed:
        reset_limit()
        return
    # An atomic canonical pair is the source of truth. CSVs remain compatible with old clients.
    path=STATE/"supplement-flows.csv"
    tiers=STATE/"supplement-flow-levels.csv"
    archive=STATE/"flow-archive"
    archive.mkdir(exist_ok=True)
    if previous and previous!=day:
        # Recover both mirrors from the same canonical snapshot, even if a previous
        # run ended between the two compatibility CSV writes.
        pair=STATE/"supplement-flow-pair.json"
        if pair.is_file():
            payload=json.loads(pair.read_text())
            archived_main,archived_tiers=payload["main"],payload["tiers"]
        else:
            archived_main=path.read_text()
            archived_tiers=tiers.read_text() if tiers.is_file() else None
        atomic(archive/f"{previous}-main.csv",archived_main)
        if archived_tiers:atomic(archive/f"{previous}-levels.csv",archived_tiers)
    atomic(STATE/"supplement-flow-pair.json",json.dumps({"main":text,"tiers":details if count else None}))
    if count:atomic(tiers,details)
    elif tiers.exists():tiers.unlink()
    atomic(path,text)
    reset_limit()


def refresh(mode,symbols):
    checked=dt.datetime.now(SH)
    full=STATE/"history.json"
    primary=json.loads(full.read_text()) if mode in ("daily","all") and full.exists() else {}
    close=close_evidence(checked,symbols)
    closed=close is not None
    exclusive_end=checked.date()+dt.timedelta(days=int(closed))
    meta={"checked":checked.isoformat(),"days":{},"errors":[],"close_verified":closed,"close_evidence":close,
          "latest_allowed":str(exclusive_end-dt.timedelta(days=1))}
    if mode in ("daily","all"):
        fetch_daily(symbols,checked,exclusive_end,primary,meta)
    if mode in ("flow","fill","all"):
        fetch_flow(mode,symbols,exclusive_end,meta)
        path=STATE/"supplement-flow-status.json"
        requested=meta.get("last_requested")
        if requested is None:
            try:
                if not path.is_symlink() and path.is_file() and path.stat().st_size<=65536:
                    prior=json.loads(path.read_text())
                    requested=prior.get("last_requested")
            except (OSError,ValueError,TypeError,AttributeError):pass
        status={"checked":meta["checked"],"latest_allowed":meta["latest_allowed"],
            "attempts":meta["attempts"],"last_requested":requested,
            "backoff_level":meta.get("backoff_level"),"cooldown_until":meta.get("cooldown_until"),
            "close_verified":closed,"close_evidence":close,"result":meta.get("flow"),
            "issues":[e[-1] for e in meta["errors"] if "eastmoney" in e]}
        atomic(path,json.dumps(status))
    atomic(STATE/"supplement-status.json",json.dumps(meta))
    return meta


if __name__=="__main__":
    os.umask(0o077)
    os.environ.pop("FUYAO_API_KEY",None)
    parser=argparse.ArgumentParser()
    parser.add_argument("--worker",nargs=3)
    parser.add_argument("mode",nargs="?",choices=["flow","fill","daily","all"],default="daily")
    args=parser.parse_args()
    if args.worker:
        try:
            source,symbol,boundary=args.worker
            data=worker(source,symbol,dt.date.fromisoformat(boundary))
        except Exception as exc:
            data={"error":type(exc).__name__}
        print(json.dumps(data,allow_nan=False))
    else:
        symbols=tomllib.loads((ROOT/"fins.toml").read_text())["symbols"]
        if not 1<=len(symbols)<=20 or len(set(symbols))!=len(symbols) or not all(re.fullmatch(r"[0-9]{6}\.(SH|SZ|BJ)",s) for s in symbols):
            raise SystemExit("自选代码无效")
        with (STATE/"supplement.lock").open("a") as lock:
            fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
            result=refresh(args.mode,symbols)
            print(json.dumps(result,ensure_ascii=False,indent=2))
            if result["errors"]:sys.exit(2)
