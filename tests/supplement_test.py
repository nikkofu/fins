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
    def test_same_day_different_time_and_changed_high_low(self):
        day=int(dt.datetime(2026,1,1,0,tzinfo=s.SH).timestamp()*1000)
        a=[day,2,4,1,3,20]
        b=[day+3600000,2,4,1,3.01,20]
        self.assertEqual(s.compare([a],[b])["overlap"],1)
        self.assertEqual(s.compare([a],[b])["mismatches"],0)
        later=[day+86400000,2,4,1,3,20]
        coverage=s.compare([a,later],[b])
        self.assertEqual((coverage["last_day"],coverage["matched_day"]),("2026-01-02","2026-01-01"))
        self.assertIsNone(s.compare([later],[b])["matched_day"])
        for index in range(1,5):
            altered=list(b)
            altered[index]+=0.09
            self.assertEqual(s.compare([a],[altered])["mismatches"],1)
            self.assertIsNone(s.compare([a],[altered])["matched_day"])
        with self.assertRaises(ValueError):s.compare([a,b],[])

    def test_symbol_specific_cache_survives_older_and_partial_replies(self):
        t=dt.datetime(2026,1,10,10,0,tzinfo=s.SH)
        def bar(lag):
            return [int((t-dt.timedelta(days=lag)).timestamp()*1000),1,2,1,2,50]
        fail={"error":"timeout"}
        with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),patch.object(s.time,"sleep"):
            path=Path(tmp)/"supplement-daily.json"
            def fetch(at,values):
                meta=dict(checked=at.isoformat(),days={},errors=[])
                with patch.object(s,"request",side_effect=values):
                    s.fetch_daily(["A","B"],at,at.date(),{},meta)
                return json.loads(path.read_text()),meta
            initial,_=fetch(t,[[bar(3),bar(2)],[bar(2)]])
            before=initial["data"]
            next_time=t+dt.timedelta(minutes=10)
            second,report=fetch(next_time,[[bar(4)],[bar(2)],fail,fail])
            self.assertEqual(second["data"],before)
            self.assertTrue(all(report["days"][k]["retained"] for k in before))
            latest,report=fetch(next_time,[[bar(3),bar(2),bar(1)],fail,fail])
            self.assertEqual(latest["data"]["A"]["checked"],next_time.isoformat())
            self.assertEqual(latest["data"]["B"]["checked"],t.isoformat())
            self.assertEqual(latest["data"]["B"],before["B"])
            self.assertTrue(report["days"]["B"]["retained"])
            self.assertFalse(report["days"]["A"]["retained"])
            contents=path.read_bytes()
            with patch.object(s,"request",side_effect=[fail]*4):
                meta=dict(checked=next_time.isoformat(),days={},errors=[])
                s.fetch_daily(["A","B"],next_time,next_time.date(),{"A":[[bar(2)[0],1,4,1,2,50]]},meta)
                self.assertNotIn("A",meta["days"])
                self.assertEqual(meta["days"]["B"]["checked"],t.isoformat())
            self.assertNotEqual(contents,path.read_bytes())
            path.write_text("corrupted")
            with patch.object(s,"request") as mock:
                meta=dict(checked=t.isoformat(),days={},errors=[])
                s.fetch_daily(["A","B"],t,t.date(),{},meta)
                self.assertEqual(meta["errors"],[["daily","invalid_cache"]])
                mock.assert_not_called()
                self.assertEqual(path.read_text(),"corrupted")

    def test_verified_close_continues_after_a_plausible_older_day(self):
        t=dt.datetime(2026,12,28,15,30,tzinfo=s.SH)
        def bar(lag):
            return [int((t-dt.timedelta(days=lag)).timestamp()*1000),1,2,1,2,50]
        def fetch(values,verified=True):
            with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),\
                    patch.object(s.time,"sleep"),patch.object(s,"request",side_effect=values) as calls:
                meta=dict(checked=t.isoformat(),days={},errors=[],close_verified=verified)
                end=t.date()+dt.timedelta(days=int(verified))
                s.fetch_daily(["A"],t,end,{"A":[bar(3),bar(0)]},meta)
                outcome=json.loads((s.STATE/"supplement-daily-status.json").read_text())["A"]
                return meta["days"]["A"],outcome,[c.args[0] for c in calls.call_args_list]
        today=[bar(3),bar(0)]
        selected,diag,order=fetch([[bar(3)],today])
        self.assertEqual(order,["tencent","baostock"])
        self.assertEqual(diag["observed"],{"tencent":"2026-12-25","baostock":"2026-12-28"})
        self.assertEqual(diag["issues"],["missing_close_day"])
        self.assertEqual(diag["checks"]["tencent"]["days_behind"],3)
        self.assertEqual(diag["checks"]["baostock"]["days_behind"],0)
        self.assertIsNotNone(dt.datetime.fromisoformat(diag["checks"]["tencent"]["finished"]).tzinfo)
        self.assertEqual((selected["source"],selected["matched_day"]),("baostock","2026-12-28"))
        for response in ({"error":"timeout"},[bar(4)],[bar(3)]):
            selected,diag,_=fetch([[bar(3)],response])
            self.assertEqual((selected["source"],selected["last_day"]),("tencent","2026-12-25"))
            self.assertEqual(diag["target"],"2026-12-28")
        self.assertEqual(fetch([today])[2],["tencent"])
        selected,diag,order=fetch([[bar(3)]],False)
        self.assertEqual(order,["tencent"])
        self.assertIsNone(diag["target"])
        self.assertIsNone(diag["checks"]["tencent"]["days_behind"])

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
                data=dict(captured=captured.isoformat(),plan=dict(day="20261225",open=True,confirmed=confirmed,next="20261228"),
                     inputs=dict(calendar=dict(item=[dict(date=day),dict(date="20261228")]),
                           quotes=dict(timestamp=asof,item=[dict(thscode="A",asof=asof,volume=1,last_price=5,
                              high_price=6,low_price=4,price_change_ratio_pct=1)])))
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
    def test_close_stands_alone_after_degraded_collection(self):
        now=dt.datetime(2026,12,25,16,0,tzinfo=s.SH)
        prior=now-dt.timedelta(minutes=30)
        stamp=int(prior.timestamp()*1000)
        quote=dict(thscode="A",asof=stamp,volume=5,last_price=3,high_price=4,low_price=2,price_change_ratio_pct=1)
        data=dict(captured=prior.isoformat(),plan=dict(day="20261225",open=True,confirmed=True,next="20261228"),
                  calendar=[dict(date="20261225"),dict(date="20261228")],quotes=dict(timestamp=stamp,item=[quote]))
        with tempfile.TemporaryDirectory() as d,patch.object(s,"STATE",Path(d)):
            p=s.STATE/"20261225-close.json"
            (s.STATE/"20261225.json").write_text(json.dumps({"plan":{"confirmed":False}}))
            p.write_text(json.dumps(data))
            self.assertEqual(s.close_evidence(now,["A"])["kind"],"archive")
            self.assertTrue(s.closed_day(now.astimezone(dt.timezone.utc),["A"]))
            self.assertFalse(s.closed_day(now-dt.timedelta(hours=1),["A"]))
            self.assertFalse(s.closed_day(now,["A","B"]))
            for invalid in (
                dict(calendar=[{"date":"20261225"}]),dict(calendar=[{"date":"20261228"}]),
                dict(plan={**data["plan"],"next":"20261229"}),dict(quotes=dict(timestamp=stamp+1,item=[quote])),
                dict(quotes=dict(timestamp=stamp,item=[{**quote,"last_price":8}])),
                dict(quotes=dict(timestamp=stamp,item=[{**quote,"volume":True}]))):
                p.write_text(json.dumps({**data,**invalid}))
                self.assertFalse(s.closed_day(now,["A"]))
            p.rename(s.STATE/"20261225.jsonl")
            self.assertFalse(s.closed_day(now,["A"]))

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
