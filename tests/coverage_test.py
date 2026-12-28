import datetime as dt
import json
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from coverage_report import report,recovery_stats

class Coverage(unittest.TestCase):
    def test_hourly_cross_day_deduplicates_minutes_and_excludes_closing_probe(self):
        with tempfile.TemporaryDirectory() as tmp:
            log=Path(tmp)/"window-hours.jsonl"
            build="123456789abc"
            at=dt.datetime.fromisoformat("2026-12-27T23:30:13.125+08:00")
            samples=[]
            for index,second in enumerate((0,5,60,3600,10800,86430)):
                point=dict(at=at.timestamp()+second,expected=build,build=build,online=second!=86430,
                    ready=second!=60,late=False,sampler_pid=42,sampler_kib=11,private="PRIVATE")
                if index<2:
                    point.update(check_build=build,browser_ok=index==1,mock_ok=True,browser_kib=101)
                samples.append(point)
            log.write_text("".join(json.dumps(p)+"\n" for p in samples))
            for seconds,pid,rss in ((0,1,20),(15,1,40),(3600,2,25),(86400,2,30)):
                clock=at+dt.timedelta(seconds=seconds)
                record=dict(at=clock.isoformat(),success=seconds!=15,degraded=seconds==0,requests=4,
                            pid=pid,build=build,rss_kib=rss,elapsed_ms=1,next_delay_s=300,body="PRIVATE")
                with (log.parent/clock.strftime("%Y%m%d-health.jsonl")).open("a") as handle:
                    handle.write(json.dumps(record)+"\n")
            normal=report(log)
            self.assertNotIn("hours",normal)
            detail=report(log,hourly=True)
            self.assertNotIn("PRIVATE",json.dumps(detail))
            hours=detail.pop("hours")
            ending=detail.pop("closing_probe")
            self.assertEqual(normal,detail)
            self.assertEqual(len(hours),24)
            self.assertEqual(ending["lag_s"],30)
            self.assertFalse(ending["online"])
            self.assertEqual((hours[0]["probes"],hours[0]["minutes"]),(3,2))
            self.assertEqual(hours[0]["service_kib"],dict(samples=2,median=30,peak=40))
            self.assertEqual((hours[0]["chrome"],hours[0]["mock"]),("mixed","pass"))
            self.assertEqual(hours[1]["service_changes"],1)
            self.assertEqual(hours[2]["missing"],60)
            self.assertIsNone(hours[2]["service_kib"]["peak"])
            self.assertIsNone(hours[2]["requests"])
            self.assertEqual(hours[-1]["cycles"],1)
            for k in ("cycles","requests","minutes","failed","degraded","not_ready"):
                self.assertEqual(sum(row[k] or 0 for row in hours),normal[k])
            self.assertEqual(sum(row["missing"] for row in hours),normal["missing_minutes"])

    def test_actual_recovery_keeps_failures_and_counts_episodes(self):
        fail=dict(pid=5,build="abc",success=False,degraded=False)
        degraded=dict(pid=5,build="abc",success=True,degraded=True)
        ok=dict(pid=5,build="abc",success=True,degraded=False)
        partial=recovery_stats([fail,degraded,ok,ok,fail],[10,15,28,38,42])
        self.assertEqual(partial,dict(incidents=2,recovered=1,outstanding=1,changed_process=0,longest_s=18))
        reopened=recovery_stats([fail,{**ok,"pid":8}],[12,44])
        self.assertEqual((reopened["changed_process"],reopened["recovered"]),(1,1))
        self.assertIsNone(recovery_stats([fail,ok],[25,15])["longest_s"])
        self.assertEqual(recovery_stats([fail,{"success":True}],[22,39])["outstanding"],1)
        self.assertEqual(recovery_stats([],[])["incidents"],0)

    def test_gap(self):
        with tempfile.TemporaryDirectory() as temp:
            log=Path(temp)/"soak.jsonl"
            log.write_text('{"at":0,"online":true}\n{bad\n{"at":86400,"online":true}\n')
            r=report(log)
            self.assertEqual((r["verdict"],r["malformed"],r["missing_minutes"]),("review",1,1439))
    def test_window(self):
        with tempfile.TemporaryDirectory() as temp:
            log=Path(temp)/"soak.jsonl"
            self.assertEqual(report(log)["verdict"],"pending")
            with log.open("w") as stream:
                for i in range(1441):
                    row={"at":i*60,"online":True}
                    if i%60==0:
                        row.update(browser_ok=True,mock_ok=True,browser_kib=30)
                    print(json.dumps(row),file=stream)
            with (log.parent/"19700101-health.jsonl").open("w") as stream:
                for hour in range(24):
                    pid,rss=(7,10+hour) if hour<12 else (9,20-hour//2)
                    stamp=dt.datetime.fromtimestamp(60+hour*3600,dt.timezone.utc).isoformat()
                    print(json.dumps(dict(pid=pid,rss_kib=rss,at=stamp,build="1234abc",next_delay_s=3600,
                        requests=3,success=True,cli_peak_kib=5,elapsed_ms=rss)),file=stream)
            r=report(log)
            self.assertEqual(r["verdict"],"complete")
            self.assertEqual(r["segment_delta_kib"],[11,-5])
            self.assertEqual(r["elapsed_p95_ms"],20)

            path=log.parent/"19700101-health.jsonl"
            lines=path.read_text().splitlines()
            path.write_text("\n".join(lines[:4]))
            sparse=report(log)
            self.assertEqual(sparse["verdict"],"review")
            self.assertIn("cycle_deadline_misses",sparse["checks"])
            path.write_text("\n".join([lines[0].replace("1234abc","1234def")]+lines[1:]))
            self.assertIn("version_review",report(log)["checks"])
            path.write_text("\n".join(lines))
            (log.parent/"19681231-health.jsonl").write_text("{incomplete")
            self.assertEqual(report(log)["malformed"],0)
            path.write_text("\n".join(lines).replace('"next_delay_s": 3600','"next_delay_s": 300'))
            self.assertIn("cycle_deadline_misses",report(log)["checks"])

    def test_named_window_needs_readiness_and_complete_service_resources(self):
        build="012345abcdef"
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"window-test.jsonl"
            health=Path(tmp)/"19700101-health.jsonl"
            points=[]
            cycles=[]
            for i in range(1441):
                sample=dict(at=60*i,online=True,expected=build,build=build,ready=True,late=False)
                if i%60==0 and i<1440:
                    sample.update(mock_ok=True,browser_ok=True,browser_kib=20,check_build=build)
                    cycles.append(dict(at=dt.datetime.fromtimestamp(i*60,dt.timezone.utc).isoformat(),pid=5,
                                     rss_kib=11,requests=2,success=True,elapsed_ms=10,degraded=False,
                                     build=build,next_delay_s=3600,cli_peak_kib=100 if i==0 else None))
                points.append(sample)
            def simulate():
                for filename,items in [(path,points),(health,cycles)]:
                    filename.write_text("".join(json.dumps(row)+"\n" for row in items))
                return report(path)
            complete=simulate()
            self.assertEqual(complete["verdict"],"complete")
            self.assertEqual(complete["measured_browser_hours"],24)
            self.assertEqual(complete["cli_measured_cycles"],1)
            for row,key,value,reason in (
                    (points[101],"ready",False,"not_ready"),(points[102],"late",None,"incomplete_probe"),
                    (points[0],"expected",None,"invalid_pin"),(cycles[6],"pid",None,"incomplete_cycles"),
                    (cycles[8],"rss_kib",0,"incomplete_cycles"),(cycles[6],"requests",0,"incomplete_cycles"),
                    (cycles[6],"degraded",None,"incomplete_cycles"),
                    (points[120],"browser_kib",None,"missing_browser_measurements"),
                    (cycles[0],"cli_peak_kib",None,"resource_evidence")):
                before=row[key]
                row[key]=value
                result=simulate()
                self.assertEqual(result["verdict"],"review")
                self.assertIn(reason,result["checks"])
                row[key]=before
            self.assertEqual(simulate()["verdict"],"complete")

if __name__=="__main__": unittest.main()
