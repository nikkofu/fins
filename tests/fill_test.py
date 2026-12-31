from pathlib import Path
import sys
import json
import tempfile
import unittest
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import supplement as s


def record(main, value):
    return {"main":main, "levels":{k:value for k in s.TIERS}}


class Fill(unittest.TestCase):
    def test_resume_without_mixing(self):
        day="2025-01-02"
        older="2024-12-31"
        symbols=["A","B","C"]
        first=[{day:record(1,0)},{"error":"Push2RateLimitError"}]
        second=[{older:record(42,12),day:record(9,4)},{older:record(30,10)}]
        with tempfile.TemporaryDirectory() as tmp, patch.object(s,"STATE",Path(tmp)), patch.object(s.time,"sleep"):
            with patch.object(s,"request",side_effect=first) as mock:
                r=s.refresh("flow",symbols)
                self.assertEqual(mock.call_count,2)
                self.assertEqual(r["flow"]["covered"],1)
                s.refresh("fill",symbols)
                self.assertEqual(mock.call_count,2)
            clock=patch.object(s.time,"time",return_value=s.flow_limit()[0]+1)
            clock.start()
            self.addCleanup(clock.stop)
            with patch.object(s,"request",side_effect=second) as mock:
                r=s.refresh("fill",symbols)
                self.assertEqual([a.args[1] for a in mock.call_args_list],["B","C"])
                self.assertEqual(r["flow"]["day"],day)
                self.assertEqual(r["flow"]["net_cells"],8)
                self.assertEqual(r["flow"]["covered"],2)
                self.assertTrue(r["errors"])
            (s.STATE/"supplement-flows.csv").write_text("interrupted write")
            cache,last=s.read_flows(symbols)
            self.assertEqual(last,day)
            self.assertEqual(cache["A"][day]["levels"]["small"],0)
            self.assertEqual(cache["B"][day]["main"],9)
            self.assertFalse(cache["C"])
            with patch.object(s,"request",return_value={day:record(2,6)}) as mock:
                r=s.refresh("fill",symbols)
                self.assertEqual(r["flow"]["covered"],3)
                self.assertEqual(mock.call_count,1)
                r=s.refresh("fill",symbols)
                self.assertEqual(mock.call_count,1)
                self.assertEqual(r["attempts"],0)
            canonical=json.loads((s.STATE/"supplement-flow-pair.json").read_text())
            (s.STATE/"supplement-flows.csv").write_text("broken mirror")
            (s.STATE/"supplement-flow-levels.csv").write_text("broken mirror")
            with patch.object(s,"request",return_value={"2025-01-03":record(4,2)}):
                s.refresh("flow",symbols)
            for field,suffix in (("main","main"),("tiers","levels")):
                self.assertEqual((s.STATE/"flow-archive"/f"{day}-{suffix}.csv").read_bytes(),
                                 canonical[field].encode())
    def test_revision(self):
        old={"A":{"day":record(1,1)}}
        partial={"A":{"day":{"main":2,"levels":{"small":2}}}}
        self.assertEqual(s.fill_missing(old,"day",partial),0)
        self.assertEqual(old["A"]["day"]["main"],1)
        self.assertEqual(s.fill_missing(old,"day",{"A":{"day":record(2,2)}}),1)
        self.assertEqual(old["A"]["day"]["main"],2)
    def test_same_total_is_not_enough_to_merge_revised_tiers(self):
        original={"A":{"day":record(1,1)}}
        partial={"A":{"day":{"main":1,"levels":{"small":4}}}}
        errors=[]
        self.assertEqual(s.fill_missing(original,"day",partial,errors),0)
        self.assertEqual(errors[0][-1],"partial_revision")
        self.assertEqual(original["A"]["day"]["levels"]["small"],1)

    def test_damage_and_cooldown_never_send_a_request(self):
        day="2025-01-02"
        with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),patch.object(s,"request") as mock:
            mock.return_value={"error":"Push2RateLimitError"}
            s.refresh("flow",["A"])
            status=s.STATE/"supplement-flow-status.json"
            actual=json.loads(status.read_text())["last_requested"]
            self.assertTrue(actual)
            mock.reset_mock()
            s.refresh("flow",["A"])
            now=json.loads(status.read_text())
            self.assertEqual(now["last_requested"],actual)
            self.assertEqual(now["attempts"],0)
            self.assertEqual(now["issues"],["cooldown"])
            cooldown=s.STATE/"eastmoney.cooldown"
            for raw in ("nan","-1","infinity","bad"):
                cooldown.write_text(raw)
                self.assertEqual(s.refresh("flow",["A"])["errors"][0][-1],"invalid_cooldown")
            cooldown.unlink()
            # The other half of the interrupted mirror still enforces its deadline.
            self.assertEqual(s.refresh("flow",["A"])["errors"][0][-1],"cooldown")
            clock=patch.object(s.time,"time",return_value=s.flow_limit()[0]+1)
            clock.start()
            self.addCleanup(clock.stop)
            data={"A":{day:record(1,1)}}
            main=s.merge_flow(data)[1]
            tiers=s.level_file(data,day)[1]
            pair=s.STATE/"supplement-flow-pair.json"
            for x,y in [(main,tiers.replace(day,"2025-01-03")),
                (main,tiers.replace(s.SOURCE,"other")),
                (main,tiers+tiers.splitlines()[1]),
                (main.replace("1.0","1.0000000000000000001").replace(",1\r\n",",1.00000000000000001\r\n"),tiers),
                (main,tiers.replace("net_yuan","net"))]:
                pair.write_text(json.dumps({"main":x,"tiers":y}))
                before=pair.read_bytes()
                self.assertEqual(s.refresh("flow",["A"])["errors"][0][-1],"invalid_cache")
                self.assertEqual(pair.read_bytes(),before)
            mock.assert_not_called()

    def test_backoff_is_shared_bounded_and_reset_only_by_usable_data(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),\
                patch.object(s.time,"time",return_value=1700000000.) as clock,\
                patch.object(s,"request",return_value={"error":"Push2RateLimitError"}) as request:
            day="2025-01-02"
            data={"A":{day:record(1,1)},"B":{}}
            original=s.STATE/"supplement-flows.csv"
            original.write_text(s.merge_flow(data)[1])
            (s.STATE/"supplement-flow-levels.csv").write_text(s.level_file(data,day)[1])
            before=original.read_bytes()
            for index,hours in enumerate((1,2,4,8,16,24,24),1):
                meta=s.refresh("fill",["A","B"])
                self.assertEqual(request.call_count,index)
                self.assertEqual(request.call_args.args[1],"B")
                level=min(index,6)
                self.assertEqual(meta["backoff_level"],level)
                boundary=clock.return_value+hours*3600
                self.assertEqual(s.flow_limit(),(boundary,level))
                last=meta["last_requested"]
                clock.return_value=boundary-1
                for mode in ("flow","fill"):
                    blocked=s.refresh(mode,["A","B"])
                    self.assertEqual(blocked["attempts"],0)
                    self.assertEqual(blocked["errors"],[["eastmoney","cooldown"]])
                    self.assertEqual(request.call_count,index)
                    status=json.loads((s.STATE/"supplement-flow-status.json").read_text())
                    self.assertEqual((status["last_requested"],status["backoff_level"]),(last,level))
                    self.assertEqual(original.read_bytes(),before)
                clock.return_value=boundary
            request.return_value={"2024-12-31":record(2,1)}
            self.assertEqual(s.refresh("fill",["A","B"])["errors"][0][-1],"missing_target_date")
            self.assertEqual(s.flow_limit()[1],6)
            request.return_value={day:record(2,2)}
            result=s.refresh("fill",["A","B"])
            self.assertEqual(result["flow"]["net_cells"],8)
            self.assertEqual(s.flow_limit(),(0,0))
            self.assertEqual(s.refresh("fill",["A","B"])["attempts"],0)
            self.assertEqual(request.call_count,9)

    def test_old_and_new_limit_files_preserve_stricter_boundary(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),\
                patch.object(s.time,"time",return_value=1700000000.) as clock,patch.object(s,"request") as request:
            until=clock.return_value+3600
            (s.STATE/"eastmoney.cooldown").write_text(str(until))
            self.assertEqual(s.flow_limit(),(until,0))
            stamp=s.dt.datetime.fromtimestamp(clock.return_value,s.SH).isoformat()
            (s.STATE/"supplement-flow-status.json").write_text(json.dumps(
                dict(last_requested=stamp,issues=["Push2RateLimitError"])))
            self.assertEqual(s.flow_limit(),(until,1))
            self.assertEqual(s.refresh("flow",["A"])["attempts"],0)
            self.assertEqual(s.flow_limit(),(until,1))
            extra=s.STATE/"eastmoney-backoff.json"
            extra.write_text(json.dumps(dict(backoff_level=2,until=until+1)))
            self.assertEqual(s.flow_limit(),(until+1,2))
            (s.STATE/"eastmoney.cooldown").write_text(str(until+2))
            self.assertEqual(s.flow_limit(),(until+2,2))
            for item in (None,{"backoff_level":True,"until":1},{"backoff_level":1,"until":0},
                         {"backoff_level":7,"until":2},{"backoff_level":1,"until":"bad"},
                         {"backoff_level":1,"until":float("nan")}):
                extra.write_text(json.dumps(item))
                self.assertEqual(s.refresh("flow",["A"])["errors"],[["eastmoney","invalid_cooldown"]])
            extra.unlink()
            extra.symlink_to(s.STATE/"nonexistent")
            self.assertEqual(s.refresh("flow",["A"])["attempts"],0)
            request.assert_not_called()

    def test_partial_progress_does_not_cancel_a_rate_limit(self):
        day="2025-01-02"
        with tempfile.TemporaryDirectory() as tmp,patch.object(s,"STATE",Path(tmp)),\
                patch.object(s.time,"time",return_value=1700000000.),patch.object(s.time,"sleep"),\
                patch.object(s,"request",side_effect=[{day:record(0,0)},{"error":"Push2RateLimitError"}]):
            s.save_limit(1699999990.,2)
            result=s.refresh("flow",["A","B"])
            self.assertEqual(result["flow"]["covered"],1)
            self.assertEqual(s.flow_limit(),(1700000000+4*3600,3))

    def test_no_target_no_request(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(s,"STATE",Path(tmp)),patch.object(s,"request") as mock:
            result=s.refresh("fill",["X"])
            self.assertTrue(result["errors"])
            mock.assert_not_called()

if __name__=="__main__":unittest.main()
