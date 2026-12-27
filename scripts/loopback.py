"""Accept only an active writer matching this working directory's saved feed."""
import datetime as dt
import fcntl
import http.client
import json
from pathlib import Path
import re

LIMIT=4_194_304
SH=dt.timezone(dt.timedelta(hours=8))


def writer(root:Path):
    path=root/"writer.lock"
    if not path.is_file() or path.is_symlink():return False
    with path.open("rb") as handle:
        try:
            fcntl.flock(handle,fcntl.LOCK_EX|fcntl.LOCK_NB)
        except BlockingIOError:
            return True
    return False


def matches(root:Path,data):
    if not isinstance(data,dict):return False
    captured=dt.datetime.fromisoformat(data["captured"])
    if captured.tzinfo is None:return False
    day=captured.astimezone(SH).strftime("%Y%m%d")
    if data["plan"]["day"]!=day or not isinstance(data["quotes"]["item"],list):return False
    path=root/(day+".json")
    if path.is_symlink() or not path.is_file():return False
    with path.open("rb") as handle:
        raw=handle.read(LIMIT+1)
    if len(raw)>LIMIT:return False
    snapshot=json.loads(raw)
    return (snapshot["captured"]==data["captured"] and snapshot["plan"]==data["plan"]
            and snapshot["inputs"]["quotes"]==data["quotes"])


def metadata(root:Path,timeout:int):
    """Do not return quotes, news, prompts, or untrusted error text."""
    conn=None
    try:
        if not writer(root):return None
        conn=http.client.HTTPConnection("127.0.0.1",17861,timeout=timeout)
        conn.request("GET","/feed",headers={"X-Fins":"desk","Connection":"close"})
        with conn.getresponse() as response:
            length=int(response.getheader("Content-Length","0"))
            if response.status!=200 or not 0<length<=LIMIT:return None
            raw=response.read(length)
            if len(raw)!=length:return None
        data=json.loads(raw)
        if not matches(root,data) or not writer(root):return None
        if (not re.fullmatch("[0-9a-f]{12}|unverified",data["build"])
                or not isinstance(data["status"],str) or type(data["due"]) is not int):
            return None
        status="已同步" if data["status"]=="已同步" else "启动中" if data["status"].startswith("启动中") else "数据降级或采集失败"
        return dict(status=status,build=data["build"],due=data["due"],size=length)
    except (OSError,http.client.HTTPException,KeyError,ValueError,TypeError,OverflowError,RecursionError):
        return None
    finally:
        if conn is not None:conn.close()
