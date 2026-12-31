"""Run the revision detector in private scratch repositories, no remotes or user config."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
INPUTS=("build.rs","Cargo.toml","Cargo.lock","agents.example.toml","fins.example.toml",
        "src/main.rs","web/desk.html","examples/flows.csv","examples/flow_levels.csv","examples/moneyflow.csv")


class Build(unittest.TestCase):
    def test_all_embedded_files_and_git_worktrees(self):
        with tempfile.TemporaryDirectory() as tmp:
            base=Path(tmp)
            repo=base/"project"
            repo.mkdir()
            exe=base/"revision"
            env={"HOME":str(base),"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":"/dev/null",
                 "GIT_CEILING_DIRECTORIES":str(base),"PATH":os.environ["PATH"]}
            subprocess.run(["rustc","--edition=2024",ROOT/"build.rs","-o",exe],
                           cwd=base,check=True,capture_output=True,timeout=45)

            def git(*args):
                return subprocess.check_output(["git",*args],cwd=repo,env=env,text=True,
                                               stderr=subprocess.PIPE,timeout=10).strip()

            def inspect(where=repo):
                output=subprocess.check_output([exe],cwd=where,env=env,text=True,timeout=10)
                self.assertNotIn("LOCAL_ONLY",output)
                return output.split("cargo:rustc-env=FINS_BUILD=")[1].strip()

            for name in INPUTS:
                file=repo/name
                file.parent.mkdir(exist_ok=True)
                file.write_text(name)
            self.assertEqual(inspect(),"unverified")
            git("init","-q")
            git("add",".")
            git("-c","user.name=Fixture","-c","user.email=test@example.org","commit","-qm","fixture")
            head=git("rev-parse","--short=12","HEAD")
            self.assertEqual(inspect(),head)
            for name in ("agents.toml","fins.toml",".env","state/private"):
                file=repo/name
                file.parent.mkdir(exist_ok=True)
                file.write_text("LOCAL_ONLY")
            self.assertEqual(inspect(),head)
            for name in INPUTS:
                (repo/name).write_text("LOCAL_ONLY")
                self.assertEqual(inspect(),"unverified",name)
                git("add","--",name)
                self.assertEqual(inspect(),"unverified",name)
                git("restore","--source=HEAD","--staged","--worktree","--",name)
            self.assertEqual(inspect(),head)
            (repo/"src/added.rs").write_text("LOCAL_ONLY")
            self.assertEqual(inspect(),"unverified")
            sibling=base/"sibling"
            git("worktree","add","-q","-b","temp",str(sibling),"HEAD")
            self.assertEqual(inspect(sibling),head)
            output=subprocess.check_output([exe],cwd=sibling,env=env,text=True)
            self.assertIn("refs/heads/temp",output)
            self.assertIn("worktrees/sibling/HEAD",output)
            self.assertEqual(inspect(sibling/"src"),"unverified")


if __name__=="__main__":unittest.main()
