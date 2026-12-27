"""Validate that regression jobs pin their inputs and never run arbitrary feed paths."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"scripts"))
import soak
from prepare_checks import FILES, digest


class Fixture(unittest.TestCase):
    def test_verification(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(soak, "root", Path(tmp)):
            build = "ab1200c0de23"
            base = Path(tmp)/"checks"/build
            for name in FILES:
                (base/name).parent.mkdir(parents=True, exist_ok=True)
                (base/name).write_bytes(b"sample")
            self.assertIsNone(soak.fixture({"build":"../../etc"}))
            self.assertIsNone(soak.fixture({"build":build}))
            manifest={"commit":build+"1"*28,"files":{k:digest(base/k) for k in FILES}}
            (base/"checks.json").write_text(json.dumps(manifest))
            self.assertEqual(soak.fixture({"build":build}), base.resolve())
            manifest["commit"]=build
            (base/"checks.json").write_text(json.dumps(manifest))
            self.assertIsNone(soak.fixture({"build":build}))
            manifest["commit"]=build+"1"*28
            (base/"checks.json").write_text(json.dumps(manifest))
            (base/"tests").rename(base/"saved-tests")
            (base/"tests").symlink_to(base/"saved-tests",target_is_directory=True)
            self.assertIsNone(soak.fixture({"build":build}))
            (base/"tests").unlink()
            (base/"saved-tests").rename(base/"tests")
            (base/"checks.json").rename(base/"metadata")
            (base/"checks.json").symlink_to(base/"metadata")
            self.assertIsNone(soak.fixture({"build":build}))
            (base/"checks.json").unlink()
            (base/"metadata").rename(base/"checks.json")
            self.assertEqual(soak.fixture({"build":build}),base.resolve())
            (base/FILES[0]).write_bytes(b"changed")
            self.assertIsNone(soak.fixture({"build":build}))
            (base/FILES[0]).unlink()
            (base/FILES[0]).symlink_to(base/FILES[1])
            self.assertIsNone(soak.fixture({"build":build}))

    def test_retry_not_erasure(self):
        with tempfile.TemporaryDirectory() as tmp:
            clock=[0.]
            def tick(seconds):
                clock[0]+=seconds
            path=Path(tmp)/"samples.jsonl"
            with patch.object(soak,"log",path),patch.object(soak,"release_log",Path(tmp)/"release"), \
                 patch.object(soak.time,"time",lambda:clock[0]),patch.object(soak.time,"sleep",tick), \
                 patch.object(soak,"probe",lambda:dict(ready=True,online=True,build="0000aabbccdd")), \
                 patch.object(soak,"fixture",lambda _:Path(tmp)),patch.object(soak,"benchmark",lambda _:{"browser_ok":True}), \
                 patch.object(soak,"mock_cli",lambda _:clock[0]>=100):
                soak.sample()
            summary=soak.report(path)
            self.assertEqual(summary["mock_hours"],24)
            self.assertEqual(summary["mock_failures"],1)
            self.assertIn("mock_failures",summary["checks"])
            self.assertEqual(summary["verdict"],"review")

if __name__=="__main__":
    unittest.main()
