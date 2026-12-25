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
                for hour in range(24):
                    pid,rss=(7,10+hour) if hour<12 else (9,20-hour//2)
                    stamp=dt.datetime.fromtimestamp(60+hour*3600,dt.timezone.utc).isoformat()
                    print(json.dumps(dict(pid=pid,rss_kib=rss,at=stamp,build="1234abc",next_delay_s=3600,
                        requests=3,success=True,cli_peak_kib=5,elapsed_ms=rss)),file=stream)
            r=report(log)
            self.assertEqual(r["verdict"],"complete")
            self.assertEqual(r["segment_delta_kib"],[11,-5])
            self.assertEqual(r["elapsed_p95_ms"],20)

            path=log.parent/"19700101-health.jsonl"
            lines=path.read_text().splitlines()
            path.write_text("\n".join(lines[:4]))
            sparse=report(log)
            self.assertEqual(sparse["verdict"],"review")
            self.assertIn("cycle_deadline_misses",sparse["checks"])
            path.write_text("\n".join([lines[0].replace("1234abc","1234def")]+lines[1:]))
            self.assertIn("version_review",report(log)["checks"])
            path.write_text("\n".join(lines))
            (log.parent/"19681231-health.jsonl").write_text("{incomplete")
            self.assertEqual(report(log)["malformed"],0)
            path.write_text("\n".join(lines).replace('"next_delay_s": 3600','"next_delay_s": 300'))
            self.assertIn("cycle_deadline_misses",report(log)["checks"])

if __name__=="__main__": unittest.main()
