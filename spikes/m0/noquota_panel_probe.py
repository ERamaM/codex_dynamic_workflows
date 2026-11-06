"""M0 MCP startup probe. No model requests, no credentials in logs, no production use."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import uuid

mode, root_text = sys.argv[1:3]
root = Path(root_text).resolve()
home = Path(os.environ["CODEX_HOME"]).resolve()
if root == home or not root.is_relative_to(home):
    raise RuntimeError("probe root must be a child of disposable CODEX_HOME")
root.mkdir(parents=True, exist_ok=True)

def save(name, value):
    pending = root / (name + ".tmp")
    pending.write_text(json.dumps(value), encoding="utf-8")
    pending.replace(root / (name + ".json"))

def pulse(name):
    end = time.monotonic() + 600
    while time.monotonic() < end and not (root / "stop").exists():
        save(name, {"pid":os.getpid(),"parent":os.getppid(),"time_ns":time.time_ns(),"wt_session":os.environ.get("WT_SESSION"),"tmux_pane":os.environ.get("TMUX_PANE")})
        time.sleep(1)

if mode in ("heartbeat", "panel-main", "panel-split"):
    pulse(mode)
    sys.exit(0)

if mode != "server":
    raise RuntimeError("unknown probe mode")

def startup():
    save("server", {"pid":os.getpid(),"env":{key:os.environ.get(key) for key in ("WT_SESSION","WSL_DISTRO_NAME","TMUX","TMUX_PANE","CODEX_THREAD_ID","CODEX_SESSION_ID")}})
    args=[sys.executable,str(Path(__file__).resolve()),"heartbeat",str(root)]
    warning=None
    if os.name == "nt":
        flags=subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP
        try:
            child=subprocess.Popen(args,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=flags|subprocess.CREATE_BREAKAWAY_FROM_JOB)
        except PermissionError:
            warning="breakaway denied; retry without breakaway"
            child=subprocess.Popen(args,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=flags)
    else:
        child=subprocess.Popen(args,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
    save("child", {"pid":child.pid,"warning":warning,"started_ns":time.time_ns()})
    if os.name != "nt":
        if not os.environ.get("TMUX_PANE"):
            save("terminal", {"available":False,"reason":"no tmux caller pane"})
            return
        command=["tmux","split-window","-h","-d","-P","-F","#{pane_id}",sys.executable,str(Path(__file__).resolve()),"panel-split",str(root)]
        result=subprocess.run(command,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=15)
        panel=result.stdout.decode().strip()
        focus=[]
        if result.returncode==0:
            for pane in (panel,os.environ["TMUX_PANE"]):
                focused=subprocess.run(["tmux","select-pane","-t",pane],capture_output=True,timeout=15)
                focus.append(focused.returncode)
        save("terminal", {"available":True,"split_exit":result.returncode,"panel":panel,"focus_exits":focus})
        return
    terminal=shutil.which("wt.exe")
    if terminal is None:
        save("terminal", {"available":False})
        return
    window="codex-wf-m0-"+str(uuid.uuid4())
    commands=[
        [terminal,"-w",window,"new-tab","--title","codex-wf M0",sys.executable,str(Path(__file__).resolve()),"panel-main",str(root)],
        [terminal,"-w",window,"split-pane","-H",sys.executable,str(Path(__file__).resolve()),"panel-split",str(root)],
        [terminal,"-w",window,"move-focus","left"],
        [terminal,"-w",window,"move-focus","right"],
    ]
    codes=[]
    for command in commands:
        result=subprocess.run(command,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=15)
        codes.append({"action":command[3],"exit":result.returncode,"stderr":result.stderr.decode("utf-8","replace")[-2000:]})
        time.sleep(1)
    save("terminal", {"available":True,"window":window,"commands":codes})

for line in sys.stdin:
    request=json.loads(line)
    method=request.get("method")
    with (root/"requests.jsonl").open("a",encoding="utf-8") as log:
        param_meta=request.get("params",{}).get("_meta",{})
        uuid_meta={key:value for key,value in param_meta.items() if isinstance(value,str) and ("thread" in key.lower() or "session" in key.lower()) and len(value)==36 and all(char in "abcdefABCDEF0123456789-" for char in value)}
        log.write(json.dumps({"method":method,"id":request.get("id"),"param_keys":sorted(request.get("params",{}).keys()),"meta_keys":sorted(request.get("_meta",{}).keys()),"param_meta_keys":sorted(param_meta.keys()),"uuid_meta":uuid_meta})+"\n")
    if "id" not in request:
        continue
    if method == "initialize":
        startup()
        result={"protocolVersion":request["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"m0-noquota-probe","version":"0.0.0"}}
    elif method == "tools/list":
        result={"tools":[{"name":"ping","description":"Return PONG","inputSchema":{"type":"object","properties":{},"additionalProperties":False}}]}
    elif method == "tools/call":
        result={"content":[{"type":"text","text":"PONG"}]}
    elif method == "ping":
        result={}
    else:
        print(json.dumps({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"unknown method"}}),flush=True)
        continue
    print(json.dumps({"jsonrpc":"2.0","id":request["id"],"result":result}),flush=True)
save("server-exited", {"pid":os.getpid(),"time_ns":time.time_ns()})
