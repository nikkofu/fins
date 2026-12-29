"""Check the launcher's argument and environment boundaries without loading real credentials."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]


class Launcher(unittest.TestCase):
    def test_open_and_exclusive_modes(self):
        with tempfile.TemporaryDirectory() as tmp:
            d=Path(tmp)
            for script in ("start.sh","Fins.command"):
                shutil.copy2(ROOT/script,d/script)
            (d/".env").write_text("FUYAO_API_KEY=synthetic-only\n")
            exe=d/"target/release/fins"
            exe.parent.mkdir(parents=True)
            exe.write_text("""#!/bin/bash
echo "$1 ${FUYAO_API_KEY:-none}" >> trace
if [[ $1 == attach ]];then exit "$SIMULATED_STATUS";fi
""")
            exe.chmod(0o700)
            def launch(status,*args,script="start.sh"):
                (d/"trace").write_text("")
                result=subprocess.run([d/script,*args],cwd=d,
                    env={"SIMULATED_STATUS":str(status),"PATH":"/usr/bin:/bin","HOME":tmp},
                    timeout=5,capture_output=True)
                return result.returncode,(d/"trace").read_text().splitlines()
            for script in ("start.sh","Fins.command"):
                self.assertEqual(launch(0,script=script),(0,["attach none"]))
                self.assertEqual(launch(75,script=script),(0,["attach none","live synthetic-only"]))
                self.assertEqual(launch(1,script=script),(1,["attach none"]))
            for mode in ("live","history","once","run","breadth"):
                self.assertEqual(launch(0,mode),(0,[mode+" synthetic-only"]))
            for mode in ("tui","usage","review","status","doctor","version","validate","paper","demo","flows"):
                self.assertEqual(launch(0,mode),(0,[mode+" none"]))
            self.assertEqual(launch(0,"validate","--refresh"),(0,["validate synthetic-only"]))
            (d/"trace").write_text("")
            subprocess.run([d/"start.sh","usage","--week","--json"],cwd=d,
                           env={"PATH":"/usr/bin:/bin"},timeout=5,check=True)
            self.assertEqual((d/"trace").read_text(),"usage none\n")

    def test_python_fallback_for_verify_and_acceptance(self):
        with tempfile.TemporaryDirectory() as tmp:
            d=Path(tmp)
            shutil.copy2(ROOT/"start.sh",d/"start.sh")
            fake_bin=d/"bin"
            fake_bin.mkdir()
            # 模拟 PATH 中旧版 python3 在前、3.12 在后的环境。
            old=fake_bin/"python3"
            old.write_text("#!/bin/bash\nexit 1\n")
            old.chmod(0o700)
            new=fake_bin/"python3.12"
            new.write_text("""#!/bin/bash
if [[ ${1:-} == -c ]]; then exit 0; fi
printf '%s|%s|%s|%s|%s\\n' "$*" "${FUYAO_API_KEY:-none}" "${TUSHARE_TOKEN:-none}" "${GH_TOKEN:-none}" "${GITHUB_TOKEN:-none}"
""")
            new.chmod(0o700)
            env={"PATH":f"{fake_bin}:/usr/bin:/bin","FUYAO_API_KEY":"k","TUSHARE_TOKEN":"t","GH_TOKEN":"g","GITHUB_TOKEN":"h"}
            verify=subprocess.check_output([d/"start.sh","verify"],cwd=d,env=env,timeout=5,text=True)
            self.assertEqual(verify.strip(),"scripts/verify.py|none|t|g|h")
            acc=subprocess.check_output([d/"start.sh","acceptance","win01"],cwd=d,env=env,timeout=5,text=True)
            self.assertEqual(acc.strip(),"-B scripts/acceptance.py win01|none|none|none|none")


if __name__=="__main__":
    unittest.main()
