"""Verify immutable experiments and boundaries without any live data or research settings."""
import datetime as dt
import json
from pathlib import Path
import subprocess
import tempfile

project = Path(__file__).resolve().parents[1]
binary = project/"target/release/fins"
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    state = root/"state"
    state.mkdir()
    settings = root/"fins.toml"
    settings.write_text('symbols=["600000.SH","000001.SZ"]\ngoal="fixture"\nmin_gain=0.5\n'
                        'max_gain=3.5\nmin_breadth=0.5\ninterval_seconds=300\n')
    dates=[(dt.date(2025,1,1)+dt.timedelta(days=i)).strftime("%Y%m%d") for i in range(80)]
    data={"source":"fuyao","adjust":"forward","captured":"2025-04-10T16:00:00+08:00",
          "dates":dates,"bars":{}}
    for s in ("600000.SH","000001.SZ"):
        data["bars"][s]={}
        for i,day in enumerate(dates):
            rows=[[10,10,9.11,10,1],[10,10.2,10,10.2,2],[10.3,11,10,10.5,3],[10.4,11,10,10.6,1]]
            data["bars"][s][day]=rows[i%4]
    data["bars"]["000001.SZ"][dates[58]]=[10.3,10.3,10.3,10.3,3]
    data["bars"]["000001.SZ"][dates[62]]=[10,10.4,10,10.3,3]
    data["bars"]["600000.SH"][dates[66]]=[10,11,10,10.5,0]
    data["bars"]["000001.SZ"][dates[71]]=[10.4,10.4,10.4,10.4,4]
    current=state/"validation-input.json"
    current.write_text(json.dumps(data))
    def run(*args,fee="3",ok=True):
        result=subprocess.run([binary,"validate",*args],cwd=root,capture_output=True,text=True,
                              env={"PATH":"/usr/bin:/bin","FINS_FEE_BPS":fee},timeout=10)
        assert (result.returncode==0)==ok,(args,result.stderr)
        return result.stdout.strip()
    first=json.loads(run())
    experiment=first["experiment"]
    archive=state/"experiments"/f"{experiment}.json"
    initial=archive.read_bytes()
    record=json.loads(initial)
    saved=record["report"]
    assert saved["train"]["last"]==dates[55] and saved["holdout"]["first"]==dates[56]
    for window in ("train","holdout"):
        w=saved[window]
        assert w["signals"]==w["matched"]+w["no_entry"]+w["unresolved"]
        assert len(w["audit"])==w["matched"]>0
        assert len(w["excluded"])==w["no_entry"]+w["unresolved"]
        assert sum(w["excluded_reasons"].values())==len(w["excluded"])
        for item in w["excluded"]+w["audit"]:
            assert w["first"]<=item["signal"]<item["entry"]<item["exit"]<=w["last"]
    assert {"entry_flat","entry_missing","exit_flat","baseline_incomplete",
            "open_below_or_equal_trigger"}<=set(saved["holdout"]["excluded_reasons"])
    second=json.loads(run(fee="30"))
    assert second["experiment"]!=experiment
    assert second["holdout"]["net_pct"]<first["holdout"]["net_pct"]
    assert archive.read_bytes()==initial
    for test_dates in (list(reversed(dates)),dates+["20250410"],dates+["20251354"]):
        current.write_text(json.dumps({**data,"dates":test_dates}))
        run(ok=False)
    settings.unlink()
    current.unlink()
    latest=state/"validation.json"
    before=latest.read_bytes()
    assert json.loads(run("--reproduce",experiment,fee="bad"))["verified"] is True
    assert set(run("--list").splitlines())=={experiment,second["experiment"]}
    record["report"]["holdout"]["audit"][0]["net"]=999.
    archive.write_text(json.dumps(record))
    run("--reproduce",experiment,ok=False)
    run("--reproduce","../outside",ok=False)
    assert latest.read_bytes()==before
print("Historical split, rejection reasons, sensitivity, replay and integrity passed")
