"""Offline fixtures for independent instrument times and non-mutating preflight."""
import copy
import json
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class Snapshots(unittest.TestCase):
    def test_different_milliseconds_nullable_and_rollback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            raw=json.loads((ROOT/"examples/tier_snapshots.json").read_bytes())
            raw["source"]="SYNTHETIC_PRIVATE"
            one=raw["snapshots"][0]
            two=copy.deepcopy(one)
            two["thscode"]="000002.SZ"
            two["data"]["timestamp"]+=1
            three=copy.deepcopy(one)
            three["thscode"]="601288.SH"
            three["data"]={"timestamp":None,**{k:{} for k in ("super_large","large","medium","small")}}
            raw["snapshots"]+=[two,three]
            path=root/"snapshot.json"
            path.write_text(json.dumps(raw))
            def run(*args,ok=True,redacted=True):
                r=subprocess.run([BIN,"flows",*args],cwd=root,env={"PATH":"/usr/bin:/bin"},
                    text=True,capture_output=True,timeout=8)
                self.assertEqual(r.returncode==0,ok,(args,r.stderr[:100]))
                if redacted:
                    for marker in ("SYNTHETIC_PRIVATE","601398.SH","600.05"):
                        self.assertNotIn(marker,r.stdout+r.stderr)
                return json.loads(r.stdout) if ok else None
            report=run("verify-json",path)
            self.assertEqual([report[k] for k in ("provided","usable","groups","undated")],[3,2,2,1])
            self.assertFalse(report["imported"])
            self.assertFalse(report["authorization_verified"])
            pre=run("check","--snapshots",path,"--json")
            self.assertEqual([r["state"] for r in pre["sources"]],["partial","partial","partial"])
            self.assertFalse((root/"state").exists())
            self.assertTrue(run("import-json",path)["imported"])
            imported=root/"state/local-tier-snapshots.json"
            before=imported.read_bytes()
            newer,older,missing=run(redacted=False)
            self.assertEqual(newer["timestamp"]-older["timestamp"],1)
            self.assertEqual(set(newer["values"]),{"000002.SZ"})
            self.assertIn("notice",missing)
            self.assertEqual(older["levels"]["601398.SH"]["small"]["net"],0)
            self.assertIsNone(older["levels"]["601398.SH"]["medium"]["net"])
            self.assertEqual(older["coverage"]["net"],3)
            self.assertIn("已导入逐股快照",[s["kind"] for s in run("check","--json")["sources"]])
            for obj in (dict(timestamp=None),dict(timestamp=1704161100),
                        dict(timestamp=int(time.time()*1000)+30000),dict(unexpected="PRIVATE"),
                        dict(small=dict(inflow_amount=1,outflow_amount=2,net_amount=9))):
                bad=copy.deepcopy(raw)
                bad["snapshots"][0]["data"].update(obj)
                path.write_text(json.dumps(bad))
                run("import-json",path,ok=False)
                self.assertEqual(imported.read_bytes(),before)
            path.write_text(json.dumps({**raw,"snapshots":[one,one]}))
            run("import-json",path,ok=False)
            path.write_text(json.dumps({**raw,"snapshots":[three]}))
            self.assertEqual(run("verify-json",path)["usable"],0)
            run("import-json",path,ok=False)
            self.assertEqual(imported.read_bytes(),before)
            path.unlink()
            path.symlink_to(imported)
            run("verify-json",path,ok=False)
            self.assertEqual(imported.read_bytes(),before)


if __name__=="__main__":unittest.main()
