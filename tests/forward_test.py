"""Verify chronology, exclusions and an isolated prospective observation against the release CLI."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

BIN=Path(__file__).resolve().parents[1]/"target/release/fins"
SH=dt.timezone(dt.timedelta(hours=8))
SYMBOL="600000.SH"


def at(day,hour):
    return dt.datetime.strptime(day,"%Y%m%d").replace(tzinfo=SH,hour=hour)


def close(day,nxt,selected=True,threshold=0.5):
    t=at(day,16)
    ts=int(t.timestamp()*1000)
    price=10.75 if selected else 10.5
    rules=dict(symbols=[SYMBOL],min_gain=threshold,max_gain=4.0,min_position=.75,min_breadth=.5)
    item=dict(symbol=SYMBOL,trigger=11.0,invalidate=10.0,close=price)
    screen=dict(symbol=SYMBOL,passes=selected,gain=2.0,position=price-10,
                reason="个股条件满足" if selected else "价格位置 50.00% 低于 75%")
    quote=dict(thscode=SYMBOL,last_price=price,high_price=11,low_price=10,
               price_change_ratio_pct=2,asof=ts,volume=100)
    plan=dict(day=day,next=nxt,confirmed=True,open=True,rules=rules,screens=[screen],
              breadth=1.0,plans=[item] if selected else [],reasons=[])
    return dict(plan=plan,captured=t.isoformat(),quotes=dict(timestamp=ts,item=[quote]),
                calendar=[{"date":day},{"date":nxt}])


class Forward(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.state=self.root/"state"
        self.state.mkdir()
        config=self.root/"fins.toml"
        config.write_text('symbols=["600000.SH"]\ngoal="synthetic"\nmin_gain=0.5\nmax_gain=4.0\n'
                          'min_breadth=0.5\ninterval_seconds=300\n')
        dates=[(dt.date(2024,1,1)+dt.timedelta(days=i)).strftime("%Y%m%d") for i in range(80)]
        data=dict(source="fuyao",adjust="forward",captured="2024-04-01T11:00:00+08:00",
                  dates=dates,bars={SYMBOL:{day:[10,11,10,10.5,10] for day in dates}})
        self.write("validation-input.json",data)
        subprocess.check_output([BIN,"validate"],cwd=self.root,timeout=6,env={"PATH":"/usr/bin:/bin"})
        report=json.loads((self.state/"validation.json").read_text())
        original=self.state/"experiments"/(report["experiment"]+".json")
        payload=json.loads(original.read_text())
        # Backdate only the synthetic fixture in this temporary workspace.
        self.id="20250102-163000-000000000-12345"
        report["experiment"]=payload["id"]=self.id
        self.write("experiments/"+self.id+".json",payload)
        self.write("validation.json",report)
        config.unlink()

    def write(self,name,data):
        (self.state/name).write_text(json.dumps(data))

    def run_audit(self,*args,ok=True):
        def snapshot():
            return {f:f.read_bytes() for f in self.state.rglob("*") if f.is_file()}
        before=snapshot()
        result=subprocess.run([BIN,"validate","--forward",*args,"--json"],cwd=self.root,
                         env={"PATH":"/usr/bin:/bin"},capture_output=True,text=True,timeout=5)
        self.assertEqual(result.returncode==0,ok,result.stderr)
        self.assertNotIn("PRIVATE",result.stderr+result.stdout)
        self.assertEqual(before,snapshot())
        return json.loads(result.stdout) if ok else None

    def test_strict_cutoff_calendar_gaps_and_rule_change(self):
        self.write("20250102-close.json",close("20250102","20250103"))
        self.write("20991231-close.json",{"PRIVATE":"future"})
        self.assertEqual(self.run_audit()["days"],[])
        self.write("20250103-close.json",close("20250103","20250106"))
        self.write("20250107-close.json",close("20250107","20250108",False))
        self.write("20250108-close.json",close("20250108","20250109",threshold=.8))
        self.write("20250109-close.json",{"PRIVATE":"broken"})
        result=self.run_audit()
        self.assertEqual(result["recorded"],4)
        self.assertEqual(result["missing"],1)
        self.assertEqual(result["excluded"],3)
        self.assertEqual(result["review"],1)
        self.assertEqual(result["no_candidates"],1)
        self.assertEqual(result["matched"],0)
        self.assertEqual([r["state"] for r in result["days"]],[
             "invalid_close","rules_changed","no_candidates","missing_close","target_unverified"])
        self.assertEqual(self.run_audit(self.id)["days"],result["days"])
        self.run_audit("../outside",ok=False)
        latest=self.state/"validation.json"
        content=json.loads(latest.read_text())
        content["min_gain"]=99
        self.write("validation.json",content)
        self.run_audit(ok=False)
        self.assertEqual(self.run_audit(self.id)["days"],result["days"])

    def test_target_poll_and_history_conflict(self):
        source=close("20250103","20250106")
        self.write("20250103-close.json",source)
        self.write("20250106-close.json",close("20250106","20250107",False))
        record=source["plan"]
        t=at("20250106",10)
        tick=int(t.timestamp()*1000)
        record["plans"][0].update(samples=2,first_asof=tick,last_asof=tick+60000,status="到期未观察到越界")
        self.write("20250106-tracking.json",record)
        self.write("history.json",{SYMBOL:[[tick,10.5,11,10,10.5,100]]})
        result=self.run_audit()
        self.assertEqual((result["candidates"],result["matched"]),(1,1))
        self.assertEqual(result["outcomes"],{"到期未观察到越界":1})
        self.write("history.json",{SYMBOL:[[tick,10.5,11,10,10.6,100]]})
        mismatch=self.run_audit()
        self.assertEqual(mismatch["matched"],0)
        self.assertFalse(mismatch["days"][-1]["outcomes"][0]["target_prices_match"])
        self.write("history.json",{SYMBOL:[[tick,10.5,12,10,10.5,100]]})
        changed=self.run_audit()
        self.assertEqual((changed["matched"],changed["review"]),(0,1))
        self.assertEqual(changed["outcomes"],{})
        self.assertTrue(changed["days"][-1]["outcomes"][0]["sampling_gap"])
        self.write("20250106-tracking.json",{"PRIVATE":"wrong"})
        self.assertEqual(self.run_audit()["matched"],0)

    def test_no_peeking_before_the_target_day(self):
        future="20991231"
        self.write("20250103-close.json",close("20250103",future))
        self.write(future+"-close.json",close(future,"21000101",False))
        self.write(future+"-tracking.json",{"PRIVATE":"unavailable"})
        result=self.run_audit()
        self.assertEqual(result["waiting"],1)
        self.assertEqual(result["recorded"],1)
        self.assertEqual(result["days"][0]["state"],"waiting")
        self.assertNotIn("outcomes",result["days"][0])
        self.assertEqual(result["outcomes"],{})

    def test_future_experiment_is_not_a_valid_freeze(self):
        archive=json.loads((self.state/"experiments"/(self.id+".json")).read_text())
        for prefix in ["20991228","20240331"]:
            archive["id"]=prefix+self.id[8:]
            self.write("experiments/"+archive["id"]+".json",archive)
            self.run_audit(archive["id"],ok=False)


if __name__=="__main__":unittest.main()
