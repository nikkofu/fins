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
    latest=state/"validation.json"
    first_raw=latest.read_bytes()
    opening=json.loads(run("--opening","--json",fee="bad"))
    explicit=json.loads(run("--opening",experiment,"--details","--json",fee="90"))
    assert explicit["verified"] and explicit["experiment"]==experiment
    assert "changes" not in opening["holdout"]
    for part in ("train","holdout"):
        report=explicit[part]
        assert report["signals"]==saved[part]["signals"]==report["matched"]+sum(report["excluded"].values())
        assert report["matched"]==report["original_matched"]+report["additional_pairs"]
        assert report["additional_pairs"]==sum(report["additional_by_reason"].values())
        assert all(report["first"]<=r["signal"]<r["entry"]<r["exit"]<=report["last"] for r in report["changes"])
        assert {k:v for k,v in report.items() if k!="changes"}==opening[part]
        # Independent opening-only calculation from the full pre-gate signal universe.
        net=[];base=[]
        factor=(1-0.0008)/(1+0.0008)
        for r in saved[part]["audit"]+saved[part]["excluded"]:
            selected=data["bars"][r["symbol"]]
            buy=selected[r["entry"]][0]
            if buy<=selected[r["signal"]][1]:continue
            sell=selected[r["exit"]][0]
            net.append((sell/buy*factor-1)*100)
            basket=sum(series[r["exit"]][0]/series[r["entry"]][0] for series in data["bars"].values())/len(data["bars"])
            base.append((basket*factor-1)*100)
        assert report["matched"]==len(net)
        assert abs(report["net_pct"]-sum(net)/len(net))<1e-9
        assert abs(report["baseline_pct"]-sum(base)/len(base))<1e-9
    assert explicit["holdout"]["additional_pairs"]>0
    assert explicit["holdout"]["paired_with_flat_day"]>0
    assert latest.read_bytes()==first_raw and archive.read_bytes()==initial
    checked=json.loads(run("--check",fee="bad"))
    assert checked["verified"] and checked["matches_current_settings"]
    assert checked["experiment"]==experiment
    trades=saved["holdout"]["audit"]
    assert sum(m["matched"] for m in checked["holdout_months"])==len(trades)
    for month in checked["holdout_months"]:
        days={r["entry"] for r in trades if r["entry"].startswith(month["month"])}
        means=[]
        for day in days:
            group=[100*(r["net"]-r["baseline"]) for r in trades if r["entry"]==day]
            means.append(sum(group)/len(group))
        assert month["days"]==len(days) and abs(month["excess_pct"]-sum(means)/len(days))<1e-9
    for part in ("train","holdout"):
        trades=saved[part]["audit"]
        dates_with_trades={row["entry"] for row in trades}
        stats=checked["session_summary"][part]
        assert len(dates_with_trades)==stats["days"] and stats["matched"]==len(trades)
        groups=[[100*(r["net"]-r["baseline"]) for r in trades if r["entry"]==d] for d in dates_with_trades]
        means=[sum(row)/len(row) for row in groups]
        assert abs(sum(means)/len(means)-stats["excess_pct"])<1e-9
        other=[(sum(means)-x)/(len(means)-1) for x in means]
        assert abs(stats["leave_one_out_min_pct"]-min(other))<1e-9
        assert abs(stats["leave_one_out_max_pct"]-max(other))<1e-9
    assert latest.read_bytes()==first_raw
    changed=json.loads(first_raw)
    changed["holdout"]["excess_pct"]=99
    latest.write_text(json.dumps(changed))
    corrupt=latest.read_bytes()
    run("--check",ok=False)
    run("--opening",ok=False)
    assert latest.read_bytes()==corrupt and archive.read_bytes()==initial
    latest.write_bytes(first_raw)
    original=settings.read_text()
    settings.write_text(original.replace("min_gain=0.5","min_gain=0.6"))
    assert json.loads(run("--check"))["matches_current_settings"] is False
    settings.write_text(original)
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
    assert json.loads(run("--check"))["matches_current_settings"] is None
    assert json.loads(run("--opening",experiment,"--json"))==opening
    assert json.loads(run("--reproduce",experiment,fee="bad"))["verified"] is True
    assert set(run("--list").splitlines())=={experiment,second["experiment"]}
    record["report"]["holdout"]["audit"][0]["net"]=999.
    archive.write_text(json.dumps(record))
    run("--reproduce",experiment,ok=False)
    run("--opening",experiment,ok=False)
    run("--opening","../outside",ok=False)
    run("--reproduce","../outside",ok=False)
    assert latest.read_bytes()==before
print("Historical split, rejection reasons, sensitivity, replay and integrity passed")
