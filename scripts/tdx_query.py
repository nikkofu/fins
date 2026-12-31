"""Isolated, read-only queries for the selected watchlist symbol."""
import datetime as dt
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tdx_bridge import SH
import stock_profile


def bars(data, day, daily):
    keys = ("Date", "Time", "Open", "High", "Low", "Close", "Volume")
    if "Value" in data:
        data = data["Value"]
    result = []
    for date, clock, *values in zip(*(data[k] for k in keys), strict=True):
        if str(date) > day or (not daily and str(date) != day):
            continue
        stamp = dt.datetime.strptime(str(date) + str(clock).zfill(6), "%Y%m%d%H%M%S").replace(tzinfo=SH)
        if not daily and (stamp.second or not (930 < stamp.hour*100+stamp.minute <= 1130 or 1300 < stamp.hour*100+stamp.minute <= 1500)):
            raise ValueError()
        ms = int(stamp.timestamp()*1000)
        o, h, low, c, v = map(float, values)
        if not all(math.isfinite(x) for x in (o,h,low,c,v)) or not (0 < low <= min(o,c) <= max(o,c) <= h) or v < 0:
            raise ValueError()
        if result and ms <= result[-1][0]:
            raise ValueError()
        result.append([ms, o, h, low, c, v])
    if len(result) > (301 if daily else 240):
        raise ValueError()
    return result


def trades(data):
    result = []
    for clock, price, lots, flag in zip(*(data[k] for k in ("Time","Price","Volume","BSFlag")),strict=True):
        if str(flag) not in {"0","1","2"}:
            continue
        at = dt.datetime.strptime(str(clock).zfill(6), "%H%M%S").strftime("%H:%M:%S")
        price, lots = float(price), int(lots)
        if lots == 0:
            continue
        if not math.isfinite(price) or price <= 0 or lots <= 0 or result and at < result[-1][0]:
            raise ValueError()
        if "09:25:00" <= at <= "15:00:59":
            result.append([at,price,lots])
    return result[-200:][::-1]


def flow_shares(data):
    # Use only shares of each side. The response omits the date and the monetary
    # scale has not been confirmed. Active orders are subsets, never add them.
    levels = ("特大", "大", "中", "小")
    times = data["Time"]
    if not 1 <= len(times) <= 240:
        raise ValueError()
    last = 0
    for value in times:
        clock = dt.datetime.strptime(str(value).zfill(4), "%H%M").time()
        hm = clock.hour*100+clock.minute
        if hm <= last or not (930 < hm <= 1130 or 1300 <= hm <= 1500):
            raise ValueError()
        last = hm
    sides = []
    for side in ("买入", "卖出"):
        values = []
        for level in levels:
            series = data[level+side]
            if len(series) != len(times):
                raise ValueError()
            value = float(series[-1])
            if not math.isfinite(value) or value < 0:
                raise ValueError()
            values.append(value)
        sides.append(values)
    buy, sell = map(sum, sides)
    if not math.isfinite(buy+sell) or min(buy,sell) <= 0 or not math.isclose(buy,sell,rel_tol=0.001):
        raise ValueError()
    return [[clock.strftime("%H:%M"), level+"单", 100*b/buy, 100*s/sell]
            for level,b,s in zip(levels,*sides,strict=True)]


