"""Private per-stock research cache, independent of the collector's archives."""
import datetime as dt
import json
import os
from pathlib import Path
import re
import tempfile
import tomllib

ROOT=Path("state/watch")
FIELDS=("day","minute","groups","ticks","flows","dated","study")

def path_for(code):
    if not re.fullmatch(r"[0-9]{6}\.(SH|SZ|BJ)",code):
        raise ValueError()
    if ROOT.parent.is_symlink() or ROOT.is_symlink():
        raise ValueError()
    return ROOT/(code+".json")

def read(code):
    path=path_for(code)
    if path.is_symlink() or not path.is_file() or path.stat().st_size>1048576:
        return {}
    try:
        d=json.loads(path.read_text())
        return d if d.get("symbol")==code and d.get("schema")==1 else {}
    except (ValueError,AttributeError):
        return {}

def completed_session(doc, now):
    """Use an explicitly dated, complete historical series only before the open."""
    if now.time() >= dt.time(9,30):
        return None
    try:
        rows=doc["minute"]
        if len(rows)!=240:
            return None
        for i,bar in enumerate(rows):
            at=dt.datetime.fromtimestamp(bar[0]/1000,now.tzinfo)
            if i==0:
                day=at.date()
            if at.date()!=day or at.hour*60+at.minute!=(571+i if i<120 else 661+i):
                return None
        if not 0<(now.date()-day).days<=14:
            return None
        return day.strftime("%Y%m%d")
    except (ValueError,KeyError,IndexError,TypeError,OverflowError,OSError):
        return None


def cached(code,kind,now):
    d=read(code)
    if kind not in FIELDS or not d.get(kind):
        return None
    try:
        at=dt.datetime.fromisoformat(d['updated'][kind])
        previous=completed_session(d,now) if kind in ("minute","ticks") else None
        if previous and at<=now:
            if kind=="minute":
                return d[kind]
            if d.get("tick_day",at.strftime("%Y%m%d"))==previous and (at.time()>=dt.time(15,1) or at.date()==now.date()):
                return d[kind]
        if kind in ("ticks","minute") and at.time()<dt.time(9,30)<=now.time():
            return None
        if at.date()!=now.date() or at>now:
            return None
        if at.time()>=dt.time(15,1) or (now-at).total_seconds() < (10 if kind=="ticks" else 60):
            return d[kind]
    except (KeyError,ValueError,TypeError):
        return None
    return None

def store(code,parts,now):
    path=path_for(code)
    if code not in tomllib.loads(Path("fins.toml").read_text())["symbols"]:
        raise ValueError()
    ROOT.mkdir(mode=0o700,parents=True,exist_ok=True)
    data=read(code) or dict(symbol=code,schema=1,updated={})
    for key in FIELDS:
        value=parts.get(key)
        if not isinstance(value,list) or not value:
            continue
        old=data.get(key,[])
        if key=="day" and old and now.time()<dt.time(15,1):
            old=[r for r in old if dt.datetime.fromtimestamp(r[0]/1000,now.tzinfo).date()<now.date()]
        if old and key in ("day","minute") and value[-1][0]<old[-1][0]:
            continue
        if old and key=="day" and value[-1][0]==old[-1][0] and len(value)<len(old):
            continue
        if old and key=="study" and value[-1]["day"]<old[-1]["day"]:
            continue
        if old and key=="dated" and value[0]["day"]<old[0]["day"]:
            continue
        if key=="ticks":
            data["tick_day"]=parts.get("tick_day",now.strftime("%Y%m%d"))
        data[key]=value
        data["updated"][key]=now.isoformat()
    raw=json.dumps(data,ensure_ascii=False,allow_nan=False,separators=(",",":")).encode()
    if len(raw)>1048576:
        raise ValueError()
    with tempfile.NamedTemporaryFile(dir=ROOT,delete=False) as f:
        f.write(raw)
        f.flush()
        os.fsync(f.fileno())
    try:
        os.replace(f.name,path)
    finally:
        Path(f.name).unlink(missing_ok=True)
    return {k:len(parts.get(k,[])) for k in FIELDS}
