"""The read-only brief is safe when no config, account or original calendar exists."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

BIN=Path(__file__).resolve().parents[1]/"target/release/fins"


class Brief(unittest.TestCase):
    def test_only_uses_dated_evidence_and_does_not_write(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            state=root/"state"
            def call(*args,ok=True):
                def inventory():return {p.name:p.read_bytes() for p in state.glob("*")}
                before=inventory()
                result=subprocess.run([BIN,"brief",*args,"--json"],cwd=root,capture_output=True,
                        timeout=8,env={"PATH":"/usr/bin:/bin"})
                self.assertEqual(before,inventory())
                self.assertEqual(result.returncode==0,ok,result.stderr)
                self.assertNotIn(b"PRIVATE",result.stdout+result.stderr)
                if ok:return json.loads(result.stdout)
            self.assertIsNone(call())
            self.assertFalse(state.exists())
            state.mkdir()
            at=dt.datetime.fromisoformat("2024-01-03T10:45:00+08:00")
            ts=int(at.timestamp()*1000)
            (state/"validation.json").write_text('{"counter":"PRIVATE"}')
            plan=dict(day="20240102",next="20240103",confirmed=True,plans=[])
            close=state/"20240102-close.json"
            def save():
                close.write_text(json.dumps(dict(plan=plan,captured="2024-01-02T15:03:00+08:00")))
            save()
            self.assertEqual(call()["candidates"],0)
            self.assertIsNone(call("20240101"))
            plan["plans"]=[dict(symbol="S",trigger=11,invalidate=9,close=10)]
            save()
            sample=dict(plan["plans"][0],price=12,observed=at.isoformat(),status="突破",
                        samples=1,first_asof=ts,last_asof=ts)
            (state/"20240103-tracking.json").write_text(json.dumps({**plan,"plans":[sample]}))
            (state/"history.json").write_text(json.dumps({"S":[[ts,10,11,9,10,1]]}))
            report=call("20240102")
            self.assertEqual(report["proof"],"legacy")
            self.assertTrue(report["items"][0]["outcome"]["conflict"])
            self.assertIsNone(report["counter"])
            self.assertIsNone(report["rules"])
            self.assertTrue(report["read_only"])
            call("../outside",ok=False)
            self.assertFalse((state/"paper.json").exists())


if __name__=="__main__":unittest.main()
