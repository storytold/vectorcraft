#!/usr/bin/env bash
# Make the documents check-thumbnails.sh checks (README.md › Trying it on a Mac), with
# vectorcraft-cli. Written from scratch: no file here comes from another application.
#
# Usage: packaging/macos/quicklook/make-test-files.sh CLI OUT_DIR
#
# Good files (each must get a thumbnail):
#   with-preview.vectorcraft  a new file, saved with the Preview option
#   compressed.vectorcraft    gzipped, version 4, with an image kept after the JSON
#   legacy.drawcraft          the former name's extension and format name (version 1)
#   large.vectorcraft         50,000 paths
# Files without a thumbnail of their own (Finder shows the icon; none may hang):
#   no-preview.vectorcraft    saved with preview off
#   too-new.vectorcraft       a version newer than this VectorCraft reads
#   corrupt.vectorcraft       a compressed file cut short
#   garbage.vectorcraft       random bytes
#   bomb.vectorcraft          gzip that unpacks past the Quick Look JSON cap
set -euo pipefail
CLI="$1"
OUT="$2"
mkdir -p "$OUT"

path_params() {
  python3 - "$1" "$2" <<'PY'
import json, sys
params = json.loads(sys.argv[2])
params["path"] = sys.argv[1]
print(json.dumps(params))
PY
}

# Two coloured shapes on a 600 × 400 artboard, saved with the native options in $2.
save() {
  local params
  params="$(path_params "$1" "$2")"
  "$CLI" run --cmd file.new --params '{"width":600,"height":400}' \
    --cmd shape.rectangle --params '{"x":40,"y":40,"width":320,"height":220}' \
    --cmd paint.setFill --params '{"color":"#d0402c"}' \
    --cmd shape.ellipse --params '{"x":220,"y":150,"width":330,"height":220}' \
    --cmd paint.setFill --params '{"color":"#2c74d0"}' \
    --cmd document.save --params "$params" >/dev/null
}

save "$OUT/with-preview.vectorcraft" '{"preview":true,"compress":false}'
save "$OUT/no-preview.vectorcraft" '{"preview":false}'
save "$OUT/legacy.drawcraft" '{"version":1,"preview":true,"compress":false}'

# Compressed, with a placed image large enough to go after the JSON (version 4).
python3 - "$OUT/noise.png" <<'PY'
import random, struct, sys, zlib
w = h = 96
random.seed(4)
rows = b"".join(b"\0" + bytes(random.randrange(256) for _ in range(w * 3)) for _ in range(h))
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
open(sys.argv[1], "wb").write(png)
PY
place_params="$(path_params "$OUT/noise.png" '{"link":false}')"
save_params="$(path_params "$OUT/compressed.vectorcraft" '{"compress":true,"version":4,"preview":true}')"
"$CLI" run --cmd file.new --params '{"width":600,"height":400}' \
  --cmd file.place --params "$place_params" \
  --cmd shape.ellipse --params '{"x":300,"y":100,"width":250,"height":250}' \
  --cmd paint.setFill --params '{"color":"#3aa14a"}' \
  --cmd document.save --params "$save_params" >/dev/null
rm -f "$OUT/noise.png"

# 50,000 small paths, drawn as an SVG and saved as a native file.
python3 - "$OUT/large.svg" <<'PY'
import random, sys
random.seed(50)
out = ['<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1200" viewBox="0 0 1600 1200">']
for i in range(50_000):
    x, y = random.uniform(0, 1580), random.uniform(0, 1180)
    out.append(f'<path d="M{x:.1f} {y:.1f}l{random.uniform(4, 20):.1f} {random.uniform(-8, 8):.1f}l{random.uniform(-8, 8):.1f} {random.uniform(4, 20):.1f}z" fill="#{random.randrange(0x1000000):06x}"/>')
out.append("</svg>")
open(sys.argv[1], "w").write("\n".join(out))
PY
save_params="$(path_params "$OUT/large.vectorcraft" '{"preview":true}')"
"$CLI" run --in "$OUT/large.svg" --cmd document.save --params "$save_params" >/dev/null
rm -f "$OUT/large.svg"

python3 - "$OUT" <<'PY'
import gzip, json, os, random, sys
from pathlib import Path
out = sys.argv[1]
legacy_path = Path(out, "legacy.drawcraft")
legacy = json.loads(legacy_path.read_bytes())
legacy["format"] = "drawcraft"
legacy_path.write_text(json.dumps(legacy))
# A version from the future: everything else as a good file.
f = json.load(open(os.path.join(out, "with-preview.vectorcraft")))
f["version"] = 99
json.dump(f, open(os.path.join(out, "too-new.vectorcraft"), "w"))
# A compressed file cut short.
whole = open(os.path.join(out, "compressed.vectorcraft"), "rb").read()
open(os.path.join(out, "corrupt.vectorcraft"), "wb").write(whole[:12])
random.seed(7)
open(os.path.join(out, "garbage.vectorcraft"), "wb").write(bytes(random.randrange(256) for _ in range(100_000)))
# JSON larger than the 256 MiB Quick Look cap.
with gzip.open(os.path.join(out, "bomb.vectorcraft"), "wb", compresslevel=9) as g:
    g.write(b'{"format":"vectorcraft","version":4,"preview":null,"pad":"')
    chunk = b"a" * (1 << 20)
    for _ in range(257):
        g.write(chunk)
    g.write(b'"}')
PY
ls -l "$OUT"
