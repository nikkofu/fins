from pathlib import Path
import sys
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
            with patch.object(s,"request",return_value={"2025-01-03":record(4,2)}):
                s.refresh("flow",symbols)
            self.assertTrue((s.STATE/"flow-archive"/f"{day}-main.csv").is_file())
    def test_revision(self):
        old={"A":{"day":record(1,1)}}
        partial={"A":{"day":{"main":2,"levels":{"small":2}}}}
        self.assertEqual(s.fill_missing(old,"day",partial),0)
        self.assertEqual(old["A"]["day"]["main"],1)
        self.assertEqual(s.fill_missing(old,"day",{"A":{"day":record(2,2)}}),1)
        self.assertEqual(old["A"]["day"]["main"],2)
    def test_no_target_no_request(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(s,"STATE",Path(tmp)),patch.object(s,"request") as mock:
            result=s.refresh("fill",["X"])
            self.assertTrue(result["errors"])
            mock.assert_not_called()

if __name__=="__main__":unittest.main()
