"""Read-only TdxAiData adapter. The SDK and its token live only in a private worker."""
from contextlib import contextmanager
import datetime as dt
import hashlib
import json
import math
import os
from pathlib import Path
import queue
import time
import re
import signal
import socket
import subprocess
import sys
import tempfile
import zipfile

SH = dt.timezone(dt.timedelta(hours=8))
WHEEL = Path('state/tdx/tdxaidata-1.3.9-py3-none-any.whl')
SHA = 'd1d83de2e42070c0376d60067869ae3b38a6766e9dc684f57f67d163bc0021a4'
SOCKET = Path("state/quotes.sock")

def normalize(message, allowed, now):
    if message.get("ErrorId") != 0:
        return []
    quotes = []
    for group in message.get("ResultSets", []):
        keys = group["ColDes"]
        for fields in group["Content"]:
            row = dict(zip(keys, fields, strict=True))
            try:
                code = row["code"]
                if code not in allowed:
                    continue
                raw = str(row["refresh_time"]).zfill(6)
                if not re.fullmatch("[0-9]{6}",raw):
                    continue
                clock = dt.datetime.strptime(raw, "%H%M%S").time()
                if not (dt.time(9,30)<=clock<dt.time(11,31) or dt.time(13)<=clock<=dt.time(15)):
                    continue
                at = dt.datetime.combine(now.date(),clock,SH)
                if not -10 <= (now-at).total_seconds() < 30:
                    continue
                price,prev,opening,high,low = [float(row[k]) for k in ("price","pre_close","open","high","low")]
                volume = int(row["volume"])*100
                if not all(math.isfinite(x) and x>0 for x in [price,prev,opening,high,low]) or not low<=price<=high or not low<=opening<=high or volume<=0:
                    continue
                q = dict(provider="tdx",thscode=code,asof=int(at.timestamp()*1000),last_price=price,prev_price=prev,
                         open_price=opening,high_price=high,low_price=low,volume=volume,
                         price_change_ratio_pct=(price/prev-1)*100)
                for side in ["bid","ask"]:
                    levels=[]
                    for i in range(1,6):
                        p=float(row.get(f"{side}{i}") or 0)
                        n=int(row.get(f"{side}_vol{i}") or 0)
                        if not math.isfinite(p) or p<=0 or n<=0:
                            break
                        levels.append([p,n])
                    q[side+"s"]=levels
                for k in ("limit_up","limit_down"):
                    v=float(row.get(k) or 0)
                    if math.isfinite(v) and v>0:
                        q[k]=v
                quotes.append(q)
            except (ValueError,KeyError,TypeError,OverflowError):
                continue
    return quotes[:20]

def worker():
    sys.path.insert(0,os.getcwd())
    from tdxaidata import tqs
    with socket.socket(fileno=int(sys.argv[2])) as conn:
        conn.settimeout(10)
        request = json.loads(conn.makefile('rb').readline(1024))
        codes = request['subscribe']
        if not isinstance(codes,list) or not 1<=len(codes)<=20 or not all(re.fullmatch(r'[0-9]{6}\.(SH|SZ|BJ)',s) for s in codes):
            return
        events = queue.Queue(maxsize=64)
        def callback(text):
            try:
                batch=normalize(json.loads(text),codes,dt.datetime.now(SH))
                if batch:
                    events.put_nowait(batch)
            except (ValueError,TypeError,KeyError,queue.Full):
                return
        if not tqs.subscribe(stock_list=codes,callback=callback):
            raise SystemExit(2)
        while True:
            try:
                batch=events.get(timeout=4)
            except queue.Empty:
                batch=[]
            try:
                conn.sendall((json.dumps({"item":batch},allow_nan=False)+"\n").encode())
            except (BrokenPipeError,ConnectionResetError):
                return

def launch():
    binary=Path("target/preview/fins")
    if not binary.is_file():
        binary=Path("target/release/fins")
    if SOCKET.exists() or SOCKET.is_symlink():
        raise SystemExit("本机行情通道已占用")
    proc=subprocess.Popen([sys.executable,"-I",__file__],env={"PATH":"/usr/bin:/bin"},start_new_session=True)
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise SystemExit("通达信服务未启动")
            if SOCKET.is_socket():
                break
            time.sleep(.05)
        else:
            raise SystemExit("通达信启动超时")
        raise SystemExit(subprocess.call([binary,"tui","--tdx"],env={**os.environ,"FINS_TDX_PYTHON":sys.executable}))
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)

@contextmanager
def private_sdk():
    os.umask(0o077)
    if not WHEEL.is_file() or hashlib.sha256(WHEEL.read_bytes()).hexdigest()!=SHA:
        raise SystemExit("请安装已校验的通达信 SDK，见 docs/alerts.md")
    path=Path(".env")
    if path.is_symlink() or path.stat().st_mode & 0o077 or path.stat().st_size>65536:
        raise SystemExit("请检查 .env 权限")
    values=[v.split('=',1)[1] for v in path.read_text().splitlines() if v.startswith('TDX_API_KEY=')]
    if len(values)!=1 or not re.fullmatch(r'TDX-[A-Za-z0-9_.=-]+',values[0]):
        raise SystemExit("请检查 TDX_API_KEY 格式")
    with tempfile.TemporaryDirectory(dir='/tmp', prefix='fins-tdx-') as folder:
        with zipfile.ZipFile(WHEEL) as archive:
            archive.extractall(folder)
        ini=Path(folder)/'tdxaidata/lib/TdxAiData.ini'
        ini.write_bytes(ini.read_bytes().replace(b'\ntoken=\n',b'\ntoken='+values[0].encode()+b'\n'))
        yield folder

def serve():
    os.umask(0o077)
    with private_sdk():
        pass
    if SOCKET.exists() or SOCKET.is_symlink():
        raise SystemExit("本机行情通道已占用")
    with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as listener:
        listener.bind(str(SOCKET))
        try:
            listener.listen(1)
            print("通达信 · 等待 Fins 订阅",flush=True)
            while True:
                conn,_=listener.accept()
                with conn,private_sdk() as folder:
                    child=subprocess.Popen([sys.executable,'-I',str(Path(__file__).resolve()),'worker',str(conn.fileno())],
                        cwd=folder,env={'HOME':folder,'TMPDIR':folder,'PATH':'/usr/bin:/bin'},pass_fds=(conn.fileno(),),
                        stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                    started=time.monotonic()
                    try:
                        child.wait()
                        if child.returncode and time.monotonic()-started<2:
                            raise SystemExit("通达信未能启动订阅，请检查 SDK 和权限")
                    finally:
                        if child.poll() is None:
                            child.kill()
                            child.wait()
        finally:
            SOCKET.unlink(missing_ok=True)

if __name__=="__main__":
    if len(sys.argv)==3 and sys.argv[1]=='worker':
        worker()
    else:
        signal.signal(signal.SIGTERM,lambda *_: sys.exit(0))
        try:
            if sys.argv[1:]==["run"]:
                launch()
            else:
                serve()
        except KeyboardInterrupt:
            pass
        except Exception:
            sys.exit("通达信连接失败，请检查本机配置和 SDK")
