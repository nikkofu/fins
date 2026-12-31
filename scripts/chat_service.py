"""One isolated stdio service per turn. Only public response events reach Fins."""
import json
import os
import signal
import subprocess
import sys
import tempfile

COMMANDS = {
    "opencode": ["opencode","acp"],
    "agy": ["agy","acp","--sandbox","--disable-telemetry","--include-default-customizations=false"],
    "codex": ["codex","app-server","--listen","stdio://"],
    "codex-acp": ["codex-acp","-c",'sandbox_mode="read-only"',"-c",'approval_policy="never"'],
}


def emit(kind, **part):
    print(json.dumps(dict(type=kind,part=part),ensure_ascii=False),flush=True)


class Client:
    def __init__(self, child, name):
        self.child=child
        self.name=name
        self.seq=0
        self.sid=None
        self.active=False
        self.remaining=8_000_000
        self.turn=None
        self.usage=None
        self.text=False
        self.commentary=set()

    def send(self, **obj):
        if self.name!="codex":
            obj["jsonrpc"]="2.0"
        self.child.stdin.write((json.dumps(obj)+"\n").encode())
        self.child.stdin.flush()

    def receive(self):
        raw=self.child.stdout.readline(1048577)
        self.remaining-=len(raw)
        if not raw.endswith(b"\n") or self.remaining<0:
            raise ValueError()
        v=json.loads(raw)
        if "method" in v and "id" in v:
            if v["method"]=="session/request_permission":
                self.send(id=v["id"],result={"outcome":{"outcome":"cancelled"}})
            else:
                self.send(id=v["id"],error={"code":-32601,"message":"Unsupported"})
            return {}
        return v

    def request(self, method, **args):
        self.seq+=1
        self.send(id=self.seq,method=method,params=args)
        while True:
            v=self.receive()
            if v.get("id")==self.seq:
                if "error" in v:
                    err=str(v["error"]).lower()
                    if "limit reached" in err or "quota" in err:
                        print("quota exceeded",file=sys.stderr)
                    elif "auth" in err:
                        print("unauthorized",file=sys.stderr)
                    raise ValueError()
                return v["result"]
            if self.active:
                self.update(v)

    def update(self,v):
        method=v.get("method")
        args=v.get("params",{})
        if self.name=="codex":
            if args.get("threadId")!=self.sid or self.turn and args.get("turnId",self.turn)!=self.turn:
                return
            if method=="item/agentMessage/delta":
                if args.get("itemId") in self.commentary:
                    emit("commentary_delta",text=args["delta"])
                else:
                    self.answer(args["delta"])
            elif method=="item/reasoning/summaryTextDelta":
                emit("summary_delta",text=args["delta"])
            elif method=="thread/tokenUsage/updated":
                self.usage=args["tokenUsage"].get("last")
            elif method in ("item/started","item/completed"):
                item=args["item"]
                if method=="item/started" and item["type"]=="reasoning":
                    emit("reasoning")
                elif item["type"]=="agentMessage" and item.get("phase")=="commentary":
                    if method=="item/started":
                        self.commentary.add(item["id"])
                    else:
                        self.commentary.discard(item["id"])
                elif item["type"] in ("commandExecution","mcpToolCall","webSearch","dynamicToolCall"):
                    self.tool(item.get("id"),item.get("tool",item["type"]),item.get("status"))
            elif method=="turn/completed":
                if self.turn and args["turn"]["id"]!=self.turn:
                    return
                if args["turn"]["status"]!="completed":
                    raise ValueError()
                return True
        elif method=="session/update" and args.get("sessionId")==self.sid:
            update=args["update"]
            kind=update["sessionUpdate"]
            if kind=="agent_message_chunk" and update["content"]["type"]=="text":
                self.answer(update["content"]["text"])
            elif kind=="agent_thought_chunk":
                if not getattr(self,"thinking",False):
                    emit("reasoning")
                    self.thinking=True
            elif kind in ("tool_call","tool_call_update"):
                self.tool(update.get("toolCallId"),update.get("kind",""),update.get("status"))

    def cancel(self):
        if self.active:
            if self.name=="codex" and self.turn:
                self.send(id=self.seq+1,method="turn/interrupt",params={"threadId":self.sid,"turnId":self.turn})
            elif self.name!="codex":
                self.send(method="session/cancel",params={"sessionId":self.sid})

    def answer(self,text):
        if text:
            self.thinking=False
            self.text=True
            emit("response_delta",text=text)

    def tool(self,ident,name,status):
        emit("tool_use",callID=ident,tool=name,state={"status":status})

    def initialize(self, old):
        cwd=os.getcwd()
        client=dict(name="fins",version="0.1.0")
        if self.name=="codex":
            self.request("initialize",clientInfo=client)
            self.send(method="initialized",params={})
            data=self.request("model/list",limit=100)["data"]
            return {m["model"]:[x["reasoningEffort"] for x in m["supportedReasoningEfforts"]] for m in data}
        info=self.request("initialize",clientInfo=client,protocolVersion=1,clientCapabilities={})
        if info["protocolVersion"]!=1:
            raise ValueError()
        params=dict(cwd=cwd,mcpServers=[])
        if old:
            if not info["agentCapabilities"].get("loadSession"):
                raise ValueError()
            session=self.request("session/load",sessionId=old,**params)
            self.sid=old
        else:
            session=self.request("session/new",**params)
            self.sid=session["sessionId"]
        self.options=session.get("configOptions",[])
        return self.values("model")

    def option(self,category):
        return next((o for o in self.options if o.get("category",o["id"])==category),{})

    def values(self,category):
        return [x["value"] for x in self.option(category).get("options",[]) if "value" in x]

    def set_option(self,category,value):
        if value not in self.values(category):
            raise ValueError()
        option=self.option(category)
        self.options=self.request("session/set_config_option",sessionId=self.sid,configId=option["id"],value=value)["configOptions"]
        if self.option(category).get("currentValue")!=value:
            raise ValueError()

    def run(self,model,level,old,prompt):
        chat=self.name=="codex" and "?" not in (model,level)
        if chat:
            emit("service_connecting")
        models=self.initialize(old)
        if chat:
            emit("service_connected")
        if model=="?":
            print(json.dumps(list(models)))
            return
        if model not in models:
            raise ValueError()
        if self.name=="codex":
            levels=models[model]
        else:
            if self.name!="codex-acp":
                self.set_option("mode","plan")
            self.set_option("model",model)
            levels=self.values("thought_level")
        if level=="?":
            print(json.dumps(levels))
            return
        if level and level not in levels:
            raise ValueError()
        if self.name=="codex":
            options=dict(cwd=os.getcwd(),model=model,sandbox="read-only",approvalPolicy="never",config={"mcp_servers":{},"web_search":"disabled"})
            result=self.request("thread/resume",threadId=old,**options) if old else self.request("thread/start",**options)
            self.sid=result["thread"]["id"]
            if old and self.sid!=old:
                raise ValueError()
            self.active=True
            emit("thread_ready")
            self.turn=self.request("turn/start",summary="auto",threadId=self.sid,input=[{"type":"text","text":prompt}],model=model,effort=level or None)["turn"]["id"]
            emit("turn_accepted")
            while not self.update(self.receive()):
                pass
        else:
            if level:
                self.set_option("thought_level",level)
            if self.name!="codex-acp" and self.option("mode").get("currentValue")!="plan":
                raise ValueError()
            self.active=True
            emit("step_start")
            result=self.request("session/prompt",sessionId=self.sid,prompt=[{"type":"text","text":prompt}])
            if result.get("stopReason")!="end_turn":
                raise ValueError()
            self.usage=result.get("usage")
        if not self.text:
            raise ValueError()
        emit("session",sessionID=self.sid)
        u=self.usage or {}
        a,b=u.get("inputTokens"),u.get("outputTokens")
        total=u.get("totalTokens")
        if all(type(x) is int and x>=0 for x in (a,b,total)) and total>=a+b:
            emit("step_finish",tokens={"input":a,"output":b,"reasoning":total-a-b})


def main(name,model,level,old):
    env={k:os.environ[k] for k in ("HOME","PATH","TMPDIR","LANG","USER","SHELL") if k in os.environ}
    env['OPENCODE_CONFIG_CONTENT']='{"permission":{"*":"deny"}}'
    prompt=sys.stdin.read(50000)
    with tempfile.TemporaryDirectory(prefix='fins-service-') as tmp:
        os.chdir(tmp)
        p=subprocess.Popen(COMMANDS[name],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
        try:
            client=Client(p,name)
            def stop(*_):
                client.cancel()
                raise SystemExit(1)
            signal.signal(signal.SIGTERM,stop)
            client.run(model,level,old,prompt)
        finally:
            signal.signal(signal.SIGTERM,signal.SIG_IGN)
            p.terminate()
            try:p.wait(1)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()


if __name__=="__main__":
    try:
        signal.alarm(25 if "?" in sys.argv[2:4] else 920)
        signal.signal(signal.SIGALRM,lambda *_:sys.exit(1))
        main(*sys.argv[1:])
    except Exception:
        sys.exit(1)
