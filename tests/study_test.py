"""End-to-end review using a synthetic history and an isolated model process."""
import datetime as dt
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]


class StudyReview(unittest.TestCase):
    def test_opt_in_summary_is_independent(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base/'state').mkdir()
            (base/'scripts').mkdir()
            (base/'fins.toml').write_bytes((ROOT/'fins.example.toml').read_bytes())
            sh = dt.timezone(dt.timedelta(hours=8))
            today = dt.datetime.now(sh)
            day = today.strftime("%Y%m%d")
            sample = dict(captured=today.isoformat(),plan=dict(day=day,open=False,plans=[]),
                          inputs=dict(quotes=dict(item=[dict(thscode="601398.SH",last_price=10)])))
            (base/'state'/f'{day}.json').write_text(json.dumps(sample))
            (base/'scripts/tdx_query.py').write_text("""import json,sys
assert sys.argv[1:]==['study','601398.SH']
print(json.dumps([dict(day=f'202601{n:02}', previous=f'202601{n-1:02}', bars=[], hidden='PRIVATE') for n in range(1,22)]))
""")
            cli = base/'mock'
            cli.write_text("""#!/bin/sh
case "$*" in
 *601398*|*PRIVATE*|*--session*) exit 1;;
 *后段无样本*无完整交易对*) echo called >>'""" + str(base/'calls') + """';;
 *) exit 1;;
esac
echo '{"type":"text","part":{"sessionID":"ses_Example123456789","text":"STUDY_OK"}}'
""")
            cli.chmod(0o700)
            route = (ROOT/'examples/chat.toml').read_text().split('[market]')[0]
            (base/'chat.toml').write_text(route+f'cli = "{cli}"\n')
            m,s = pty.openpty()
            fcntl.ioctl(s,termios.TIOCSWINSZ,struct.pack("HHHH",36,158,0,0))
            proc = subprocess.Popen([ROOT/'target/release/fins','tui','--tdx'],cwd=tmp,
                env={'PATH':'/usr/bin:/bin','TERM':'xterm-256color','FINS_TDX_PYTHON':sys.executable},
                stdin=s,stdout=s,stderr=s,start_new_session=True)
            def check(key, expected):
                os.write(m,key.encode())
                end = time.monotonic()+7
                buf = b''
                while time.monotonic()<end:
                    if select.select([m],[],[],.1)[0]:
                        buf+=os.read(m,65536)
                        if expected.encode() in buf:
                            return
                self.fail(expected)
            try:
                check('', 'q 退出')
                check('V', '20 个观察日')
                check('g', '多日研究预览')
                self.assertFalse((base/'calls').exists())
                check('/send\r','STUDY_OK')
                check('/send\r','暂无待发送的内容')
                self.assertEqual((base/'calls').read_text().splitlines(),['called'])
            finally:
                proc.kill()
                proc.wait()
                os.close(m)
                os.close(s)
