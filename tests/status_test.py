"""Single-shot status must not start the service, load a key or create state."""
import json
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

BIN=Path(__file__).resolve().parents[1]/"target/release/fins"


class Status(unittest.TestCase):
    def test_absent_late_gap_and_completed_sampler(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder=Path(tmp)
            state=folder/"state"
            def inspect():
                reply=subprocess.run([BIN,"status"],cwd=tmp,capture_output=True,
                    text=True,env={"PATH":"/usr/bin:/bin","FUYAO_API_KEY":"PRIVATE"},timeout=4,check=True)
                self.assertNotIn("PRIVATE",reply.stdout+reply.stderr)
                return reply.stdout
            self.assertIn("未检测到采集进程",inspect())
            self.assertFalse(state.exists())
            state.mkdir()
            (state/"session-info.json").write_text(json.dumps(dict(pin="123456789abc",window="example")))
            log=state/"window-example.jsonl"
            def journal(*points):
                content="".join(json.dumps(dict(at=x,online=True,ready=True,expected="123456789abc",
                                                secret="PRIVATE"))+"\n" for x in points)
                log.write_text(content)
                output=inspect()
                self.assertEqual(log.read_text(),content)
                return output
            t=time.time()
            late=journal(t-400,t-280)
            self.assertIn("采样超期",late)
            self.assertIn("缺口 1",late)
            self.assertIn("距窗口结束约",late)
            ended=journal(t-86400,t)
            self.assertIn("窗口结束，需复核",ended)
            self.assertIn("缺口 1439",ended)
            self.assertNotIn("通过",ended)
            self.assertIn("样本时间异常",journal(t+60))
            self.assertIn("样本时间异常",journal(t-5,t-20))
            (state/"session-info.json").write_text(json.dumps(dict(pin="PRIVATE",window="../outside")))
            self.assertNotIn("outside",inspect())
            (state/"session-info.json").write_text(json.dumps(dict(service_only=True,last_window="example")))
            report=inspect()
            self.assertIn("仅服务",report)
            self.assertNotIn("实测覆盖",report)


if __name__=="__main__":unittest.main()
