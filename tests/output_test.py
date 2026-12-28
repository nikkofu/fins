"""CLI output must tolerate a closed consumer without masking unrelated failures."""
from pathlib import Path
import datetime as dt
import json
import os
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class CliOutput(unittest.TestCase):
    def test_closed_consumer_and_real_write_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            state=root/"state";state.mkdir()
            day=dt.datetime.now(dt.timezone(dt.timedelta(hours=8))).strftime("%Y%m%d")
            ledger=state/f"{day}-agents.json"
            ledger.write_text(json.dumps({"calls":0,"cache":{},"history":[]}))
            before=ledger.read_bytes()
            def invoke(args,dest):
                return subprocess.run([BIN,*args],cwd=root,env={"PATH":"/usr/bin:/bin"},
                    stdout=dest,stderr=subprocess.PIPE,timeout=8)
            for args in (["status"],["doctor"],["usage","--json",day],["flows","check"],["brief"],["version"]):
                read,write=os.pipe()
                os.close(read)
                try:result=invoke(args,write)
                finally:os.close(write)
                self.assertEqual(result.returncode,0,(args,result.stderr))
                self.assertNotIn(b"panicked",result.stderr)
            with ledger.open("rb") as bad:
                error=invoke(["version"],bad)
                self.assertNotEqual(error.returncode,0)
                self.assertNotIn(b"panicked",error.stderr)
            self.assertEqual(ledger.read_bytes(),before)
            self.assertEqual(json.loads(invoke(["usage","--json",day],subprocess.PIPE).stdout)["calls"],0)


if __name__=="__main__":unittest.main()
