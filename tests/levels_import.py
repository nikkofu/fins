"""Check amount/coverage fidelity and non-mutating validation with a supplied data file."""
from pathlib import Path
import csv
import io
import json
import math
import subprocess
import sys
import tempfile

project = Path(__file__).resolve().parents[1]
binary = project/"target/release/fins"
src = Path(sys.argv[1]) if len(sys.argv)>1 else project/"state/supplement-flow-levels.csv"
with tempfile.TemporaryDirectory() as folder:
    work = Path(folder)
    state = work/"state"
    state.mkdir()
    (work/"fins.toml").write_bytes((project/"fins.toml").read_bytes())
    inp = work/"input.csv"
    data = src.read_bytes()
    inp.write_bytes(data)
    def run(verb,success=True):
        r = subprocess.run([binary,"flows",verb,inp],cwd=work,env={"PATH":"/usr/bin:/bin"},
                            capture_output=True,text=True,timeout=15)
        assert (r.returncode==0)==success, verb
        return json.loads(r.stdout) if success else None
    check = run("verify-levels")
    assert not (state/"local-flow-levels.csv").exists()
    assert not {"source","levels","values"} & set(check)
    report = run("import-levels")[0]
    sample = list(csv.DictReader(io.StringIO(data.decode("utf-8-sig"))))
    counts={"inflow":0,"outflow":0,"net":0}
    for item in sample:
        value=report["levels"][item["thscode"]][item["tier"]]
        for key in counts:
            original=item[key+"_yuan"].strip()
            if original:
                counts[key]+=1
                assert math.isclose(value[key],float(original),rel_tol=0,abs_tol=.005)
            else:
                assert value[key] is None
    assert all(n==check["coverage"][key] for key,n in counts.items())
    inp.write_bytes(data.rstrip()+b"\n"+data.splitlines()[1]+b"\n")
    run("import-levels",False)
    assert (state/"local-flow-levels.csv").read_bytes()==data
    print("Tier coverage and invalid-input rollback passed",counts)
