import datetime as dt
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import source_report as src
from coverage_report import report, SH


class Sources(unittest.TestCase):
    def test_totals_privacy_and_retry(self):
        good=dict(attempts=2,success=1,retries=1,retry_success=1,failures={"dns":1})
        result=src.summarize([
            dict(requests=2,by_source={"quotes":good}),
            dict(requests=4,by_source={"quotes":good,"calendar":good}),
            dict(requests=1,by_source={"quotes":good}),
            dict(requests=3),dict(requests=2,by_source={"PRIVATE":dict(attempts=2,success=2,failures={})}),
            dict(requests=1,by_source={"heat":dict(attempts=1,success=0,failures={"PRIVATE":1})})])
        self.assertNotIn("PRIVATE",json.dumps(result))
        self.assertEqual(result["cycles"],dict(measured=1,legacy=1,invalid=2,unknown=2))
        self.assertEqual(result["total"],13)
        self.assertEqual(result["by_source"]["quotes"],good)
        for bad in [dict(success=True),dict(retry_success=2),dict(failures={"tls":1}),dict(extra=0)]:
            self.assertEqual(src.classification({"calendar":{**good,**bad}},2),"invalid")

    def test_same_window_and_legacy_labels(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            start=dt.datetime(2026,12,28,23,59,tzinfo=SH)
            log=root/"window-time.jsonl"
            log.write_text("".join(json.dumps(dict(at=start.timestamp()+n,online=True))+"\n"
                                   for n in [0,60,86405]))
            for n,reason in [(-1,"dns"),(0,"tls"),(60,"tls_handshake"),(86400,"certificate"),(86401,"dns")]:
                t=start+dt.timedelta(seconds=n)
                with (root/t.strftime("%Y%m%d-health.jsonl")).open("a") as f:
                    row=dict(at=t.isoformat(),success=False,requests=1,
                             by_source={"quotes":dict(attempts=1,success=0,failures={reason:1})})
                    f.write(json.dumps(row)+"\n")
            result=report(log,sources=True)
            detail=result.pop("sources")
            self.assertEqual(report(log),result)
            self.assertEqual(detail["total"],3)
            self.assertEqual(detail["by_source"]["quotes"]["failures"],dict(tls=1,tls_handshake=1,certificate=1))


if __name__=="__main__":unittest.main()
