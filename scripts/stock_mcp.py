"""Explicit stock-only Fuyao MCP calls. No model-controlled URLs or credentials."""
import datetime as dt
import json
from pathlib import Path
import re
import sys
import tomllib
import urllib.request

ENDPOINT="https://fuyao.aicubes.cn/mcp/a-share"
TOOLS={"quote":"get_a_share_prices_snapshot","valuation":"get_a_share_valuations_snapshot"}
SH=dt.timezone(dt.timedelta(hours=8))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args):
        return None


def extract(result,symbol):
    if result.get("isError"):raise ValueError()
    body=result.get("structuredContent")
    if not body:
        body=json.loads(next(x["text"] for x in result["content"] if x["type"]=="text"))
    if body.get("code",0)!=0:raise ValueError()
    data=body.get("data",body)
    items=data["item"]
    if len(items)!=1 or items[0].get("thscode")!=symbol:raise ValueError()
    row=items[0]
    values={k:v for k,v in row.items() if re.fullmatch("[a-z_0-9]{1,50}",k) and type(v) in (float,int)}
    if not values or len(values)>180:raise ValueError()
    ts=data.get("timestamp")
    return dict(symbol=symbol,timestamp=ts if type(ts) is int else None,values=values)


def query(tool,symbol,key):
    name=TOOLS[tool]
    headers={"X-api-key":key,"Content-Type":"application/json","Accept":"application/json, text/event-stream"}
    opener=urllib.request.build_opener(NoRedirect)
    def call(method,params,idx=None):
        payload=dict(jsonrpc="2.0",method=method,params=params)
        if idx:payload["id"]=idx
        req=urllib.request.Request(ENDPOINT,json.dumps(payload).encode(),headers)
        with opener.open(req,timeout=8) as resp:
            session=resp.headers.get("Mcp-Session-Id")
            if session:headers["Mcp-Session-Id"]=session
            if not idx:return
            raw=resp.read(524289)
            if len(raw)>524288:raise ValueError()
            text=raw.decode()
            message=json.loads(next((l[5:] for l in text.splitlines() if l.startswith("data:")),text))
            if message.get("id")!=idx or "error" in message:raise ValueError()
            return message["result"]
    hello=call("initialize",dict(protocolVersion="2025-03-26",capabilities={},clientInfo=dict(name="fins",version="1")),1)
    if hello["protocolVersion"]!="2025-03-26":raise ValueError()
    headers["MCP-Protocol-Version"]="2025-03-26"
    call("notifications/initialized",{})
    result=call("tools/call",dict(name=name,arguments={"thscodes":symbol}),2)
    return dict(tool=name,checked=dt.datetime.now(SH).isoformat(),**extract(result,symbol))


if __name__=="__main__":
    try:
        tool,symbol=sys.argv[1:]
        if not re.fullmatch(r"[0-9]{6}\.(SH|SZ|BJ)",symbol) or symbol not in tomllib.loads(Path("fins.toml").read_text())["symbols"]:
            raise ValueError()
        if Path("state/quota").is_file() and Path("state/quota").read_text().strip()==dt.datetime.now(SH).strftime("%Y%m%d"):
            raise ValueError()
        if Path(".env").is_symlink() or not Path(".env").is_file() or Path(".env").stat().st_size>65536:
            raise ValueError()
        key=next(s.split("=",1)[1] for s in Path(".env").read_text().splitlines() if s.startswith("FUYAO_API_KEY="))
        if not key or not key.isascii() or not key.isprintable():raise ValueError()
        print(json.dumps(query(tool,symbol,key),allow_nan=False))
    except Exception:
        sys.exit("MCP 暂不可用，请核对本机配置、权限或额度")
