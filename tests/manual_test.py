"""Verify manual CLI isolation with a synthetic executable and no provider auth."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"
MOCK="""#!/bin/bash
set -eu
test -z "${FUYAO_API_KEY:-}${GH_TOKEN:-}${GITHUB_TOKEN:-}${TUSHARE_TOKEN:-}" || exit 4
test ! -e .env && test ! -e state && test ! -e fins.toml || exit 7
[[ "$*" == *"--sandbox read-only"* && "$*" == *"--ephemeral"* ]] || exit 5
[[ "$*" != *"untrusted-token"* ]] || exit 6
cat | grep -q "untrusted-token" || exit 8
printf '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}\\n'
echo 'private diagnostic payload' >&2
echo 'isolated reply' > answer.txt
"""


class Manual(unittest.TestCase):
    def test_isolation(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            (root/"state").mkdir()
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            (root/".env").write_text("FUYAO_API_KEY=fixture")
            exe=root/"codex"
            exe.write_text(MOCK)
            exe.chmod(0o700)
            report=root/"state/latest.txt"
            report.write_text("untrusted-token")
            env=dict(PATH=f"{temp}:/usr/bin:/bin",TMPDIR=temp,FUYAO_API_KEY="dummy",
                     GH_TOKEN="dummy",GITHUB_TOKEN="dummy",TUSHARE_TOKEN="dummy")
            def run():
                result=subprocess.run([BIN,"review"],env=env,cwd=root,timeout=10,
                                      stdin=subprocess.DEVNULL,capture_output=True,text=True)
                self.assertFalse(list(root.glob("fins-*-manual-review-*")))
                self.assertFalse(list((root/"state").glob("*agents.json")))
                self.assertNotIn("private diagnostic",result.stderr+result.stdout)
                return result
            answer=run()
            self.assertEqual(answer.returncode,0,answer.stderr)
            self.assertIn("isolated reply",answer.stdout)
            self.assertIn("Token 12",answer.stderr)
            exe.write_text("#!/bin/sh\necho 'private diagnostic unauthorized' >&2\nexit 1\n")
            result=run()
            self.assertNotEqual(result.returncode,0)
            self.assertIn("CLI 请求认证失败",result.stderr)
            report.unlink()
            report.symlink_to(root/".env")
            self.assertIn("普通文件",run().stderr)
            report.unlink()
            report.write_text("x"*32769)
            self.assertIn("32 KiB",run().stderr)

if __name__=="__main__":
    unittest.main()