def dated_flows(records, history, now):
    """Reconcile the documented exday amounts (万元) against unadjusted daily bars."""
    from decimal import Decimal, InvalidOperation
    history = history.get("Value", history)
    bars_by_date = {}
    for date, low, high, volume, amount in zip(*(history[k] for k in ("Date", "Low", "High", "Volume", "Amount")), strict=True):
        if str(date) in bars_by_date:
            raise ValueError()
        bars_by_date[str(date)] = (low, high, volume, amount)
    seen = set()
    checked = []
    for item in records:
        day = str(item["Date"])
        if day in seen or not re.fullmatch("[0-9]{8}",day):
            raise ValueError()
        seen.add(day)
        date = dt.datetime.strptime(day, "%Y%m%d").date()
        if date > now.date() or (date == now.date() and now.time() < dt.time(15,1)):
            continue
        try:
            low, high, vol, turnover = [Decimal(str(n)) for n in bars_by_date[day]]
            if not all(x.is_finite() and x>0 for x in (low,high,vol,turnover)):
                continue
            if not low*vol-100 <= turnover*10000 <= high*vol+100:
                continue
            matrix = item["Amo"]
            if len(matrix)!=4 or any(len(row)!=4 for row in matrix):
                continue
            # Columns 2 and 3 are active subsets, not additional transactions.
            levels = [[Decimal(str(v)) for v in row[:2]] for row in matrix]
            if not all(x.is_finite() and 0<=x<10**10 for row in levels for x in row):
                continue
            buy, sell = map(sum,zip(*levels))
            tolerance = max(Decimal("0.04"),turnover/1000)
            if min(buy,sell)<=0 or max(abs(buy-sell),abs(buy-turnover),abs(sell-turnover))>tolerance:
                continue
            amounts = [[float(a),float(b),float(a-b)] for a,b in levels]
            checked.append(dict(day=day,levels=amounts,large_net=float(sum(a-b for a,b in levels[:2]))))
        except (KeyError,ValueError,TypeError,InvalidOperation):
            continue
    return sorted(checked,key=lambda item:item["day"],reverse=True)


def study_days(minutes, calendar, flows, now):
    """Keep absent sessions as gaps and align money flows to the previous session."""
    days = [str(d) for d in calendar if dt.datetime.strptime(str(d), "%Y%m%d").date() < now.date()
            or (str(d)==now.strftime("%Y%m%d") and now.time()>=dt.time(15,1))]
    if len(days)<22 or days!=sorted(set(days)):
        raise ValueError()
    days=days[-22:]
    by_day={day:[] for day in days}
    if "Value" in minutes:
        minutes=minutes["Value"]
    fields = ("Date","Time","Open","High","Low","Close","Volume")
    for values in zip(*(minutes[k] for k in fields),strict=True):
        day=str(values[0])
        if day in by_day:
            by_day[day].append(values)
    amounts={row["day"]:row["large_net"] for row in flows}
    result=[]
    for prev, day in zip(days,days[1:]):
        raw=by_day[day]
        try:
            series=bars(dict(zip(fields,zip(*raw))),day,False) if raw else []
        except (ValueError,TypeError,OverflowError):
            series=[]
        result.append(dict(day=day,previous=prev,prior_net=amounts.get(prev),bars=series))
    return result


def study(tqs,code):
    now=dt.datetime.now(SH)
    dates=tqs.get_trading_dates(code[-2:],(now.date()-dt.timedelta(days=75)).strftime("%Y%m%d"),now.strftime("%Y%m%d"))
    minutes=tqs._clean(tqs._tdx().get_his_dats(code,"","","1m","none",5520))
    try:
        records=tqs.get_exday_data(code,26)
        history=tqs._clean(tqs._tdx().get_his_dats(code,"","","1d","none",26))
        flows=dated_flows(records,history,now)
    except (KeyError,ValueError,TypeError,AttributeError):
        flows=[]
    return study_days(minutes,dates,flows,now)


def completed_daily(history, now):
    # Exclude the current provisional daily candle, including pre-open zero-volume placeholders.
    cutoff=now.date() if now.time()>=dt.time(15,1) else now.date()-dt.timedelta(days=1)
    return bars(history,cutoff.strftime("%Y%m%d"),True)[-300:]


