"""Run the release client on a real pseudo-terminal; no live account needed."""
import datetime
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time

binary=Path(__file__).resolve().parents[1]/"target/release/fins"
day=datetime.datetime.now(datetime.timezone(datetime.timedelta(hours=8))).strftime("%Y%m%d")
fixture={"calls":1,"cache":{"market":{"provider":"fake","model":"test","answer":"PRIVATE","failure":"auth","ok":False}}}
with tempfile.TemporaryDirectory() as tmp:
    state=Path(tmp)/"state"
    state.mkdir()
    (Path(tmp)/"fins.toml").write_bytes((binary.parents[2]/"fins.example.toml").read_bytes())
    template=(binary.parents[2]/"examples/flow_levels.csv").read_text()
    (state/"local-flow-levels.csv").write_text(template+"test,601398.SH,2020-01-01,large,,,12345.67\n")

    (state/f"{day}-agents.json").write_text(json.dumps(fixture))
    (state/f"{day}.jsonl").write_text(json.dumps({"time":"2026-12-25T15:11:00+08:00","plan":{"day":day,"phase":"盘后","confirmed":True,"plans":[],"next":"20991231"}})+"\n")
    clock=datetime.datetime.now(datetime.timezone(datetime.timedelta(hours=8)))
    main=int((clock-datetime.timedelta(days=2)).timestamp()*1000)
    later=main+86400000
    symbol="601398.SH"
    original=[main,10,12,9,11,100]
    sample=dict(captured=clock.isoformat(),plan=dict(day=day,confirmed=False,plans=[]),
                inputs=dict(quotes=dict(item=[dict(thscode=symbol,last_price=11,asof=later)])))
    (state/f"{day}.json").write_text(json.dumps(sample))
    (state/"history.json").write_text(json.dumps({symbol:[original]}))
    backup=dict(source="tencent",bars=[original,[later,10,12,9,11,120]],mismatches=0,
                checked=(clock-datetime.timedelta(minutes=15)).isoformat())
    (state/"supplement-daily.json").write_text(json.dumps(dict(data={symbol:backup})))
    (state/"supplement-daily-status.json").write_text(json.dumps({symbol:dict(checked=clock.isoformat(),retained=True)}))
    (state/"session-info.json").write_text(json.dumps({"window":"test","pin":"123456789012"}))
    (state/"window-test.jsonl").write_text(json.dumps({"online":True,"at":time.time(),"expected":"123456789012","ready":False,"late":False,"power":"ac","ac_guard":True})+"\n")
    (state/"validation.json").write_text(json.dumps(dict(train=dict(audit=[]),holdout=dict(excluded=[dict(signal="20250101",symbol="X",reason="entry_missing")]))))
    data=subprocess.check_output([binary,"usage"],cwd=tmp)
    assert json.loads(data)["unknown_receipts"]==1 and b"PRIVATE" not in data
    assert subprocess.check_output([binary,"usage","--json",day],cwd=tmp)==data
    assert json.loads(data)["integrity"]["state"]=="partial"
    record=state/f"{day}-agents.json"
    record.write_text(json.dumps(dict(fixture,tokens=100)))
    raw=record.read_bytes()
    result=subprocess.run([binary,"usage","--json"],cwd=tmp,capture_output=True,timeout=5)
    assert result.returncode!=0 and b"PRIVATE" not in result.stdout+result.stderr
    assert json.loads(result.stdout)["integrity"]["state"]=="conflict"
    assert record.read_bytes()==raw
    record.write_text(json.dumps(fixture))
    master,slave=pty.openpty()
    before=termios.tcgetattr(slave)
    def resize(w,h):
        fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack("HHHH",h,w,0,0))
    resize(138,28)
    def check(key,expected):
        if key: os.write(master,key)
        terms=(expected,) if isinstance(expected,str) else expected
        seen=b""
        end=time.monotonic()+5
        while time.monotonic()<end:
            if select.select([master],[],[],.2)[0]:
                seen+=os.read(master,65536)
                assert b"PRIVATE" not in seen
                if all(term.encode() in seen for term in terms):return
        raise AssertionError(expected)
    # 脱离调用方的控制终端，确保 crossterm 按测试伪终端尺寸渲染。
    proc=subprocess.Popen([binary,"usage","--offline"],cwd=tmp,stdin=slave,stdout=slave,stderr=slave,
                          env={"PATH":"/usr/bin:/bin","TERM":"xterm-256color"},start_new_session=True)
    try:
        check(None,"AI 用量")
        check(b"w",("七日用量","旧账本或明细不足","0/7 天"))
        check(b"\x1b","AI 用量")
        for k,title in enumerate(["行情","用量","任务","快讯","资金","策略","运行","档案","模拟"],1):
            check(str(k).encode()," /   "+title)
        check(b"1","报价")
        check(b"i",("离线 来源  601398.SH","备用截至","最近四价一致","最新一天未核对","刷新未改善，保留原序列","主源日期落后","开高低收核对 1 日"))
        check(b"i","报价")
        check(b"\r","腾讯 · 备用日线")
        check(b"\r","报价")
        check(b"6","策略")
        check(b"f","无法核验实验归档")
        check(b"f","Enter 查看历史验证")
        check(b"\r","买入日行情缺失")
        check(b"v","训练期")
        check(b"\r","Enter 查看历史验证")
        (state/"validation.json").write_text(json.dumps({"experiment":"20261225-1234567","method":"gap-open-paired-v1"}))
        check(b"\r","报告与归档无法核对")
        check(b"8","收盘记录")
        check(b"7",("test   采样中","真实采集  暂无窗口内的完成记录"))
        check(b"8","收盘记录")
        check(b"7","内存缺测 1 条")
        check(b"9","当前空仓")
        check(b"\r","暂无记录")
        assert not (state/"paper.json").exists()
        (state/"paper.json").write_text(json.dumps(dict(cash_cents=42,positions={},fills=[])))
        damaged=(state/"paper.json").read_bytes()
        check(b"9","账本损坏，不展示模拟金额")
        assert (state/"paper.json").read_bytes()==damaged
        check(b"5","12345.67")
        (state/"eastmoney.cooldown").write_text(str(time.time()+3600))
        (state/"supplement-flow-status.json").write_text(json.dumps({"issues":["cooldown"],"attempts":0}))
        check(b"r","冷却至")
        check(b"/601398\r","1 / 3")
        check(b"\x1b","详情   1 / 3")
        check(b"j","▸ 000002.SZ")
        check(b"k","12345.67")
        check(b"2","AI 用量")
        check(b"\r","CLI 请求认证失败")
        check(b"\r","查看逐次调用")
        check(b"[","无法读取")
        check(b"]","AI 用量")
        check(b" ","已暂停")
        check(b"?","键盘帮助")
        resize(68,20)
        check(b"?","AI 用量")
        resize(46,15)
        check(b"2","market")
        check(b"q","\x1b[?1049l")
        assert proc.wait(timeout=3)==0
        assert termios.tcgetattr(slave)==before
    finally:
        if proc.poll() is None:proc.kill()
        proc.wait()
        os.close(master)
        os.close(slave)
