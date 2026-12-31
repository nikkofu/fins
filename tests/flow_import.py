"""Exercise the real local CSV import path without replacing personal records."""
import csv
import io
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

root=Path(__file__).resolve().parents[1]
binary=root/"target/release/fins"
src=Path(sys.argv[1]) if len(sys.argv)>1 else root/"state/supplement-flows.csv"
with tempfile.TemporaryDirectory() as tmp:
    work=Path(tmp)
    (work/"fins.toml").write_bytes((root/"fins.toml").read_bytes())
    data=src.read_bytes()
    path=work/"source.csv"
    path.write_bytes(data)
    def run(*args,ok=True):
        result=subprocess.run([binary,"flows",*args],cwd=work,env={"PATH":"/usr/bin:/bin"},
                              capture_output=True,text=True,timeout=10)
        assert (result.returncode==0)==ok,result.stderr
        return json.loads(result.stdout) if ok else None
    entries=run("import",str(path))
    assert len(entries)==1
    result=entries[0]
    sample=list(csv.DictReader(io.StringIO(data.decode("utf-8-sig"))))
    assert result["source"]==sample[0]["source"]
    for item in sample:
        amount=item["main_net_yuan"]
        val=result["values"][item["thscode"]]
        assert (not amount and val is None) or (amount and math.isclose(val,float(amount),rel_tol=0,abs_tol=.005))
    assert result["covered"]==sum(bool(v["main_net_yuan"]) for v in sample)
    path.write_bytes(data.rstrip()+b"\n"+data.splitlines()[1]+b"\n")
    run("import",str(path),ok=False)
    assert (work/"state/local-flows.csv").read_bytes()==data
    assert run()[0]["values"]==result["values"]
    print("CSV round trip and rejection rollback passed",result["covered"],"/",result["total"])
