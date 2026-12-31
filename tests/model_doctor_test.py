"""Read-only route diagnostics do not execute configured binaries or expose answers."""
import datetime as dt
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
BIN=ROOT/"target/release/fins"


class Models(unittest.TestCase):
    def test_inspect_never_starts_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            cli=root/"PRIVATE_COMMAND"
            cli.write_text("#!/bin/sh\ntouch should_not_execute\nexit 1\n")
            cli.chmod(0o700)
            cfg=(ROOT/"agents.example.toml").read_text().replace('daily_calls = 12','daily_calls = 1')
            cfg=cfg.replace('# cli = "/absolute/path/to/agy"',f'cli = "{cli}"').replace('enabled = false','enabled = true',1)
            (root/"agents.toml").write_text(cfg)
            def inspect():
                reply=subprocess.run([BIN,"doctor","--models"],capture_output=True,text=True,cwd=tmp,timeout=7,
                                    env={"PATH":"/usr/bin:/bin","FUYAO_API_KEY":"PRIVATE_KEY"},check=True)
                self.assertNotIn("PRIVATE",reply.stdout+reply.stderr)
                self.assertFalse((root/"should_not_execute").exists())
                return reply.stdout
            result=inspect()
            self.assertIn("已找到可执行文件",result)
            self.assertIn("角色指定的绝对路径",result)
            self.assertIn("单次预留 16000 Token",result)
            (root/"agents.toml").write_text(cfg.replace("# reserve_tokens = 12000","reserve_tokens = 12000"))
            self.assertIn("单次预留 12000 Token",inspect())
            (root/"agents.toml").write_text(cfg)
            self.assertFalse((root/"state").exists())
            (root/"state").mkdir()
            now=dt.datetime.now(dt.timezone(dt.timedelta(hours=8)))
            file=root/"state"/(now.strftime("%Y%m%d")+"-agents.json")
            entry=dict(provider="agy",model="gemini-helium-low",thinking="low",call_id="1",ok=False,
                       started=int(now.timestamp()),at=int(now.timestamp()),failure="timeout",
                       input="PRIVATE",answer="PRIVATE",cost_units=None,reserved_tokens=16000)
            file.write_text(json.dumps(dict(calls=1,reserved=16000,history=[dict(role="sentiment",result=entry)],
                                            cache=dict(sentiment=entry))))
            original=file.read_bytes()
            result=inspect()
            self.assertIn("当日调用次数已用完",result)
            self.assertIn("调用超时",result)
            (root/"agents.toml").write_text(cfg.replace("daily_calls = 1","daily_calls = 12")
                .replace("# failure_cooldown = {after = 2","failure_cooldown = {after = 1"))
            self.assertIn("连续失败 1 次",inspect())
            self.assertNotIn("当日调用次数已用完",inspect())
            cli.chmod(0o600)
            self.assertIn("未找到可执行文件",inspect())
            self.assertEqual(file.read_bytes(),original)
            entry.update(failure="auth")
            second=dict(entry,call_id="2",failure="quota")
            third=dict(entry,call_id="3",failure="quota")
            file.write_text(json.dumps(dict(calls=3,reserved=48000,history=[dict(role="sentiment",result=r)
                         for r in (entry,second,third)],cache=dict(sentiment=third))))
            (root/"agents.toml").write_text(cfg.replace("# error_cooldown =","error_cooldown ="))
            before=file.read_bytes()
            result=inspect()
            self.assertIn("已用完",result)
            self.assertIn("CLI 请求认证失败  1 次",result)
            self.assertIn("订阅和预算  2 次",result)
            self.assertIn("缺回执 3",result)
            self.assertIn("额度冷却",result)
            self.assertEqual(file.read_bytes(),before)


    def test_distinct_executables_never_run_or_expose_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            (root/"fins.toml").write_bytes((ROOT/"fins.example.toml").read_bytes())
            cfg=(ROOT/"agents.example.toml").read_text().replace("enabled = false","enabled = true",1)
            (root/"agents.toml").write_text(cfg)
            routes=[root/f"PRIVATE_{i}" for i in range(4)]
            for folder in routes:folder.mkdir()
            program=routes[0]/"agy"
            program.write_text("#!/bin/sh\ntouch should_not_run\n")
            program.chmod(0o700)
            (routes[1]/"agy").symlink_to(program)
            os.link(program,routes[2]/"agy")
            env={"PATH":os.pathsep.join(map(str,[*routes,routes[0]]))+":/usr/bin:/bin"}
            def inspect():
                out=subprocess.check_output([BIN,"doctor","--models"],env=env,cwd=root,timeout=5,text=True)
                self.assertNotIn("PRIVATE",out)
                self.assertFalse((root/"should_not_run").exists())
                return out
            self.assertNotIn("不同安装",inspect())
            duplicate=routes[3]/"agy"
            duplicate.write_bytes(program.read_bytes())
            duplicate.chmod(0o700)
            self.assertIn("PATH 中有 2 个不同安装",inspect())
            self.assertFalse((root/"state").exists())


if __name__=="__main__":unittest.main()
