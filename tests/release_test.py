"""No real launch jobs, power assertions, accounts or credentials."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"scripts"))
import release
import soak

ID="012345abcdef"


class Pin(unittest.TestCase):
    def test_pin_survives_rebuild_and_fails_on_mismatch(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(release,"verified",return_value=True):
            root=Path(tmp)
            exe=root/"target/release/fins"
            exe.parent.mkdir(parents=True)
            exe.write_text("#!/bin/sh\necho "+ID+"\n")
            exe.chmod(0o700)
            self.assertEqual(release.prepare(root),ID)
            pinned=release.check(ID,root)
            exe.write_text("#!/bin/sh\necho bbbbbbbbbbbb\n")
            self.assertEqual(release.version(pinned),ID)
            self.assertEqual(release.check(ID,root),pinned)
            self.assertEqual(release.prepare(root),"bbbbbbbbbbbb")
            pinned.chmod(0o700)
            pinned.write_text("#!/bin/sh\nexit 4\n")
            with self.assertRaises(ValueError):release.check(ID,root)
            with self.assertRaises(ValueError):release.check("../unsafe",root)

    def test_ac_is_optional_and_bounded(self):
        with patch.object(soak.time,"time",return_value=100),patch.object(soak.subprocess,"Popen") as child:
            with soak.ac_assertion(False,200):pass
            with soak.ac_assertion(True,99):pass
            child.assert_not_called()
            child.return_value.poll.return_value=None
            with soak.ac_assertion(True,160):
                cmd=child.call_args.args[0]
                self.assertEqual(cmd[1:3],["-s","-w"])
                self.assertEqual(cmd[-2:],["-t","60"])
                self.assertNotIn("-d",cmd)
            child.return_value.terminate.assert_called_once()

    def test_named_window(self):
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"window-abc.jsonl"
            clock=[6000.]
            def tick(n):clock[0]+=n
            def probe():return dict(ready=True,online=True,build=ID,late=False)
            with patch.object(soak,"verified",return_value=True),patch.object(soak,"fixture",return_value=Path(tmp)), \
                patch.object(soak.time,"sleep",tick),patch.object(soak.time,"time",lambda:clock[0]), \
                patch.object(soak,"power_source",return_value="ac"),patch.object(soak,"sampler_memory",return_value=40),patch.object(soak,"probe",probe), \
                patch.object(soak,"benchmark",return_value=dict(browser_ok=True,browser_kib=100)), \
                patch.object(soak,"mock_cli",return_value=True):
                soak.named_window(path,ID,False)
                status=soak.report(path)
                self.assertEqual(status["minutes"],1440)
                self.assertEqual(status["mock_hours"],24)
                self.assertEqual(status["duration_s"],86400)
                self.assertEqual(status["guard_samples"],0)
                self.assertEqual(status["verdict"],"review") # no matching health data
                before=path.read_bytes()
                soak.named_window(path,ID,False)
                self.assertEqual(before,path.read_bytes())
                with self.assertRaises(ValueError):soak.named_window(path,"012345abcdef0",False)


if __name__=="__main__":
    unittest.main()
