"""Run both windows with a fake clock, no external services or billing."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import soak

class Windows(unittest.TestCase):
    def test_two_windows(self):
        with tempfile.TemporaryDirectory() as temp:
            original=Path(temp)/"original.jsonl"
            version=Path(temp)/"version.jsonl"
            soak.record(original,dict(at=0,online=True))
            clock=[60]
            def sleep(seconds):clock[0]+=seconds-0.04
            def probe():
                return dict(online=True,ready=clock[0]>=180,late=False,build="abcdef0")
            with patch.object(soak,"log",original),patch.object(soak,"release_log",version), \
                patch.object(soak.time,"time",lambda:clock[0]),patch.object(soak.time,"sleep",sleep), \
                patch.object(soak,"probe",probe),patch.object(soak,"fixture",lambda _:Path(temp)),patch.object(soak,"benchmark",lambda _:{"browser_ok":True}), \
                patch.object(soak,"mock_cli",lambda _:True):
                soak.sample()
                counts=tuple(len(soak.points(p)[0]) for p in (original,version))
                self.assertEqual(counts,(1441,1441))
                self.assertAlmostEqual(soak.points(version)[0][0]["at"],181.96)
                self.assertEqual(soak.report(version)["missing_minutes"],0)
                self.assertEqual(soak.report(version)["mock_hours"],24)
                soak.sample()
                self.assertEqual(counts,tuple(len(soak.points(p)[0]) for p in (original,version)))

if __name__=="__main__":unittest.main()
