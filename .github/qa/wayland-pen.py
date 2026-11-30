import json
import os
from pathlib import Path
import socket
import subprocess
import time
from PIL import Image, ImageChops

directory = Path("/tmp/pen-qa")
for attempt in range(120):
    try:
        connection = socket.create_connection(("127.0.0.1", 48572), timeout=2)
        break
    except OSError:
        time.sleep(0.5)
else:
    raise RuntimeError("VectorCraft control endpoint did not start")

with connection, connection.makefile("rwb") as stream:
    connection.settimeout(30)
    def call(method, **params):
        stream.write((json.dumps(dict(id=1, method=method, params=params))+"\n").encode())
        stream.flush()
        response = json.loads(stream.readline())
        assert response["ok"], response
        return response["result"]

    call("auth", token=os.environ["VECTORCRAFT_CONTROL_TOKEN"])
    call("engine.execute", command="file.new", params=dict(width=500, height=400))
    call("engine.execute", command="shape.rectangle", params=dict(x=0,y=0,width=500,height=400))
    call("engine.execute", command="paint.setFill", params=dict(color="#838383"))
    call("engine.execute", command="select.none", params={})
    call("engine.execute", command="tool.select", params=dict(tool="pen"))
    time.sleep(1)
    view = call("ui.inspect")
    tree = json.loads(subprocess.check_output(["swaymsg","-rt","get_tree"]))
    def windows(node):
        if node.get("app_id"):
            yield node
        for child in node.get("nodes",[]) + node.get("floating_nodes",[]):
            yield from windows(child)
    window, = [w for w in windows(tree) if "vectorcraft" in w["app_id"].lower()]
    assert window["focused"] and window["shell"] == "xdg_shell", window
    a, b, width, height = view["canvasRect"]
    extent = window["rect"]
    x = round(extent["x"] + (a + width*0.43)*extent["width"]/view["window"][0])
    y = round(extent["y"] + (b + height*0.39)*extent["height"]/view["window"][1])
    pointer_process = subprocess.Popen([os.environ["RUNNER_TEMP"]+"/test-pointer",str(x),str(y),"1600","1000"], stdin=subprocess.PIPE)
    time.sleep(1)
    for filename, extra in [("without",[]),("with",["-c"])]:
        subprocess.run(["grim",*extra,str(directory/(filename+".png"))],check=True)
    base, shown = [Image.open(directory/(n+".png")).convert("RGB") for n in ("without","with")]
    pointer_process.stdin.write(f"{x+180} {y}\n".encode())
    pointer_process.stdin.flush()
    time.sleep(1)
    subprocess.run(["grim","-c",str(directory/"away.png")],check=True)
    area = (x-70,y-70,x+70,y+70)
    delta = ImageChops.difference(shown.crop(area),base.crop(area))
    bounds = delta.getbbox()
    if bounds is None:
        away = Image.open(directory/"away.png").convert("RGB")
        bounds = ImageChops.difference(shown.crop(area),away.crop(area)).getbbox()
        print("Compared canvas pixels before and after moving the pointer", flush=True)
    assert bounds, ("moving the seat pointer changed no pixels", x, y, view["canvasRect"], subprocess.check_output(["swaymsg","-rt","get_seats"]).decode())
    pointer = shown.crop(area).crop(bounds)
    count_black=sum(max(rgb) < 25 for rgb in pointer.getdata())
    count_white=sum(min(rgb) > 230 for rgb in pointer.getdata())
    print("Pen dark/light pixels:",count_black,count_white,"on",shown.getpixel((x-12,y-12)),flush=True)
    (directory/"measurements.json").write_text(json.dumps(dict(size=pointer.size,dark=count_black,light=count_white)))
    pointer.resize((pointer.width*8,pointer.height*8),Image.Resampling.NEAREST).save(directory/"nib.png")
    pointer_process.stdin.close()
    assert pointer_process.wait(timeout=5) == 0
    print("Composited cursor size:",pointer.size,"at",x,y, flush=True)
