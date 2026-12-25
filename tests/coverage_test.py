import datetime as dt
import json
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from coverage_report import report

class Coverage(unittest.TestCase):
    def test_gap(self):
        with tempfile.TemporaryDirectory() as temp:
            log=Path(temp)/"soak.jsonl"
            log.write_text('{"at":0,"online":true}\n{bad\n{"at":86400,"online":true}\n')
            r=report(log)
            self.assertEqual((r["verdict"],r["malformed"],r["missing_minutes"]),("review",1,1439))
    def test_window(self):
        with tempfile.TemporaryDirectory() as temp:
            log=Path(temp)/"soak.jsonl"
            self.assertEqual(report(log)["verdict"],"pending")
            with log.open("w") as stream:
                for i in range(1441):
                    row={"at":i*60,"online":True}
                    if i%60==0:
                        row.update(browser_ok=True,mock_ok=True,browser_kib=30)
                    print(json.dumps(row),file=stream)
            with (log.parent/"19700101-health.jsonl").open("w") as stream:
                for pid,rss in [(7,10),(7,12),(9,5),(9,4)]:
                    print(json.dumps(dict(pid=pid,rss_kib=rss,at="1970-01-01T00:01:00+00:00",
                        requests=3,success=True,cli_peak_kib=5,elapsed_ms=rss)),file=stream)
            r=report(log)
            self.assertEqual(r["verdict"],"complete")
            self.assertEqual(r["segment_delta_kib"],[2,-1])
            self.assertEqual(r["elapsed_p95_ms"],12)

if __name__=="__main__": unittest.main()