def profile(tqs,code,day):
    now=dt.datetime.now(SH)
    parts={}
    def attempt(key,fn):
        try:
            result=fn()
            if result:
                parts[key]=result
        except (ValueError,TypeError,AttributeError,KeyError,IndexError,OverflowError):
            pass
    history=tqs._clean(tqs._tdx().get_his_dats(code,"","","1d","none",301))
    attempt("day",lambda:completed_daily(history,now))
    minutes=tqs._clean(tqs._tdx().get_his_dats(code,"","","1m","none",5520))
    if now.time()<dt.time(9,30) and isinstance(minutes,dict):
        dates=minutes.get("Value",minutes).get("Date",[])
        day=max((str(d) for d in dates if str(d)<day),default=day)
    attempt("minute",lambda:bars(minutes,day,False))
    attempt("groups",lambda:query("groups",code,day))
    attempt("dated",lambda:dated_flows(tqs.get_exday_data(code,26),history,now))
    attempt("study",lambda:study_days(minutes,tqs.get_trading_dates(code[-2:],
        (now.date()-dt.timedelta(days=75)).strftime("%Y%m%d"),day),parts.get("dated",[]),now))
    if "dated" in parts:
        parts["dated"]=parts["dated"][:20]
    attempt("ticks",lambda:query("ticks",code,day))
    parts["tick_day"]=day
    attempt("flows",lambda:query("flows",code,day))
    return parts


def query(kind, code, day):
    sys.path.insert(0, os.getcwd())
    from tdxaidata import tqs
    if kind=="profile":
        return profile(tqs,code,day)
    if kind=="study":
        return study(tqs,code)
    if kind in ("day", "minute"):
        daily = kind == "day"
        # The public tabular helper omits Date and Time without pandas.
        data = tqs._clean(tqs._tdx().get_his_dats(code, "", "", "1d" if daily else "1m",
                                                  "none", 301 if daily else 240))
        return completed_daily(data,dt.datetime.now(SH)) if daily else bars(data,day,False)
    if kind == "dated":
        records = tqs.get_exday_data(code, 21)
        history = tqs._clean(tqs._tdx().get_his_dats(code, "", "", "1d", "none", 21))
        return dated_flows(records,history,dt.datetime.now(SH))[:20]
    if kind == "ticks":
        return trades(tqs.get_tick_data(code,day,0,0))
    if kind == "flows":
        return flow_shares(tqs.get_exmin_data(code,0))
    if kind == "groups":
        return [[x["BlockType"], x["BlockName"]] for x in tqs.get_relation(code)
                if x["BlockType"] in ("行业","概念","地区","风格")][:100]
    raise ValueError()


def run(kind, code):
    if kind not in ("day","minute","ticks","groups","flows","dated","study","profile") or not re.fullmatch(r"[0-9]{6}\.(SH|SZ|BJ)",code):
        raise ValueError()
    if code not in tomllib.loads(Path('fins.toml').read_text())["symbols"]:
        raise ValueError()
    from tdx_bridge import private_sdk
    started=dt.datetime.now(SH)
    day=started.strftime("%Y%m%d")
    if kind!="profile":
        value=stock_profile.cached(code,kind,started)
        if value:
            if kind=="ticks":
                doc=stock_profile.read(code)
                tick_day=doc.get("tick_day",doc["updated"]["ticks"][:10].replace("-",""))
                value=[row+[tick_day] for row in value]
            print(json.dumps(value,ensure_ascii=False,allow_nan=False))
            return
    with private_sdk() as folder:
        subprocess.run([sys.executable, "-I", str(Path(__file__).resolve()), "worker", kind, code, day],
                       cwd=folder, env={"HOME":folder,"TMPDIR":folder,"PATH":"/usr/bin:/bin"},
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=45 if kind=="profile" else 30 if kind=="study" else 14, check=True)
        p=Path(folder)/'result.json'
        if p.is_symlink() or p.stat().st_size > (1048576 if kind=="profile" else 524288 if kind=="study" else 131072):
            raise ValueError()
        if kind=="profile":
            print(json.dumps(stock_profile.store(code,json.loads(p.read_text()),started)))
        elif kind=="ticks":
            print(json.dumps([row+[day] for row in json.loads(p.read_text())]))
        else:
            print(p.read_text())


if __name__ == "__main__":
    try:
        if len(sys.argv) == 5 and sys.argv[1]=="worker":
            payload = query(*sys.argv[2:])
            Path("result.json").write_text(json.dumps(payload, allow_nan=False, ensure_ascii=False))
        else:
            run(*sys.argv[1:])
    except Exception:
        sys.exit("通达信查询失败")
