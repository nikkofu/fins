"""Cross-session counter-evidence uses just the archived plan and same-day rows."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

BINARY=Path(__file__).resolve().parents[1]/"target/release/fins"


class Followup(unittest.TestCase):
    def test_insufficient_or_conflicting_evidence_remains_visible(self):
        with tempfile.TemporaryDirectory() as folder:
            state=Path(folder)/"state"
            state.mkdir()
            plan=dict(day="20240102",next="20240103",confirmed=True,plans=[
                dict(symbol="S",trigger=11,invalidate=9,close=10)])
            case=state/"20240102-close.json"
            case.write_text(json.dumps({"plan":plan}))
            proof=state/"20240103-tracking.json"
            date=dt.datetime.fromisoformat("2024-01-03T10:11:00+08:00")
            ms=int(date.timestamp()*1000)
            item=plan["plans"][0]
            item.update(status="突破",price=12,observed=date.isoformat(),samples=0)
            def run():
                proof.write_text(json.dumps(plan))
                original={p:p.read_bytes() for p in state.iterdir()}
                stdout=subprocess.check_output([BINARY,"followup","20240102","--json"],
                                  cwd=folder,env={"PATH":"/usr/bin:/bin"},timeout=5)
                self.assertEqual(original,{p:p.read_bytes() for p in state.iterdir()})
                return json.loads(stdout)
            invalid=run()
            self.assertEqual(invalid["outcomes"][0]["reason"],"缺少有效采样次数")
            self.assertFalse(invalid["review_ready"])
            item.update(samples=1,first_asof=ms,last_asof=ms)
            missing=run()
            self.assertFalse(missing["review_ready"])
            self.assertEqual(missing["discrepancies"],1)
            bars=state/"history.json"
            bars.write_text(json.dumps({"S":[[ms,10,11,9,10,10]]}))
            conflict=run()
            self.assertTrue(conflict["outcomes"][0]["conflict"])
            self.assertFalse(conflict["review_ready"])
            bars.write_text(json.dumps({"S":[[ms,10,12,9,10,10]]}))
            resolved=run()
            self.assertTrue(resolved["review_ready"])
            self.assertEqual(resolved["source_proof"],"invalid")
            self.assertFalse(resolved["model_ready"])
            self.assertEqual(resolved["outcomes"][0]["observed"],"观察到突破")
            self.assertEqual(resolved["discrepancies"],0)
            case.write_text(json.dumps({"plan":{**plan,"plans":[dict(symbol="S",trigger=11,invalidate=9,close=10)]},
                "captured":"2024-01-02T15:05:00+08:00"}))
            legacy=run()
            self.assertTrue(legacy["review_ready"])
            self.assertEqual(legacy["source_proof"],"legacy")
            self.assertFalse(legacy["model_ready"])
            stdout=subprocess.check_output([BINARY,"followup","20240102"],cwd=folder,timeout=4)
            self.assertIn("仅供本地核对",stdout.decode())


if __name__=="__main__":unittest.main()
