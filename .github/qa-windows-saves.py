"""Exercise Windows native file dialogs on the signed portable in an isolated hosted desktop."""
import ctypes
from ctypes import wintypes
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
        before()
        user=ctypes.WinDLL("user32",use_last_error=True)
        callback=ctypes.WINFUNCTYPE(wintypes.BOOL,wintypes.HWND,wintypes.LPARAM)
        user.GetClassNameW.argtypes=[wintypes.HWND,wintypes.LPWSTR,ctypes.c_int]
        user.GetWindowTextW.argtypes=[wintypes.HWND,wintypes.LPWSTR,ctypes.c_int]
        user.GetDlgCtrlID.argtypes=[wintypes.HWND]
        user.GetWindowThreadProcessId.argtypes=[wintypes.HWND,ctypes.POINTER(wintypes.DWORD)]
        user.EnumChildWindows.argtypes=[wintypes.HWND,callback,wintypes.LPARAM]
        user.EnumWindows.argtypes=[callback,wintypes.LPARAM]
        user.IsWindowVisible.argtypes=[wintypes.HWND]
        user.SendMessageW.argtypes=[wintypes.HWND,wintypes.UINT,wintypes.WPARAM,wintypes.LPARAM]
        user.SendMessageW.restype=wintypes.LPARAM
        user.PostMessageW.argtypes=[wintypes.HWND,wintypes.UINT,wintypes.WPARAM,wintypes.LPARAM]
        def controls(parent=None):
            result=[]
            @callback
            def add(hwnd,unused):
                pid=wintypes.DWORD()
                user.GetWindowThreadProcessId(hwnd,ctypes.byref(pid))
                if pid.value==process.pid and user.IsWindowVisible(hwnd):
                    classname=ctypes.create_unicode_buffer(256)
                    title=ctypes.create_unicode_buffer(256)
                    user.GetClassNameW(hwnd,classname,len(classname))
                    user.GetWindowTextW(hwnd,title,len(title))
                    result.append((hwnd,classname.value,user.GetDlgCtrlID(hwnd),title.value))
                return True
            if parent:
                user.EnumChildWindows(parent,add,0)
            else:
                user.EnumWindows(add,0)
            return result
        time.sleep(1)
        print("Active app dialog", state()["fileDialog"], "top windows",controls(),flush=True)
        dialog=wait(lambda: next((c for c in controls() if c[1]=="#32770"),None),"No owned native file dialog")
        children=controls(dialog[0])
        print("Native picker",dialog[3],"controls",[(c[1],c[2],c[3]) for c in children],flush=True)
        edits=[c for c in children if c[1]=="Edit"]
        field=next((c for c in edits if c[2]==1001),edits[0] if len(edits)==1 else None)
        button=next((c for c in children if c[1]=="Button" and c[2]==1),None)
        assert field and button, (edits,button)
        def entered_name():
            value=ctypes.create_unicode_buffer(1000)
            user.SendMessageW(field[0],13,len(value),ctypes.addressof(value))
            return value.value
        wait(entered_name,"Shell did not initialize the suggested file name")
        print("Suggested",entered_name(),flush=True)
        user.SendMessageW(field[0],177,0,-1)  # EM_SETSEL
        for char in str(filename):
            user.SendMessageW(field[0],258,ord(char),1)  # WM_CHAR notifies the shell of the edit.
        assert entered_name()==str(filename), entered_name()
        time.sleep(.4)
        assert user.PostMessageW(button[0],245,0,0)
        time.sleep(.8)
        confirmed=False
        def saved():
            nonlocal confirmed
            if filename.exists() and filename.stat().st_size>0:
                return True
            dialogs=state()["dialogs"]
            if dialogs and not confirmed:
                print("Confirming format options",dialogs[-1].get("title"),flush=True)
                call("ui.dialog.confirm")
                confirmed=True
            return False
        try:
            wait(saved, f"Missing {filename}")
        except AssertionError:
            s=state()
            print("Save state",s["fileDialog"],s["documents"],s["ui"].get("status"),"files",list(root.iterdir()),"windows",controls(),flush=True)
            raise
        wait(lambda: not state()["fileDialog"], "Picker did not close")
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
    renamed_hash=digest(renamed)
    menu_copy=root/"menu save as.vectorcraft"
    engine("shape.rectangle",x=260,y=130,width=30,height=30)
    picker(menu_copy,lambda: call("ui.menu.invoke",command="file.saveAs",params={}))
    wait(lambda: menu_copy.stem in title(), "File > Save As did not switch to the new path")
    assert digest(renamed)==renamed_hash and digest(original)==original_hash
    # Reopen each saved file; template opening creates an untitled document from its contents.
    for path, count in [(original,1),(copy,2),(template,2),(renamed,3),(menu_copy,4)]:
        if path==template:
            engine("file.newFromTemplate",path=str(path))
        else:
            engine("file.open",path=str(path))
        wait(lambda: object_count()==count, f"{path.name} should contain {count} rectangles")
        print(path.name,path.stat().st_size,digest(path),"objects:",count,flush=True)
    engine("file.new",width=700,height=500)
    engine("shape.rectangle",x=240,y=170,width=120,height=80)
    engine("select.none")
    for _ in range(3):
        engine("view.zoomIn")
    engine("tool.select",tool="selection")
    user=ctypes.WinDLL("user32",use_last_error=True)
    user.keybd_event(0x48,0,0,0)
    time.sleep(.08)
    user.keybd_event(0x48,0,2,0)
    wait(lambda: state()["tool"]=="hand","H failed to select Hand")
    time.sleep(.6)
    # Send a real Windows mouse drag in the dedicated runner desktop; the drawing host reads
    # native cursor location between egui frames while its Hand gesture is held.
    view=state()
    x,y,w,h=view["canvasRect"]
    print("Native Hand drag with tool",view["tool"],"in canvas",view["canvasRect"],"of window",view["window"],flush=True)
    assert view["tool"]=="hand",view["tool"]
    hwnd=user.GetForegroundWindow()
    owner=wintypes.DWORD()
    user.GetWindowThreadProcessId(hwnd,ctypes.byref(owner))
    assert owner.value==process.pid,("foreground owner",owner.value,process.pid)
    client=wintypes.RECT()
    assert user.GetClientRect(hwnd,ctypes.byref(client))
    scale=client.right/view["window"][0]
    pt=wintypes.POINT(round((x+w*.47)*scale),round((y+h*.64)*scale))
    assert user.ClientToScreen(hwnd,ctypes.byref(pt))
    before=state()["view"]
    assert user.SetCursorPos(pt.x,pt.y)
    time.sleep(.4)
    user.mouse_event(2,0,0,0,0)
    try:
        for i in range(1,11):
            time.sleep(.06)
            assert user.SetCursorPos(pt.x+i*6,pt.y+i*4)
    finally:
        user.mouse_event(4,0,0,0,0)
    time.sleep(.5)
    after=state()["view"]
    assert before["zoom"]==after["zoom"] and before["center"]!=after["center"],(before,after)
    print("Hand selected by H moved the canvas centre",before["center"],after["center"],flush=True)
finally:
    if process.poll() is None:
        process.terminate()
