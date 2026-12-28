import datetime as dt
import json
from pathlib import Path
import sys
import tempfile
import unittest
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from usage_window import SH,report_usage


class UsageWindow(unittest.TestCase):
    def test_boundary_and_unknowns(self):
        mid=int(dt.datetime(2026,1,1,tzinfo=SH).timestamp())
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            def event(at,start,**kwargs):
                return dict(role="private",result=dict(at=at,started=start,input="private",
                            answer="private",provider="private",**kwargs))
            prev=dict(calls=4,history=[
                event(mid-11,mid-12),event(mid-5,mid-10),
                event(mid+3,mid-2,ok=True,usage=dict(input=4,cached=2,output=1,total=5)),
                event(mid+1,None)])
            today=dict(calls=4,history=[
                event(mid+2,mid+1,ok=False,reserved_tokens=11),
                event(mid+11,mid+3,ok=True,reserved_tokens=3,usage=dict(input=4,output=1,total=5)),
                event(mid+13,mid+12)],pending={"4":dict(started=mid+6,reserved_tokens=15)})
            (root/"20251231-agents.json").write_text(json.dumps(prev))
            (root/"20260101-agents.json").write_text(json.dumps(today))
            r=report_usage(root,mid-9.2,mid+10.8)
            self.assertNotIn("private",json.dumps(r))
            self.assertFalse(r["attribution_complete"])
            a,b=r["days"]
            self.assertEqual([a["before"],a["boundary"],a["unassigned"],b["after"]],[1,1,1,1])
            self.assertEqual(a["token_total"],5)
            self.assertIsNone(b["token_total"])
            t=r["totals"]
            self.assertEqual([t["attempts"],t["completed"],t["failed"],t["unfinished"]],[4,2,1,2])
            self.assertEqual(t["reserved_at_end"],29)
            self.assertEqual(t["unknown"],3)
            self.assertEqual(t["token_total"],5)
            self.assertEqual(t["cache_reads"],2)

    def test_inflight_ids_cannot_double_count_history(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder=Path(tmp)
            path=folder/"19700101-agents.json"
            for key in ("1","0","02","9","１２"):
                data=dict(calls=2,history=[dict(result=dict(call_id="1",started=10,at=11))],
                          pending={key:dict(started=15,reserved_tokens=12)})
                path.write_text(json.dumps(data))
                r=report_usage(folder,1,100)
                self.assertFalse(r["attribution_complete"])
                self.assertEqual(r["days"][0]["state"],"invalid")
                self.assertEqual(r["totals"]["attempts"],0)
            data["pending"]={"2":dict(started=15,reserved_tokens=12)}
            path.write_text(json.dumps(data))
            r=report_usage(folder,1,100)
            self.assertTrue(r["attribution_complete"])
            self.assertEqual(r["totals"]["attempts"],2)

    def test_calibration_stops_at_the_window_end(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            def task(start,at,size,reserve):
                return dict(result=dict(started=start,at=at,reserved_tokens=reserve,
                    ok=False,usage=dict(total=size,input=1,output=size-1)))
            events=[task(5,7,900,10),task(10,12,30,10),task(13,14,10,10),
                    task(16,17,12,None),task(20,25,40,30),task(30,55,500,10)]
            (root/"19700101-agents.json").write_text(json.dumps(dict(calls=len(events),history=events)))
            result=report_usage(root,10,45)
            for summary in [result["totals"],result["days"][0]]:
                self.assertEqual(summary["peak_tokens"],40)
                self.assertEqual(summary["comparable"],3)
                self.assertEqual(summary["above_reserve"],2)
                self.assertEqual(summary["excess_tokens"],30)
                self.assertEqual(summary["largest_excess"],20)
                self.assertEqual(summary["reserved_at_end"],10)
            empty=report_usage(root,29,45)["totals"]
            self.assertIsNone(empty["peak_tokens"])
            self.assertIsNone(empty["above_reserve"])
            self.assertIsNone(empty["excess_tokens"])

    def test_receipt_and_model_success_are_distinct(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            zero={"input":0,"output":0,"total":0}
            def row(n,**fields):
                return dict(result=dict(started=n,at=n+1,reserved_tokens=12,**fields))
            hist=[row(2,ok=False,failure="timeout",usage=zero,answer="PRIVATE"),
                  row(4,ok=False,failure="timeout"),row(6,ok=True,answer="PRIVATE"),
                  row(8,ok=True,answer="PRIVATE",superseded=True),row(10,ok=True,answer=" "),
                  row(12,ok=True,answer="PRIVATE",usage=zero)]
            (root/"19700101-agents.json").write_text(json.dumps(dict(calls=len(hist),history=hist)))
            report=report_usage(root,1,13)
            stats=report["totals"]
            self.assertEqual([stats[k] for k in ["usable","timeouts","failed","superseded","unfinished"]],[1,2,2,1,1])
            self.assertEqual([stats[k] for k in ["receipts","failed_receipts","zero_receipts","token_total"]],[1,1,1,0])
            self.assertNotIn("PRIVATE",json.dumps(report))

    def test_invalid_does_not_leak(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"19700101-agents.json").write_text('{"secret":"PRIVATE"}')
            r=report_usage(root,1,100)
            self.assertNotIn("PRIVATE",json.dumps(r))
            self.assertFalse(r["attribution_complete"])
            self.assertEqual(r["days"][0]["state"],"invalid")
            with self.assertRaises(ValueError):
                report_usage(root,0,86401)


if __name__=="__main__":unittest.main()
