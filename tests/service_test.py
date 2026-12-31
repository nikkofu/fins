"""Service integration through stdio, without a provider account."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
MOCK=r'''#!/usr/bin/env python3
import sys,json,os
def send(**kw):print(json.dumps(kw),flush=True)
def event(method,**params):send(method=method,params=params)
assert "FUYAO_API_KEY" not in os.environ
sid="12345678-1234-1234-1234-123456789abc"
current={"model":"alt","effort":"low","mode":"build"}
def options():
 return [dict(id=k,currentValue=v,category="thought_level" if k=="effort" else k,options=[dict(value=x) for x in ("plan","high","alt")]) for k,v in current.items()]
for line in sys.stdin:
 v=json.loads(line)
 m=v.get("method")
 args=v.get("params",{})
 i=v.get("id")
 if m=="initialized":continue
 if m=="initialize":result=dict(protocolVersion=1,agentCapabilities={"loadSession":True})
 elif m=="model/list":result={"data":[dict(model="alt",supportedReasoningEfforts=[dict(reasoningEffort="high")])]}
 elif m in ("thread/start","thread/resume"):
  assert args["sandbox"]=="read-only"
  result={"thread":{"id":sid}}
 elif m=="turn/start":
  assert args["effort"]=="high" and args["summary"]=="auto"
  send(id=i,result={"turn":{"id":"run"}})
  event("item/started",threadId=sid,turnId="run",item=dict(type="reasoning"))
  event("item/reasoning/textDelta",threadId=sid,turnId="run",delta="PRIVATE")
  event("item/reasoning/summaryTextDelta",threadId=sid,turnId="run",delta="summary")
  event("item/started",threadId=sid,turnId="run",item=dict(type="agentMessage",phase="commentary",id="c"))
  event("item/agentMessage/delta",threadId=sid,turnId="run",itemId="c",delta="checking")
  for chunk in ["hello ","world"]:
   event("item/agentMessage/delta",threadId=sid,turnId="run",delta=chunk)
  event("turn/completed",threadId=sid,turn={"id":"run","status":"completed"})
  continue
 elif m in ("session/load","session/new"):
  if m=="session/load":
   assert args["sessionId"]==sid
   event("session/update",sessionId=sid,update={"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OLD"}})
  result=dict(sessionId=sid,configOptions=options())
 elif m=="session/set_config_option":
  current[args["configId"]]=args["value"]
  result=dict(configOptions=options())
 elif m=="session/prompt":
  assert current["mode"]=="plan" and current["effort"]=="high"
  send(id=999,method="session/request_permission",params={})
  assert json.loads(sys.stdin.readline())["result"]["outcome"]["outcome"]=="cancelled"
  for kind,text in [("agent_thought_chunk","PRIVATE"),("agent_message_chunk","hello "),("agent_message_chunk","world")]:
   event("session/update",sessionId=sid,update={"sessionUpdate":kind,"content":{"type":"text","text":text}})
  result=dict(stopReason="end_turn",usage=dict(inputTokens=1,outputTokens=2,totalTokens=3))
 else:raise RuntimeError()
 send(id=i,result=result)
'''

class Service(unittest.TestCase):
    def test_services(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ('codex','agy','opencode'):
                exe=Path(tmp)/name
                exe.write_text(MOCK)
                exe.chmod(0o700)
                def run(model,level,session=''):
                    return subprocess.run([sys.executable,'-I',str(ROOT/'scripts/chat_service.py'),name,model,level,session],
                        env={'PATH':tmp+os.pathsep+os.environ['PATH'],'FUYAO_API_KEY':'PRIVATE'},
                        input=b'hello',timeout=6,capture_output=True)
                self.assertIn("alt",json.loads(run("?","").stdout))
                self.assertIn("high",json.loads(run("alt","?").stdout))
                self.assertNotEqual(run("alt","unsupported").returncode,0)
                for old in ('','12345678-1234-1234-1234-123456789abc'):
                    output=run("alt","high",old)
                    self.assertEqual(output.returncode,0)
                    self.assertNotIn(b'PRIVATE',output.stdout)
                    events=list(map(json.loads,output.stdout.splitlines()))
                    self.assertEqual("".join(v["part"]["text"] for v in events if v["type"]=="response_delta"),"hello world")
                    if name=="codex":
                        self.assertEqual([v["type"] for v in events[:7]],[
                            "service_connecting","service_connected","thread_ready",
                            "turn_accepted","reasoning","summary_delta","commentary_delta"])
                        self.assertEqual(events[5]["part"]["text"],"summary")
                        self.assertEqual(events[6]["part"]["text"],"checking")
