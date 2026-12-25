"""Independent post-fix window tests. No external services or live clocks."""
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import sys
import unittest

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
import soak


class Recovery(unittest.TestCase):
    def test_no_erasure(self):
        with TemporaryDirectory() as tmp:
            p=Path(tmp)/"sample.jsonl"
            baseline=dict(online=True,ready=True,build="a"*12,browser_ok=True,mock_ok=True)
            soak.record(p,dict(baseline,at=0,mock_ok=False))
            soak.record(p,dict(baseline,at=60,check_build="b"*12))
            self.assertEqual(soak.report(p,recovery=True)["checks"],["no_verified_pair"])
            for i in range(1442):
                at=120.3+i*60-(i%2)*.01
                item=dict(baseline,at=at,check_build="a"*12)
                if i==2:item["mock_ok"]=False
                if i==3:item["check_build"]="c"*12
                soak.record(p,item)
                if i==1439:
                    self.assertEqual(soak.report(p,recovery=True)["verdict"],"pending")
            self.assertEqual(soak.report(p)["mock_failures"],2)
            new=soak.report(p,recovery=True)
            self.assertEqual(new["minutes"],1440)
            self.assertEqual(new["mock_failures"],1)
            self.assertEqual(new["unpinned_tests"],1)
            self.assertEqual(new["first_sample"],120)
            self.assertEqual(new["verdict"],"review")

    def test_extend_one_log(self):
        with TemporaryDirectory() as tmp:
            main=Path(tmp)/"main"
            fixed=Path(tmp)/"fixed"
            soak.record(main,dict(at=0,online=True))
            soak.record(fixed,dict(at=120,online=True,ready=True,build="1"*12,browser_ok=True,mock_ok=False))
            clock=[180]
            def step(n):clock[0]+=n
            def probe():return dict(online=True,ready=True,build="1"*12)
            with patch.object(soak,"log",main),patch.object(soak,"release_log",fixed), \
                 patch.object(soak,"probe",probe),patch.object(soak.time,"time",lambda:clock[0]), \
                 patch.object(soak.time,"sleep",step),patch.object(soak,"fixture",lambda p:Path(tmp)), \
                 patch.object(soak,"benchmark",lambda b:{"browser_ok":True}),patch.object(soak,"mock_cli",lambda b:True):
                soak.sample(recovery=True)
                first=soak.report(fixed)
                second=soak.report(fixed,recovery=True)
                self.assertGreater(second["first_sample"],first["first_sample"])
                self.assertEqual(first["mock_failures"],1)
                self.assertEqual(second["mock_failures"],0)
                self.assertEqual(second["duration_s"],86400)
                self.assertEqual(second["browser_hours"],24)
                self.assertEqual(second["mock_hours"],24)
                self.assertEqual(second["minutes"],1440)
                before=fixed.read_bytes()
                soak.sample(recovery=True)
                self.assertEqual(before,fixed.read_bytes())


if __name__=="__main__":
    unittest.main()
