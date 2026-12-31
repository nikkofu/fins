"""CLI health reports can disclose only the source and error categories we know."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class RequestHealth(unittest.TestCase):
    def test_rolling_aggregate_has_no_source_payload(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            state=root/"state"
            state.mkdir()
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            t=dt.datetime.now(dt.timezone(dt.timedelta(hours=8)))-dt.timedelta(seconds=10)
            def event(n,**fields):
                return dict(at=(t+dt.timedelta(seconds=n)).isoformat(),success=True,requests=2,
                            body="PRIVATE",**fields)
            good=dict(attempts=2,success=2,failures={})
            records=[event(0),event(1,by_source={"quotes":dict(attempts=2,success=1,failures=dict(timeout=1))}),
                     event(2,by_source={"quotes":good}),event(3,by_source={"PRIVATE":good}),
                     event(4,by_source={"quotes":dict(attempts=2,success=1,failures={"PRIVATE":1})}),
                     event(5,by_source={"quotes":dict(attempts=2,success=1,failures={})})]
            path=state/(t.strftime("%Y%m%d")+"-health.jsonl")
            path.write_text("".join(json.dumps(v)+"\n" for v in records))
            before=path.read_bytes()
            raw=subprocess.check_output([BIN,"health"],cwd=root,timeout=5,env={"PATH":"/usr/bin:/bin"})
            self.assertNotIn(b"PRIVATE",raw)
            self.assertEqual(before,path.read_bytes())
            summary=json.loads(raw)["request_summary"]
            self.assertEqual(summary["legacy_cycles"],1)
            self.assertEqual(summary["invalid_cycles"],3)
            self.assertEqual(summary["measured_cycles"],2)
            market=summary["sources"]["quotes"]
            self.assertEqual(market["attempts"],4)
            self.assertEqual(market["failures"],dict(timeout=1))
            self.assertEqual(market["recovered_cycles"],1)
            self.assertFalse(market["last_failed"])


if __name__=="__main__":unittest.main()
