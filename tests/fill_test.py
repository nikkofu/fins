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
            (s.STATE/"eastmoney.cooldown").unlink()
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

    def test_no_target_no_request(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(s,"STATE",Path(tmp)),patch.object(s,"request") as mock:
            result=s.refresh("fill",["X"])
            self.assertTrue(result["errors"])
            mock.assert_not_called()

if __name__=="__main__":unittest.main()
