"""Single-shot status must not start the service, load a key or create state."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

BIN=Path(__file__).resolve().parents[1]/"target/release/fins"
sys.path.insert(0,str(BIN.parents[2]/"scripts"))
import coverage_report as coverage


class Status(unittest.TestCase):
    def test_named_collection_window_matches_the_report_across_midnight(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)/"state"
            state.mkdir()
            pin="123456789abc"
            (state/"session-info.json").write_text(json.dumps(dict(window="cross",pin=pin)))
            start=dt.datetime(2026,1,1,23,59,15,250000,tzinfo=coverage.SH)
            log=state/"window-cross.jsonl"
            log.write_text("".join(json.dumps(dict(at=start.timestamp()+s,online=True,ready=True,
                 expected=pin,build=pin,late=False))+"\n" for s in (0,60,86405)))
            def status():
                output=subprocess.check_output([BIN,"status"],cwd=tmp,text=True,timeout=5)
                self.assertNotIn("PRIVATE",output)
                return output
            self.assertIn("暂无窗口内的完成记录",status())
            for seconds,ok,bad in [(-1,False,False),(0,False,False),(38,True,True),(60,True,False),
                                  (86400,False,False),(86401,True,False)]:
                when=start+dt.timedelta(seconds=seconds)
                path=state/(when.strftime("%Y%m%d")+"-health.jsonl")
                with path.open("a") as handle:
                    handle.write(json.dumps(dict(at=when.isoformat(),requests=1,success=ok,
                                      degraded=bad,secret="PRIVATE"))+"\n")
            raw={f:f.read_bytes() for f in state.iterdir()}
            result=coverage.report(log)
            report=status()
            rec=result["recovery"]
            self.assertEqual(result["cycles"],4)
            self.assertEqual(rec["outstanding"],1)
            for label,value in [("真实采集",result["cycles"]),("失败",result["failed"]),
                        ("降级",result["degraded"]),("异常",rec["incidents"]),
                        ("已见恢复",rec["recovered"]),("未见恢复",rec["outstanding"])]:
                self.assertIn(f"{label} {value}",report)
            self.assertEqual(raw,{f:f.read_bytes() for f in state.iterdir()})
            path.write_text('{"at":"PRIVATE"}\n')
            self.assertIn("记录异常，无法核对",status())
            path.unlink()
            path.symlink_to(log)
            self.assertIn("记录异常，无法核对",status())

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
