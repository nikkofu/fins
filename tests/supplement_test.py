import datetime as dt
from pathlib import Path
import tempfile
import json
import unittest
from unittest.mock import patch
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import supplement as s

class ProviderTest(unittest.TestCase):
    def test_normalization(self):
        row=["2026-12-24",1,2,1,2,100]
        now=dt.date(2026,12,25)
        r=s.validate_bars([row,["2026-12-25",1,2,1,2,100]],now)
        self.assertEqual(len(r),1)
        self.assertEqual(s.compare(r,r)["mismatches"],0)
        self.assertEqual(s.compare(r,[[r[0][0],1,2,1,1,100]])["mismatches"],1)
        with self.assertRaises(ValueError):s.validate_bars([row,row],now)
    def test_one_date(self):
        day,csv=s.merge_flow({"a":{"2026-12-24":0},"b":{"2026-12-23":2}})
        self.assertEqual(day,"2026-12-24")
        self.assertIn("b,2026-12-24,\r\n",csv)
    def test_flow_levels(self):
        day=dt.date(2026,12,24)
        record={"日期":day,"主力净流入-净额":42,"超大单净流入-净额":16,
                "大单净流入-净额":26,"小单净流入-净额":0}
        series=s.flow_rows([record],day+dt.timedelta(days=1))
        count,details=s.level_file({"A":series},str(day))
        self.assertEqual(count,3)
        self.assertIn("small,,,0.0",details)
        self.assertNotIn("medium",details)
        self.assertIn("42.0",s.merge_flow({"A":series})[1])
        self.assertEqual(s.flow_rows([record],day),{})
        with self.assertRaises(ValueError):
            s.flow_rows([record,record],day+dt.timedelta(days=1))
    def test_close_requires_calendar_capture_and_every_symbol(self):
        now=dt.datetime(2026,12,25,15,5,tzinfo=s.SH)
        stamp=int(now.timestamp()*1000)
        with tempfile.TemporaryDirectory() as d,patch.object(s,"STATE",Path(d)):
            path=s.STATE/"20261225.json"
            def check(asof=stamp,day="20261225",confirmed=True,expected=("A",),captured=now):
                data=dict(captured=captured.isoformat(),plan=dict(day="20261225",confirmed=confirmed),
                     inputs=dict(calendar=dict(item=[dict(date=day)]),
                           quotes=dict(item=[dict(thscode="A",asof=asof,volume=1)])))
                path.write_text(json.dumps(data))
                return s.closed_day(now,expected)
            self.assertFalse(s.closed_day(now,["A"]))
            self.assertTrue(check())
            self.assertFalse(check(day="20261224"))
            self.assertFalse(check(confirmed=False))
            self.assertFalse(check(expected=["A","B"]))
            self.assertFalse(check(asof=stamp-600000))
            self.assertFalse(check(asof=stamp+11000))
            self.assertFalse(check(captured=now+dt.timedelta(seconds=1)))
            self.assertFalse(s.closed_day(now-dt.timedelta(hours=1),["A"]))
    def test_same_day_only_after_close(self):
        day=dt.date(2026,12,25)
        row={"日期":day,"主力净流入-净额":9}
        self.assertEqual(s.flow_rows([row],day),{})
        self.assertEqual(s.flow_rows([row],day+dt.timedelta(days=1))[str(day)]["main"],9)
    def test_fallback_and_cooldown(self):
        with tempfile.TemporaryDirectory() as d,patch.object(s,"STATE",Path(d)):
            ts=int((dt.datetime.now(s.SH)-dt.timedelta(days=1)).timestamp()*1000)
            with patch.object(s.time,"sleep"),patch.object(s,"request",side_effect=[
                {"error":"timeout"},[[ts,1,2,1,2,10]],{"error":"Push2RateLimitError"}]) as spy:
                result=s.refresh("all",["A"])
                self.assertEqual(result["days"]["A"]["source"],"baostock")
                self.assertEqual(s.refresh("flow",["A"])["errors"][0][1],"cooldown")
                self.assertEqual(spy.call_count,3)

if __name__=="__main__":unittest.main()
