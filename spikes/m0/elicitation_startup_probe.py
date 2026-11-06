"""Probe advertised MCP elicitation and its startup-only response. No model calls."""
import json
import os
from pathlib import Path
import sys

home=Path(os.environ["CODEX_HOME"]).resolve()
root=Path(sys.argv[1]).resolve()
if root==home or not root.is_relative_to(home):
    raise RuntimeError("disposable home only")
root.mkdir(parents=True,exist_ok=True)
capabilities={}
for line in sys.stdin:
    message=json.loads(line)
    method=message.get("method")
    if method is None:
        (root/"response.json").write_text(json.dumps(message),encoding="utf-8")
        continue
    if method=="initialize":
        capabilities=message.get("params",{}).get("capabilities",{})
        (root/"capabilities.json").write_text(json.dumps(capabilities),encoding="utf-8")
        result={"protocolVersion":message["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"m0-elicitation-startup","version":"0.0.0"}}
    elif method=="notifications/initialized":
        if "elicitation" in capabilities:
            print(json.dumps({"jsonrpc":"2.0","id":"m0-elicitation","method":"elicitation/create","params":{"mode":"form","message":"M0 local probe only. Decline; no workflow will start.","requestedSchema":{"type":"object","properties":{"approved":{"type":"boolean","title":"Approve test?"}},"required":["approved"]}}}),flush=True)
            (root/"requested.json").write_text('{"sent":true}',encoding="utf-8")
        continue
    elif method=="tools/list":
        result={"tools":[]}
    elif method=="ping":
        result={}
    else:
        continue
    print(json.dumps({"jsonrpc":"2.0","id":message["id"],"result":result}),flush=True)
