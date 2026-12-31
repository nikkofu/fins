"""Launch-day calibration is offline, private, and excludes any unreconciled day."""
import datetime as dt
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

BIN = Path(__file__).resolve().parents[1] / "target/release/fins"
SH = dt.timezone(dt.timedelta(hours=8))


class Week(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.state = self.root / "state"
        self.state.mkdir()

    def run_cli(self, *args, fail=False):
        p = subprocess.run([BIN,"usage",*args],cwd=self.root,
                          env={"PATH":"/usr/bin:/bin","FUYAO_API_KEY":"PRIVATE"},
                          capture_output=True,text=True,timeout=5)
        self.assertNotIn("PRIVATE",p.stdout+p.stderr)
        self.assertEqual(p.returncode!=0,fail,p.stderr)
        return json.loads(p.stdout) if p.stdout else None

    def write(self,day,**change):
        started = int(dt.datetime.strptime(day,"%Y%m%d").replace(tzinfo=SH,hour=23,minute=59,second=55).timestamp())
        row = dict(call_id="1",started=started,at=started+12,ok=True,model="demo",provider="agy",
                   thinking="low",reserved_tokens=100,cost_units=None,answer="PRIVATE",input="PRIVATE",
                   usage=dict(total=115,input=100,output=15))
        row.update(change)
        ledger = dict(calls=1,history=[dict(role="market",result=row)],
                      cache={} if row.get("superseded") else {"market":row},
                      reserved=0 if row["usage"] else row["reserved_tokens"],
                      tokens=row["usage"]["total"] if row["usage"] else 0,known=int(bool(row["usage"])))
        path = self.state/(day+"-agents.json")
        path.write_text(json.dumps(ledger))
        return path

    def test_grouping_reconciliation_and_bounds(self):
        self.write("20251227")
        self.write("20251228")
        self.write("20251229",thinking="high",usage=None)
        self.write("20251230",ok=False,failure="timeout",usage=dict(input=0,output=0,total=0))
        self.write("20251231",superseded=True)
        self.write("20260101",thinking="high",answer="   ")
        (self.state/"20260102-agents.json").write_text(json.dumps(dict(calls=1,cache={})))
        self.write("20260103",ok=False,failure="timeout",usage=None)
        self.write("20260104")
        files={f:f.read_bytes() for f in self.state.iterdir()}
        report=self.run_cli("--week","20260103","--json")
        self.assertEqual((report["start"],report["end"]),("20251228","20260103"))
        self.assertEqual(report["matched_days"],6)
        self.assertEqual(report["days"][5]["state"],"partial")
        self.assertEqual(report["ungrouped"],0)
        self.assertEqual(report["details"]["attempts"],6)
        self.assertEqual(report["details"]["usable"],2)
        self.assertEqual(report["details"]["usable_receipts"],1)
        self.assertEqual(report["details"]["unknown"],2)
        self.assertEqual(report["details"]["reported_total"],345)
        self.assertEqual(report["details"]["zero_receipts"],1)
        self.assertEqual(report["details"]["above_reserve"],3)
        self.assertEqual(report["details"]["timeouts"],2)
        self.assertEqual(report["details"]["superseded"],1)
        routes={g["thinking"]:g["usage"] for g in report["groups"]}
        self.assertEqual(routes["low"]["attempts"],4)
        self.assertEqual(routes["low"]["usable_peak"],115)
        self.assertIsNone(routes["high"]["usable_peak"])
        self.assertEqual(self.run_cli("20260103","--week"),report)
        self.assertNotIn("scope",self.run_cli("20260103"))
        self.assertEqual(files,{f:f.read_bytes() for f in self.state.iterdir()})

    def test_empty_and_damaged_are_distinct(self):
        report=self.run_cli("--week","20260103")
        self.assertIsNone(report["details"])
        self.assertEqual(report["matched_days"],0)
        self.assertEqual(list(self.state.iterdir()),[])
        origin=self.write("20251230")
        bad=self.write("20251231")
        data=json.loads(bad.read_text())
        data["tokens"]+=1
        bad.write_text(json.dumps(data))
        (self.state/"20260101-agents.json").symlink_to(origin)
        os.mkfifo(self.state/"20260102-agents.json")
        with (self.state/"20260103-agents.json").open("wb") as f:
            f.truncate(32*1024*1024+1)
        report=self.run_cli("--week","20260103",fail=True)
        self.assertEqual(report["matched_days"],1)
        self.assertEqual(report["details"]["attempts"],1)
        self.assertEqual(report["invalid_days"],4)
        self.assertEqual(report["days"][3]["state"],"conflict")
        self.assertEqual(report["days"][0]["state"],"absent")
        for day in ("20260101","20260102","20260103","99991231","20260230"):
            self.assertIsNone(self.run_cli(day,fail=True))
        self.assertIsNone(self.run_cli("--week","99991231",fail=True))

    def test_pending_keeps_its_original_effort(self):
        t=int(dt.datetime(2026,1,3,10,tzinfo=SH).timestamp())
        pending=dict(role="market",provider="codex",model="",thinking="medium",started=t,
                     reserved_tokens=40,cost_units=None)
        ledger=dict(calls=1,history=[],cache={},pending={"1":pending},reserved=40)
        (self.state/"20260103-agents.json").write_text(json.dumps(ledger))
        report=self.run_cli("--week","20260103")
        self.assertEqual(report["groups"][0]["thinking"],"medium")
        self.assertEqual(report["details"]["unfinished"],1)
        self.assertIsNone(report["details"]["reported_total"])


if __name__=="__main__":unittest.main()
