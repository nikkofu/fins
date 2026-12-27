"""Local supervisors and public report controls. No credentials, power assertions or real services."""
import contextlib
import fcntl
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

SCRIPTS=Path(__file__).resolve().parents[1]/"scripts"
sys.path.insert(0,str(SCRIPTS))
import session
import soak

ID="012345abcdef"

class Session(unittest.TestCase):
    def test_local_and_published_runs_have_independent_markers(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(soak,"root",Path(tmp)), \
                patch.object(session,"STATE",Path(tmp)),patch.object(soak,"publish") as publish, \
                contextlib.redirect_stdout(io.StringIO()):
            folder=Path(tmp)
            path=folder/"window-example.jsonl"
            local,done=session.sampling(ID,"example")
            remote,sent=session.sampling(ID,"example",False,True)
            self.assertNotIn("--sync",local)
            self.assertNotIn("--ac-only",local)
            self.assertIn("--sync",remote)
            self.assertNotIn("--sync",session.sampling()[0])
            self.assertIn("--ac-only",session.sampling(ID,"example",True)[0])
            self.assertNotEqual(sent,done)
            (folder/"example.sent").touch()
            self.assertFalse(sent.exists() or done.exists())
            soak.record(path,dict(at=0,online=True,expected=ID,build=ID))
            windows=[(path,"fixed")]
            with self.assertRaises(RuntimeError):
                soak.finalize(windows,"example",True)
            self.assertFalse(done.exists() or sent.exists())
            soak.record(path,dict(at=86400,online=False))
            raw=path.read_bytes()
            soak.finalize(windows,"example",False)
            publish.assert_not_called()
            self.assertTrue(done.exists())
            self.assertFalse(sent.exists())
            publish.side_effect=RuntimeError("offline")
            with self.assertRaises(RuntimeError):
                soak.finalize(windows,"example",True)
            self.assertFalse(sent.exists())
            publish.reset_mock()
            publish.side_effect=None
            soak.finalize(windows,"example",True)
            self.assertEqual([c.args[0] for c in publish.call_args_list],[10,7])
            self.assertTrue(sent.exists())
            self.assertEqual(path.read_bytes(),raw)

    def test_offline_checks_receive_no_tokens(self):
        with patch.dict(os.environ,{"FUYAO_API_KEY":"x","GH_TOKEN":"y","GITHUB_TOKEN":"z",
                                    "TUSHARE_TOKEN":"123","FINS_TEST_CHILD":"1","PATH":"/usr/bin"}):
            env=soak.check_env()
            self.assertEqual(env["PATH"],"/usr/bin")
            self.assertFalse(set(env).intersection(("FUYAO_API_KEY","GH_TOKEN","GITHUB_TOKEN",
                                                     "TUSHARE_TOKEN","FINS_TEST_CHILD")))

    def test_remote_response_loss_does_not_duplicate_a_post(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(soak,"root",Path(tmp)), \
                patch.object(soak.time,"sleep"),patch.object(soak.subprocess,"run") as run:
            run.side_effect=[subprocess.CompletedProcess([],0,stdout=b""),
                subprocess.TimeoutExpired("fake",1),subprocess.CompletedProcess([],0,stdout=b"99")]
            soak.publish(10,"synthetic",0)
            soak.publish(10,"synthetic",0)
            self.assertEqual(len([c for c in run.call_args_list if "comment" in c.args[0]]),1)
            self.assertEqual(len(run.call_args_list),3)
            self.assertTrue((Path(tmp)/"fins-soak-0-10.sent").exists())

    def test_read_only_and_reserved_name_do_not_launch(self):
        for args in (["--report","--sync"],["--window","soak","--expect",ID],
                     ["--window","A","--expect",ID,"--release"],["--report","--ac-only"]):
            with patch.object(sys,"argv",["soak.py",*args]),contextlib.redirect_stderr(io.StringIO()), \
                    patch.object(soak,"named_window") as launch,self.assertRaises(SystemExit):
                soak.main()
            launch.assert_not_called()
        with patch.object(session,"STATE",Path(tempfile.gettempdir())), \
                patch.object(sys,"argv",["session.py","start","--window","SOAK","--pin",ID]), \
                contextlib.redirect_stderr(io.StringIO()),self.assertRaises(SystemExit):
            session.main()

    def test_service_only_conflicts_never_start_processes(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(session,"STATE",Path(tmp)), \
                patch.object(session,"supervisor_pid",return_value=1),patch.object(session,"active",return_value={"window":"old"}), \
                patch.object(session.subprocess,"Popen") as proc:
            for extras in ([],["--window","new","--pin",ID],["--ac-only"],["--sync"]):
                with patch.object(sys,"argv",["session.py","start","--service-only",*extras]), \
                        contextlib.redirect_stderr(io.StringIO()),self.assertRaises(SystemExit):
                    session.main()
            proc.assert_not_called()

    def test_real_process_recovery_without_touching_live_user_state(self):
        self.check_recovery(False)

    def test_service_only_recovery_excludes_sampler(self):
        self.check_recovery(True)

    def check_recovery(self,service_only):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            state=root/"state"
            state.mkdir()
            fake=root/"worker.py"
            fake.write_text('''import fcntl,os,sys,time
from pathlib import Path
kind=sys.argv[1]
filename="writer.lock" if kind=="live" else "soak.lock"
with Path("state",filename).open("a") as lock:
    fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
    if kind=="soak":
        assert not any(k in os.environ for k in ["FUYAO_API_KEY","TUSHARE_TOKEN","GH_TOKEN","GITHUB_TOKEN"])
        assert "--sync" not in sys.argv
        Path("state/soak.complete").touch()
    with Path(kind).open("a") as f:print(os.getpid(),file=f)
    if kind=="live":time.sleep(90)
''')
            setup='''import session,sys
from pathlib import Path
session.STATE=Path("state")
session.PID=session.STATE/"session.pid"
session.JOBS={k:[sys.executable,"worker.py",k] for k in ("live","soak")}
session.RESTART_DELAY=0.1
session.supervise()
'''
            if service_only:
                setup=setup.replace("session.supervise()","session.supervise(service_only=True)")
                (state/"session-info.json").write_text(json.dumps(dict(window="original",pin=ID)))
                (state/"window-original.jsonl").write_text("kept")
            proc=None
            def pids(name):
                try:return [int(s) for s in (root/name).read_text().splitlines()]
                except FileNotFoundError:return []
            def wait_for(check):
                deadline=time.monotonic()+10
                while time.monotonic()<deadline and proc.poll() is None:
                    if check():return
                    time.sleep(.05)
                self.fail("synthetic supervisor did not recover")
            try:
                with (state/"writer.lock").open("a") as lock:
                    fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
                    proc=subprocess.Popen([sys.executable,"-c",setup],cwd=root,start_new_session=True,
                        env={"PATH":"/usr/bin:/bin","PYTHONPATH":str(SCRIPTS),"FUYAO_API_KEY":"fake",
                             "GH_TOKEN":"fake","GITHUB_TOKEN":"fake","TUSHARE_TOKEN":"fake"},
                        stdout=subprocess.DEVNULL)
                    if service_only:
                        wait_for(lambda:session.locked(state/"session.pid"))
                        self.assertFalse((state/"soak.lock").exists())
                    else:
                        wait_for(lambda:len(pids("soak"))==1)
                    self.assertEqual(pids("live"),[])
                wait_for(lambda:len(pids("live"))==1)
                self.assertTrue(session.locked(state/"writer.lock"))
                os.kill(pids("live")[0],signal.SIGKILL)
                wait_for(lambda:len(pids("live"))==2)
                self.assertEqual(len(set(pids("live"))),2)
                self.assertTrue(session.locked(state/"writer.lock"))
                self.assertEqual(len(pids("soak")),0 if service_only else 1)
                info=json.loads((state/"session-info.json").read_text())
                self.assertFalse(info["sync"] or info["ac_only"])
                self.assertEqual(info["service_only"],service_only)
                if service_only:
                    self.assertEqual(info["last_window"],"original")
                    self.assertIsNone(info["window"])
                    self.assertEqual((state/"window-original.jsonl").read_text(),"kept")
                    self.assertFalse((state/"soak.lock").exists())
                proc.terminate()
                self.assertEqual(proc.wait(timeout=8),0)
                for name in ("writer.lock","soak.lock","session.pid"):
                    self.assertFalse(session.locked(state/name))
            finally:
                if proc is not None and proc.poll() is None:
                    os.killpg(proc.pid,signal.SIGKILL)
                    proc.wait()


if __name__=="__main__":unittest.main()
