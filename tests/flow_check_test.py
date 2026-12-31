"""Verify that flow inventory reads each source independently without importing anything."""
import json
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class FlowCheck(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.state=self.root/"state"
        (self.root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())

    def check(self,*args,ok=True):
        def evidence():
            return {n.name:n.read_bytes() if n.is_file() and not n.is_symlink() else None
                    for n in self.state.glob("*")}
        before=evidence()
        result=subprocess.run([BIN,"flows","check",*args,"--json"],cwd=self.root,capture_output=True,
             env={"PATH":"/usr/bin:/bin","FUYAO_API_KEY":"PRIVATE_KEY"},timeout=6)
        self.assertEqual(result.returncode==0,ok,result.stderr)
        self.assertEqual(before,evidence())
        self.assertNotIn(b"PRIVATE_KEY",result.stdout+result.stderr)
        self.assertNotIn(b"99991234",result.stdout+result.stderr)
        if "--details" not in args:
            self.assertNotIn(b"601398",result.stdout+result.stderr)
            self.assertNotIn(b"PRIVATE_SOURCE",result.stdout+result.stderr)
        summary=json.loads(result.stdout)
        self.assertTrue(summary["read_only"])
        self.assertFalse(summary["authorization_verified"])
        return summary["sources"]

    def test_raw_templates_partial_coverage_and_integrity(self):
        self.assertTrue(all(x["state"]=="absent" for x in self.check()))
        self.assertFalse(self.state.exists())
        self.state.mkdir()
        def header(name):return (ROOT/"examples"/name).read_text().strip()+"\n"
        (self.state/"input.csv").write_text(header("flows.csv")+"PRIVATE_SOURCE,601398.SH,2024-01-02,0\n")
        levels=self.state/"levels.csv"
        levels.write_text(header("flow_levels.csv")+"PRIVATE_SOURCE,601398.SH,2024-01-02,small,99991234,99991234,0\n")
        raw=self.state/"moneyflow.csv"
        raw.write_text(header("moneyflow.csv")+"601398.SH,20240103,1,2,3,4,0,1,5,6\n")
        main,tiers,export=self.check()
        self.assertEqual(main["fields"][0]["present"],1)
        self.assertEqual([f["present"] for f in tiers["fields"]],[1,1,1])
        self.assertEqual([f["present"] for f in export["fields"]],[4,4])
        self.assertEqual(tiers["state"],"partial")
        self.assertNotEqual(tiers["asof"],export["asof"])
        self.assertIsNone(export["age_seconds"])
        detail,=self.check("--details","--levels",levels)
        self.assertEqual(len(detail["gaps"]),33)
        self.assertEqual(detail["source"],"PRIVATE_SOURCE")
        self.assertNotIn("values",detail)
        raw.write_text(raw.read_text()+"601398.SH,20240104,1,2,3,4,0,1,5,6\n")
        self.assertEqual(self.check(ok=False)[2]["state"],"invalid")
        self.assertEqual(self.check("--moneyflow",raw,"20240104")[0]["asof"],"2024-01-04")
        levels.write_text(levels.read_text()+"PRIVATE_SOURCE,601398.SH,2024-01-02,small,,,0\n")
        bad,=self.check("--levels",levels,ok=False)
        self.assertIn("重复",bad["reason"])
        self.assertFalse((self.state/"writer.lock").exists())

    def test_separate_sources_never_form_a_complete_group(self):
        self.state.mkdir()
        for path,tier in [("local-flow-levels.csv","small"),("supplement-flow-levels.csv","large")]:
            (self.state/path).write_text((ROOT/"examples/flow_levels.csv").read_text().strip()
                 +f"\nPRIVATE_SOURCE,601398.SH,2024-01-02,{tier},,,0\n")
        a,b=self.check()[3:]
        self.assertNotEqual(a["kind"],b["kind"])
        for row in a,b:
            self.assertEqual(row["state"],"partial")
            self.assertEqual(next(v["present"] for v in row["fields"] if v["key"]=="net"),1)
        link=self.state/"link"
        link.symlink_to(self.state/"local-flow-levels.csv")
        self.assertEqual(self.check("--levels",link,ok=False)[0]["state"],"invalid")


    def test_backoff_uses_later_deadline_and_does_not_modify_files(self):
        self.state.mkdir()
        raw=(ROOT/"examples/flows.csv").read_text().strip()+"\nPRIVATE_SOURCE,601398.SH,2024-01-02,100.00\n"
        (self.state/"supplement-flows.csv").write_text(raw)
        (self.state/"supplement-flow-status.json").write_text(json.dumps({"issues":["cooldown"],"attempts":0}))
        clock=self.state/"eastmoney.cooldown"
        clock.write_text(str(time.time()-100))
        policy=self.state/"eastmoney-backoff.json"
        policy.write_text(json.dumps(dict(until=time.time()+7200,backoff_level=2)))
        source=self.check()[-1]
        self.assertIn("退避第 2 级",source["refresh"])
        self.assertIn("冷却至",source["refresh"])
        self.assertEqual(source["backoff_level"],2)
        self.assertIsNotNone(source["retry_after"])
        policy.write_text("broken")
        self.assertIn("冷却记录异常",self.check()[-1]["refresh"])
        policy.unlink()
        clock.write_text(str(time.time()+3600))
        source=self.check()[-1]
        self.assertIn("冷却至",source["refresh"])
        self.assertIsNone(source["backoff_level"])


if __name__=="__main__":unittest.main()