# An empty second checkout cannot claim the local port's feed, even while a
# different checkout has a live service running. This test never opens a port.
with tempfile.TemporaryDirectory() as tmp:
    master,slave=pty.openpty()
    before=termios.tcgetattr(slave)
    resize(118,26)
    # 脱离调用方的控制终端，确保 crossterm 按测试伪终端尺寸渲染。
    proc=subprocess.Popen([binary,"tui"],cwd=tmp,stdin=slave,stdout=slave,stderr=slave,
                          env={"PATH":"/usr/bin:/bin","TERM":"xterm-256color"},start_new_session=True)
    try:
        check(None,"未连接 · 暂无行情")
        check(b"3","离线状态无法确认")
        check(b"q","\x1b[?1049l")
        assert proc.wait(timeout=3)==0
        assert termios.tcgetattr(slave)==before
        assert not list(Path(tmp).iterdir())
    finally:
        if proc.poll() is None:proc.kill()
        proc.wait()
        os.close(master)
        os.close(slave)
# Any accidental file access in the demonstration would block on a FIFO.
with tempfile.TemporaryDirectory() as tmp:
    root=Path(tmp)
    (root/"state").mkdir()
    for key in ("fins.toml","agents.toml",".env","state/20260612-agents.json",
                "state/20260612.jsonl","state/20260612-tracking.json","state/20260612-close.json",
                "state/validation.json","state/session-info.json","state/paper.json","state/history.json"):
        os.mkfifo(root/key)
    untouched=set(root.rglob("*"))
    master,slave=pty.openpty()
    before=termios.tcgetattr(slave)
    resize(138,32)
    # 脱离调用方的控制终端，确保 crossterm 按测试伪终端尺寸渲染。
    proc=subprocess.Popen([binary,"tui","--demo"],cwd=tmp,stdin=slave,stdout=slave,stderr=slave,
                          env={"PATH":"/usr/bin:/bin","TERM":"xterm-256color"},start_new_session=True)
    try:
        check(None,("演示 · 合成数据","AI 研究进度","分析中 0","快讯与热度","90.0%","市场风险  ·"))
        check(b"B","示例行业")
        check(b"\t","示例概念")
        check(b"B","快讯与热度")
        check(b"p",("自选对比","今日异动","强于自选均值"))
        check(b"p","快讯与热度")
        check(b"n","演示或离线只读")
        check(b"/SIM.C\r","1 / 3")
        check(b"\r","日 K   SIM.C")
        for label in ["分时","1 分钟 K","5 分钟 K","15 分钟 K","30 分钟 K","60 分钟 K","日 K"]:
            check(b"]",label)
            if label=="1 分钟 K":
                check(b"R",("开盘区间回放","开盘半小时"))
                check(b"\x1b[H","等待 10:00")
                check(b"\x1b[F","开盘半小时")
                check(b"R","跟随")
        check(b"aeb",("EMA12","EMA26","BOLL↑"))
        check(b"v",("MACD","DIF","DEA"))
        check(b"v","KDJ9")
        check(b"v","RSI14")
        check(b"v","ATR14")
        check(b"cm",("RSI14","BOLL20"))
        check(b"\x1b[D","2026-06-10")
        check(b"i","演示 来源  SIM.C")
        check(b"\x1b","2026-06-10")
        check(b"+","10 根")
        check(b"-","30 根")
        check(b" ","暂停")
        check(b"r\x1b[H","MA20 —")
        check(b"\x1b[F","2026-06-11")
        resize(40,14)
        check(b" ","演示 日 K")
        check(b"i","演示 来源")
        check(b"\x1b[F","本标的缺失")
        check(b"i","演示 日 K")
        check(b"\r","行情")
        resize(138,32)
        check(b"r2","单次峰值 780")
        check(b"j\r","调用超时")
        check(b"[","演示只提供")
        check(b"t","AI 用量")
        check(b"w",("七日用量","单次峰值 780","可核对 1/7 天"))
        check(b"j","其中超时 1")
        check(b"[","没有可分组的调用记录")
        check(b"t","单次峰值 780")
        check(b"w","AI 用量")
        for k,label in enumerate(["演示事件","演示热榜","模拟资金样本","候选 2"],3):
            check(str(k).encode(),label)
            if k==3:check(b"j","单次预留 2000 Token")
        check(b"f",("T+1 后续表现","等待目标日","演示只使用合成收盘记录"))
        check(b"\x1b","候选 2")
        check(b"b","T+1 收盘简报")
        check(b"b","候选 2")
        check(b"\r","样本外验证期")
        check(b"v","训练期")
        check(b"7","演示窗口")
        check(b"8","合成收盘")
        check(b"b","原批次反例")
        check(b"[","没有已确认的收盘记录")
        check(b"t","原批次反例")
        check(b"b","合成收盘")
        check(b"9","今日锁定 100 股")
        check(b"\r","买入 100 股")
        check(b"q","\x1b[?1049l")
        assert proc.wait(timeout=3)==0
        assert termios.tcgetattr(slave)==before
        assert untouched==set(root.rglob("*"))
    finally:
        if proc.poll() is None:proc.kill()
        proc.wait()
        os.close(master)
        os.close(slave)
print("TUI navigation, demo isolation, terminal restoration and JSON compatibility passed")
