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
    if len(result) > (300 if daily else 240):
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


def query(kind, code, day):
    sys.path.insert(0, os.getcwd())
    from tdxaidata import tqs
    if kind in ("day", "minute"):
        daily = kind == "day"
        # The public tabular helper omits Date and Time without pandas.
        data = tqs._clean(tqs._tdx().get_his_dats(code, "", "", "1d" if daily else "1m",
                                                  "none", 300 if daily else 240))
        return bars(data, day, daily)
    if kind == "ticks":
        return trades(tqs.get_tick_data(code,day,0,0))
    if kind == "flows":
        return flow_shares(tqs.get_exmin_data(code,0))
    if kind == "groups":
        return [[x["BlockType"], x["BlockName"]] for x in tqs.get_relation(code)
                if x["BlockType"] in ("行业","概念","地区","风格")][:100]
    raise ValueError()


def run(kind, code):
    if kind not in ("day","minute","ticks","groups","flows") or not re.fullmatch(r"[0-9]{6}\.(SH|SZ|BJ)",code):
        raise ValueError()
    if code not in tomllib.loads(Path('fins.toml').read_text())["symbols"]:
        raise ValueError()
    from tdx_bridge import private_sdk
    day = dt.datetime.now(SH).strftime("%Y%m%d")
    with private_sdk() as folder:
        subprocess.run([sys.executable, "-I", str(Path(__file__).resolve()), "worker", kind, code, day],
                       cwd=folder, env={"HOME":folder,"TMPDIR":folder,"PATH":"/usr/bin:/bin"},
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=14, check=True)
        p=Path(folder)/'result.json'
        if p.is_symlink() or p.stat().st_size > 131072:
            raise ValueError()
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
