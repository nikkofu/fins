"""Exercise the actual release CLI against synthetic local evidence, without a writer or network."""
import datetime as dt
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/"scripts"))
import acceptance as app

PIN="123456789abc"


class Acceptance(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.state=self.root/"state"
        self.state.mkdir()
        self.log=self.state/"window-sample.jsonl"
        self.start=dt.datetime(2026,1,1,8,tzinfo=app.SH).timestamp()
        (self.state/"session-info.json").write_text(json.dumps(dict(window="sample")))
        (self.root/"target/release").mkdir(parents=True)
        (self.root/"target/release/fins").symlink_to(ROOT/"target/release/fins")
        self.points=[]
        self.health=[]
        for index in range(1441):
            t=self.start+60*index
            row=dict(at=t,expected=PIN,build=PIN,online=True,ready=True,late=False,
                     sampler_pid=91,sampler_kib=32,unrelated="PRIVATE")
            if index%60==0 and index<1440:
                row.update(check_build=PIN,browser_kib=41,mock_ok=True,browser_ok=True)
                sample=dt.datetime.fromtimestamp(t,app.SH)
                self.health.append(dict(at=sample.isoformat(),requests=3,success=True,elapsed_ms=10,
                   build=PIN,cli_peak_kib=40 if index==60 else None,pid=8,rss_kib=21,
                   degraded=False,next_delay_s=3600))
            self.points.append(row)
        for day in ("20260101","20260102"):
            cycles=[x for x in self.health if x["at"][:10].replace("-","")==day]
            (self.state/(day+"-health.jsonl")).write_text("".join(json.dumps(c)+"\n" for c in cycles))
            (self.state/(day+"-agents.json")).write_text(json.dumps(dict(calls=0,cache={},history=[])))
        self.ledger=self.state/"20260101-agents.json"
        record=dict(call_id="1",started=int(self.start)+12,at=int(self.start)+20,ms=8000,
                    usage=dict(input=20,output=4,total=24),ok=True,answer="PRIVATE",input="PRIVATE",
                    model="test",provider="codex",reserved_tokens=21,cost_units=None)
        self.bill=dict(calls=1,known=1,tokens=24,reserved=0,history=[dict(role="market",result=record)],
                       cache=dict(market=record))
        self.ledger.write_text(json.dumps(self.bill))

    def read(self,points,now=None,client=PIN,valid=True,hourly=False):
        self.log.write_text("".join(json.dumps(row)+"\n" for row in points))
        base={f:f.read_bytes() for f in self.state.iterdir()}
        with patch.object(app,"version",return_value=client),patch.object(app,"validate_files",return_value=valid):
            result=app.assess(self.root,now=now if now is not None else points[-1]["at"],hourly=hourly)
        self.assertEqual(base,{f:f.read_bytes() for f in self.state.iterdir()})
        self.assertNotIn("PRIVATE",json.dumps(result))
        return result

    def test_incomplete_or_failed_is_not_accepted(self):
        with patch.object(app,"version",return_value=None):
            self.assertEqual(app.assess(self.root)["status"],"wait")
            with self.assertRaises(ValueError):app.assess(self.root,"../x")
        self.assertEqual(self.read(self.points[:90])["status"],"wait")
        self.assertEqual(self.read(self.points[:90],self.start+7200)["gates"]["time"]["state"],"review")
        self.assertEqual(self.read(self.points[:56]+self.points[57:])["gates"]["coverage"]["missing"],1)
        self.assertEqual(self.read(self.points,valid=False)["gates"]["build"]["state"],"review")
        self.points[120]["browser_ok"]=False
        self.assertEqual(self.read(self.points)["gates"]["checks"]["state"],"review")

    def test_hourly_snapshot_never_changes_the_acceptance_decision(self):
        partial=self.read(self.points[:75],hourly=True)
        self.assertEqual(len(partial["hours"]),2)
        self.assertEqual(partial["hours"][-1]["expected"],15)
        self.assertNotIn("closing_probe",partial)
        result=self.read(self.points,hourly=True)
        self.assertEqual(result["status"],"pass")
        self.assertEqual(len(result["hours"]),24)
        self.assertTrue(all(h["minutes"]==60 and h["cycles"]==1 for h in result["hours"]))
        self.assertEqual(result["closing_probe"]["lag_s"],0)
        self.assertIsNone(result["hours"][0]["cli_kib"]["peak"])
        self.assertEqual(result["hours"][1]["cli_kib"]["peak"],40)
        self.assertEqual(result["gates"],self.read(self.points)["gates"])

    def test_all_failed_cli_cannot_pass_with_receipts(self):
        row=self.bill["history"][0]["result"]
        row.update(ok=False,answer="PRIVATE",failure="timeout",usage={"total":0,"input":0,"output":0})
        self.bill["tokens"]=0
        self.ledger.write_text(json.dumps(self.bill))
        report=self.read(self.points)
        self.assertEqual(report["status"],"review")
        self.assertFalse(report["candidate_covered"])
        self.assertEqual(report["gates"]["model"]["timeouts"],1)
        self.assertEqual(report["gates"]["usage"]["zero_receipts"],1)
        self.assertEqual(report["gates"]["usage"]["failed_receipts"],1)
        self.assertEqual(report["gates"]["model"]["usable"],0)

    def test_first_probe_can_precede_first_completed_collection(self):
        for file in self.state.glob("*-health.jsonl"):
            file.unlink()
        starting=self.read(self.points[:1])
        self.assertEqual(starting["gates"]["schedule"]["state"],"wait")
        self.assertEqual(starting["status"],"wait")
        ended=self.read(self.points)
        self.assertEqual(ended["gates"]["schedule"]["state"],"review")

    def test_recovery_does_not_clear_schedule_failure(self):
        path=self.state/"20260101-health.jsonl"
        cycles=[json.loads(line) for line in path.read_text().splitlines()]
        cycles[1]["success"]=False
        cycles[2]["degraded"]=True
        path.write_text("".join(json.dumps(row)+"\n" for row in cycles))
        report=self.read(self.points)
        gate=report["gates"]["schedule"]
        self.assertEqual(gate["state"],"review")
        self.assertEqual((gate["failed"],gate["degraded"]),(1,1))
        self.assertEqual(gate["recovery"],dict(incidents=1,recovered=1,outstanding=0,
                                               changed_process=0,longest_s=7200))
        self.assertFalse(report["candidate_covered"])

    def test_cross_day_resource_and_account_gates(self):
        result=self.read(self.points)
        self.assertEqual(result["status"],"pass")
        self.assertTrue(result["candidate_covered"])
        self.assertEqual(result["gates"]["usage"]["largest_excess"],3)
        self.assertEqual(len(result["gates"]["usage"]["days"]),2)
        self.assertFalse(self.read(self.points,client="ffffffffffff")["candidate_covered"])
        self.points[0].pop("sampler_kib")
        self.assertEqual(self.read(self.points)["status"],"partial")
        self.ledger.write_text(json.dumps({**self.bill,"tokens":0}))
        self.assertEqual(self.read(self.points)["gates"]["usage"]["state"],"review")
        self.ledger.unlink()
        self.assertEqual(self.read(self.points)["status"],"review")


if __name__=="__main__":unittest.main()
