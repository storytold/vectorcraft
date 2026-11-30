"""Exercise Windows native file dialogs on the signed portable in an isolated hosted desktop."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time

root = Path(tempfile.mkdtemp(prefix="VectorCraft-GUI-"))
profile = root / "prefs"
profile.mkdir()
with socket.socket() as reserve:
    reserve.bind(("127.0.0.1", 0))
    port = reserve.getsockname()[1]
token = secrets.token_hex(32)
process = subprocess.Popen([sys.argv[1], "--control", str(port), "--automation-read-root", str(root),
                            "--automation-write-root", str(root)], env=dict(os.environ,
                            VECTORCRAFT_CONFIG_DIR=str(profile), VECTORCRAFT_CONTROL_TOKEN=token))

def wait(probe, message, timeout=35):
    end = time.monotonic() + timeout
    while time.monotonic() < end and process.poll() is None:
        value = probe()
        if value:
            return value
        time.sleep(.2)
    raise AssertionError(message)

def connect():
    try:
        return socket.create_connection(("127.0.0.1", port), timeout=1)
    except OSError:
        return None

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

try:
    sock = wait(connect, "Timed out connecting to signed application", 70)
    sock.settimeout(30)
    pipe = sock.makefile("rwb")
    def call(method, **params):
        pipe.write((json.dumps(dict(id=1, method=method, params=params))+"\n").encode())
        pipe.flush()
        result=json.loads(pipe.readline())
        if not result.get("ok"):
            raise RuntimeError((method,result))
        return result.get("result")
    def engine(command, **params):
        return call("engine.execute",command=command,params=params)
    def state():
        return call("ui.inspect")
    def title():
        s=state()
        return s["documents"][s["activeDocument"]]["title"]
    def object_count():
        return sum(len(layer["children"]) for layer in engine("document.inspect")["layers"])
    def picker(filename, before):
        # The native dialog is on its own thread; start the PID-scoped responder before invoking the UI action.
        responder = subprocess.Popen(["powershell.exe","-NoProfile","-File",str(Path(__file__).with_name("qa-fill-save.ps1")),
                                      "-AppProcessId",str(process.pid),"-Filename",str(filename)])
        try:
            before()
            assert responder.wait(timeout=45)==0,filename
            wait(lambda: filename.exists() and filename.stat().st_size>0, f"Missing {filename}")
            wait(lambda: not state()["fileDialog"], "Picker did not close")
        finally:
            if responder.poll() is None:
                responder.kill()
    def shortcut(**mods):
        return call("ui.key",key="s",cmd=True,ctrl=True,**mods)
    call("auth",token=token)
    engine("file.new",width=500,height=350)
    engine("shape.rectangle",x=35,y=40,width=70,height=65)
    original=root/"first.vectorcraft"
    renamed=root/"renamed.vectorcraft"
    copy=root/"saved copy.vectorcraft"
    template=root/"saved template.vctemplate"
    picker(original,shortcut)
    wait(lambda: original.stem in title(), "Unnamed Save did not set title")
    original_hash=digest(original)
    engine("shape.rectangle",x=130,y=90,width=90,height=75)
    picker(renamed,lambda: shortcut(shift=True))
    wait(lambda: renamed.stem in title(), "Save As did not switch to new path")
    assert digest(original)==original_hash
    picker(copy,lambda: shortcut(alt=True))
    assert renamed.stem in title()
    # Save as Template has no shortcut; invoke its normal menu action.
    picker(template,lambda: call("ui.menu.invoke",command="file.saveAsTemplate",params={}))
    assert renamed.stem in title()
    before=digest(renamed)
    engine("shape.rectangle",x=210,y=60,width=40,height=50)
    shortcut()
    wait(lambda: digest(renamed)!=before, "Save did not update the working document")
    assert digest(original)==original_hash
    # Reopen each saved file; template opening creates an untitled document from its contents.
    for path, count in [(original,1),(copy,2),(template,2),(renamed,3)]:
        if path==template:
            engine("file.newFromTemplate",path=str(path))
        else:
            engine("file.open",path=str(path))
        wait(lambda: object_count()==count, f"{path.name} should contain {count} rectangles")
        print(path.name,path.stat().st_size,digest(path),"objects:",count,flush=True)
    view=state(); x,y,w,h=view["canvasRect"]
    engine("tool.select",tool="selection")
    call("ui.key",key="h")
    wait(lambda: state()["tool"]=="hand","H failed to select Hand")
    before=state()["view"]
    call("ui.drag",x=x+w*.4,y=y+h*.4,toX=x+w*.4+60,toY=y+h*.4+40,steps=8)
    after=state()["view"]
    assert before["zoom"]==after["zoom"] and before["center"]!=after["center"],(before,after)
    print("Hand selected by H moved the canvas centre",before["center"],after["center"],flush=True)
finally:
    if process.poll() is None:
        process.terminate()
