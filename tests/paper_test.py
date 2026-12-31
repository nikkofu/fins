"""CLI observes a temporary, explicitly synthetic paper ledger only."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class Paper(unittest.TestCase):
    def test_read_and_confirm_boundaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder=Path(tmp)
            state=folder/"state"
            state.mkdir()
            file=state/"paper.json"
            (folder/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            def run(*args,ok=False):
                reply=subprocess.run([BIN,"paper",*args],cwd=folder,env={"PATH":"/usr/bin:/bin"},
                                     timeout=5,text=True,capture_output=True)
                self.assertEqual(reply.returncode==0,ok,(args,reply.stderr))
                return reply.stdout
            self.assertIn("共 0 笔",run("audit",ok=True))
            run("buy","601398.SH","100")
            run("buy","601398.SH","100","--auto")
            run("sell","000000.SZ","100","--confirm")
            run("buy","601398.SH","100","--confirm")  # no snapshot
            self.assertFalse(file.exists())
            data=dict(cash_cents=9_900_000,
                positions={"601398.SH":dict(day="20240102",qty=100,locked=100)},
                fills=[dict(time="2024-01-02T02:05:00+00:00",side="buy",symbol="601398.SH",
                            qty=100,price_cents=1000)])
            file.write_text(json.dumps(data))
            before=file.read_bytes()
            result=run("audit",ok=True)
            self.assertIn("旧记录无报价依据 1 笔",result)
            self.assertNotIn("601398",result)
            self.assertEqual(before,file.read_bytes())
            data["positions"]["601398.SH"]["locked"]=-1
            file.write_text(json.dumps(data))
            damaged=file.read_bytes()
            run()
            run("audit")
            run("buy","601398.SH","1","--confirm")
            self.assertEqual(file.read_bytes(),damaged)
            original=state/"external"
            file.rename(original)
            file.symlink_to(original)
            run("audit")
            self.assertEqual(original.read_bytes(),damaged)


if __name__=="__main__":unittest.main()
