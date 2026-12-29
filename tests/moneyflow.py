"""Exercise only synthetic moneyflow CSV files; never access external APIs."""
import json
from pathlib import Path
import subprocess
import tempfile
import os
import pty
import termios
import select
import fcntl
import struct
import time

repo=Path(__file__).resolve().parents[1]
binary=repo/"target/release/fins"
env={"PATH":"/usr/bin:/bin","TERM":"xterm-256color"}
with tempfile.TemporaryDirectory() as tmp:
    root=Path(tmp)
    (root/"fins.toml").write_bytes((repo/"fins.example.toml").read_bytes())
    source=root/"data.csv"
    target=root/"state/local-moneyflow.csv"
    data=(repo/"examples/moneyflow.csv").read_text().strip()+",net_mf_amount,buy_sm_vol\n"
    data+="601398.SH,20250103,0,12.50,0.000001,1.10,5,6,2,4,99990000,1234\n"
    data+="999999.SZ,20250103,2,2,2,2,2,2,2,2,2,2\n"
    source.write_text(data)
    def run(*args,ok=True):
        result=subprocess.run([binary,"flows",*args],cwd=root,env=env,timeout=10,capture_output=True)
        assert (result.returncode==0)==ok
        if ok:return json.loads(result.stdout)
        assert b"99990000" not in result.stderr and b"601398" not in result.stderr
    summary=run("verify-moneyflow",source)
    assert summary["coverage"]==dict(expected=12,inflow=4,outflow=4,net=0)
    assert not target.exists()
    assert run("import-moneyflow",source,"20250103")["imported"]
    original=target.read_bytes()
    assert b"99990000" not in original and b"999999" not in original
    group,=run()
    assert group["levels"]["601398.SH"]["medium"]["inflow"]==.01
    assert group["levels"]["601398.SH"]["small"]["outflow"]==125000
    assert group["values"]["601398.SH"] is None
    assert group["levels"]["601398.SH"]["large"]["net"] is None
    source.write_text(data.replace("buy_md_amount","buy_md_vol"))
    run("import-moneyflow",source,ok=False)
    assert target.read_bytes()==original
    master,slave=pty.openpty()
    fcntl.ioctl(slave,termios.TIOCSWINSZ,struct.pack("HHHH",26,160,0,0))
    original_terminal=termios.tcgetattr(slave)
    # 脱离调用方的控制终端，确保 crossterm 按测试伪终端尺寸渲染。
    p=subprocess.Popen([binary,"tui","flows","--offline"],cwd=root,env=env,stdin=slave,stdout=slave,stderr=slave,
                       start_new_session=True)
    try:
        end=time.monotonic()+5
        output=b""
        # Drain the whole frame, not just the first visible amount. A large
        # frame can otherwise block the child on a full pseudo-terminal.
        while time.monotonic()<end and "q 退出".encode() not in output:
            if select.select([master],[],[],.3)[0]:
                output+=os.read(master,32768)
        assert "q 退出".encode() in output
        assert b"125000.00" in output and "主动买卖".encode() in output
        os.write(master,b"q")
        end=time.monotonic()+5
        while time.monotonic()<end and b"\x1b[?1049l" not in output:
            if select.select([master],[],[],.3)[0]:
                output+=os.read(master,32768)
        assert b"\x1b[?1049l" in output and b"99990000" not in output
        assert p.wait(timeout=5)==0
        assert termios.tcgetattr(slave)==original_terminal
    finally:
        if p.poll() is None:p.kill()
        p.wait()
        os.close(slave)
        os.close(master)
print("Local moneyflow conversion, read-only validation and rollback passed")
