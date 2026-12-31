"""No network or model account. Fake CLI checks tool loop, filtering and dialogue."""
import datetime as dt
import json, os, tempfile, unittest, sys, subprocess, fcntl, termios, struct, select, time, pty
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"scripts"))
import stock_mcp


class Chat(unittest.TestCase):
    def test_tool_shapes(self):
        row=dict(thscode="600000.SH",last_price=10,token="PRIVATE")
        data=dict(timestamp=100,item=[row])
        for result in [dict(structuredContent=data),dict(content=[dict(type="text",text=json.dumps(dict(data=data)))])]:
            self.assertEqual(stock_mcp.extract(result,"600000.SH")["values"],{"last_price":10})
            with self.assertRaises(ValueError):stock_mcp.extract(result,"000001.SZ")
        with self.assertRaises(ValueError):stock_mcp.extract(dict(isError=True),"600000.SH")

    def test_tui(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            state=root/"state"
            state.mkdir()
            today=dt.datetime.now(stock_mcp.SH)
            day=today.strftime("%Y%m%d")
            quotes=dict(timestamp=1,item=[dict(thscode=s,last_price=i+1) for i,s in enumerate(["601398.SH","000002.SZ"])])
            (state/(day+".json")).write_text(json.dumps(dict(captured=today.isoformat(),plan=dict(day=day,plans=[]),inputs=dict(quotes=quotes))))
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            mock=root/"fake"
            mock.write_text("""#!/bin/sh
test -z "$FUYAO_API_KEY" || exit 1
case "$*" in
 *"LIVE_PROGRESS"*)
   echo '{"type":"step_start","part":{}}'
   sleep 0.35
   echo '{"type":"reasoning","part":{"text":"PRIVATE","summary":"核对开盘价格与成交量"}}'
   sleep 0.45
   echo '{"type":"tool_use","part":{"callID":"call1","tool":"history","state":{"status":"running","input":{"private":"PRIVATE"}}}}'
   sleep 0.45
   echo '{"type":"tool_use","part":{"callID":"call1","tool":"history","state":{"status":"completed","output":"PRIVATE"}}}'
   sleep 0.45
   msg=LIVE_DONE;;
 *300188.SZ*crosscheck*|*crosscheck*300188.SZ*) case "$*" in *601398.SH*|*--session*) exit 1;; *) msg=CROSS_OK;; esac;;
 *compared*000002.SZ*|*000002.SZ*compared*) case "$*" in *testnote*|*--session*|*REMEMBERED*) exit 1;; *) msg=COMPARE_OK;; esac;;
 *000002.SZ*) exit 1;;
 *--session*'"team":true'*) exit 1;;
 *'"team":true'*) msg=TEAM;;
 *--session*third*) case "$*" in *REMEMBERED*) exit 1;; *) msg=RESUMED_OK;; esac;;
 *third*) exit 1;;
 *second*first*|*first*second*) msg=REMEMBERED;;
 *tool_result*) msg=RESEARCH_OK;;
 *) msg=/history;;
esac
printf '{"type":"text","part":{"sessionID":"ses_Test123456789","text":"%s"}}\\n' "$msg"
""")
            mock.chmod(0o700)
            (root/"chat.toml").write_text((ROOT/"examples/chat.toml").read_text().split("[market]")[0]+f'cli = "{mock}"\n')
            with (root/"chat.toml").open("a") as f:
                f.write(f'\n[technical]\nenabled=true\nprovider="opencode"\nmodel="test/alternate"\nthinking="low"\ntimeout=5\nttl=60\ncli="{mock}"\n')
            master,slave=pty.openpty()
            fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack("HHHH",35,152,0,0))
            proc=subprocess.Popen([ROOT/"target/release/fins","tui"],cwd=root,env={"PATH":"/bin:/usr/bin","TERM":"xterm-256color","FUYAO_API_KEY":"PRIVATE"},stdin=slave,stdout=slave,stderr=slave,start_new_session=True)
            def see(key,text,*also):
                if key:os.write(master,key)
                buf=b""
                until=time.monotonic()+7
                while time.monotonic()<until:
                    if select.select([master],[],[],.2)[0]:
                        buf+=os.read(master,65536)
                        self.assertNotIn(b"PRIVATE",buf)
                        if all(value.encode() in buf for value in (text,*also)):return
                self.fail(text)
            try:
                see(None,"q 退出")
                initial=(root/"fins.toml").read_text()
                see(b"n300750","→ 300750.SZ")
                see(b"\x1b","q 退出")
                self.assertEqual((root/"fins.toml").read_text(),initial)
                see(b"A\x1b[200~300750\x1b[201~","→ 300750.SZ")
                self.assertEqual((root/"fins.toml").read_text(),initial)
                see(b"\r","已添加 300750.SZ")
                see(b"@","FINS  /  300750.SZ")
                see(b"\x1b","q 退出")
                see(b"\x1b[H","601398.SH")
                saved=(root/"fins.toml").read_text()
                self.assertIn("300750.SZ",saved)
                see(b"n300750\r","已在自选池中")
                see(b"\x1b","q 退出")
                self.assertEqual((root/"fins.toml").read_text(),saved)
                see(b"g","这只股票现在值得关注吗")
                see(b"\x15draft","draft")
                see(b"\x1b","q 退出")
                see(b"g","已保留你正在编辑的问题")
                see(b"\x15","问问 601398.SH")
                see(b"\r","对话菜单")
                see(b"jj\r","✓ 综合研究")
                see(b"j\r","投资研究")
                see(b"draft\t","对话菜单")
                see(b"jj\r","✓ 投资研究")
                see(b"k\r","draft")
                see(b"\x15/","选择服务和模型")
                see(b"\x1b","问问 601398.SH")
                see(b"\x1b[200~abc\nxyz\x1b[201~","第 2 / 2 行")
                see(b"\x1b[A\x1b[DX","abXc")
                see(b"\x05\x15","问问 601398.SH")
                see(b"hi\nthere","第 2 / 2 行")
                see(b"\x15","问问 601398.SH")
                see(b"/too\t\r","工具详情已展开")
                see(b"/role\r","投资研究")
                see(b"/watch\r","自选池")
                original=(root/"fins.toml").read_text()
                see(b"crosscheck 300188\r","/add 300188.SZ")
                see(b"/add 300188\r","待保存")
                self.assertEqual((root/"fins.toml").read_text(),original)
                see(b"/apply\r","已保存自选")
                self.assertIn("300188.SZ",(root/"fins.toml").read_text())
                see(b"/stock 300188\r","FINS  /  300188.SZ")
                see(b"\x1b[A","crosscheck 300188")
                see(b"\r","暂无报价，请用 /quote")
                (root/"scripts").mkdir()
                (root/"scripts/stock_mcp.py").write_text("""import sys
assert sys.argv[1:]==['quote','300188.SZ']
print('{"tool":"get_a_share_prices_snapshot","symbol":"300188.SZ","checked":"mock","values":{"last_price":7}}')
""")
                see(b"/quote\r","已获取行情 · 最新价 7")
                see(b"\x1b[A\r","CROSS_OK")
                see(b"/stock 601398\r","FINS  /  601398.SH")
                see(b"/send first\r","Ctrl+C 取消")
                see(None,"RESEARCH_OK")
                see(b"/tools\r","工具详情已折叠")
                see(b"/tools\r","↳ /history")
                see(b"draft\x1b[A","first")
                see(b"\x1b[B","draft")
                see(b"\x15/model\r","test/alternate")
                see(b"second\r","REMEMBERED")
                see(b"/stock 000002.SZ\r","FINS  /  000002.SZ")
                see(b"/stock 601398.SH\r","FINS  /  601398.SH")
                see(b"/pin testnote\r","本股长期备注")
                see(b"/compare 601398 000002\r","对比预览")
                see(b"/cancel\r","已放弃多股对比")
                see(b"601398 vs 000002\r","60 秒内输入")
                see(b"/send\r","COMPARE_OK")
                see(b"/save\r","本股对话已保存")
                see(b"/clear\r","本股会话已清空")
                see(b"/model\r","flash-free")
                see(b"/resume\r","已恢复为历史对话")
                see(b"/pin\r","本股备注  testnote")
                see(b"third\r","RESUMED_OK")
                see(b"/reset\r","下次会从新对话开始")
                see(b"/team test\r","第 4 次分析")
                see(b"\x1b","q 退出")
                see(b"j\r","日 K")
                see(b"@","FINS  /  000002.SZ")
                see(b"LIVE_PROGRESS\r","模型已开始处理")
                see(None,"核对开盘价格与成交量")
                see(None,"正在调用 · 历史行情")
                see(None,"已完成 · 历史行情")
                # The stream can display the complete text before the job releases Enter.
                see(None,"LIVE_DONE","本轮结束")
                see(b"LIVE_PROGRESS\r","模型已开始处理")
                see(b"\x03","已取消")
                self.assertFalse(list(state.glob("*agents*")))
                questions=state/"questions-601398.SH.json"
                self.assertEqual(questions.stat().st_mode & 0o777,0o600)
                saved=json.loads(questions.read_text())["questions"]
                self.assertEqual(saved[-2:],["third","/team test"])
                self.assertNotIn("RESEARCH_OK",saved)
                self.assertNotIn("LIVE_PROGRESS",saved)
                proc.kill()
                proc.wait()
                os.close(master)
                os.close(slave)
                master,slave=pty.openpty()
                fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack("HHHH",35,152,0,0))
                proc=subprocess.Popen([ROOT/"target/release/fins","tui"],cwd=root,env={"PATH":"/bin:/usr/bin","TERM":"xterm-256color"},stdin=slave,stdout=slave,stderr=slave,start_new_session=True)
                see(None,"q 退出")
                see(b"@","问问")
                see(b"/stock 601398.SH\r","已切换单股会话")
                see(b"draft\x1b[A","/team test")
                see(b"\x1b[A","third")
                see(b"\x1b[B","/team test")
                see(b"\x1b[B","draft")
                see(b"\x15/stock 000002.SZ\r","FINS  /  000002.SZ")
                see(b"\x1b[A","LIVE_PROGRESS")
                see(b"\x15/stock 601398.SH\r","FINS  /  601398.SH")
                see(b"/forget\r","本股输入历史已清空")
                self.assertEqual(json.loads(questions.read_text())["questions"],[])
                self.assertTrue((state/"chat-601398.SH.json").exists())
                # Simulate an upgrade with only the old manual snapshot.
                questions.unlink()
                see(b"/clear\r","本股会话已清空")
                see(b"\x1b[A","second")
                see(b"\x1b[B","问问")
            finally:
                proc.kill()
                proc.wait()
                os.close(master)
                os.close(slave)
