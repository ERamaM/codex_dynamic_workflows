"""Record only non-secret lifecycle fields in a disposable CODEX_HOME."""
import json
import os
from pathlib import Path
import sys
import time

home=Path(os.environ["CODEX_HOME"]).resolve()
target=Path(sys.argv[1]).resolve()
if not target.is_relative_to(home) or target==home:
    raise RuntimeError("hook output must stay inside disposable CODEX_HOME")
value=json.load(sys.stdin)
record={key:value.get(key) for key in ("session_id","hook_event_name","model","source","reason","permission_mode")}
record["input_keys"]=sorted(value.keys())
record["time_ns"]=time.time_ns()
target.parent.mkdir(parents=True,exist_ok=True)
with target.open("a",encoding="utf-8") as log:
    log.write(json.dumps(record)+"\n")
    log.flush()
    os.fsync(log.fileno())
