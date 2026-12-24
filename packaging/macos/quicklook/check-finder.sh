#!/usr/bin/env bash
# Usage: bash check-finder.sh VECTORCRAFT_APP QL_PROBE
# Run against a registered app bundle with both extensions signed.
set -euo pipefail
app="$(cd "$1" && pwd -P)"
cli="$app/Contents/MacOS/vectorcraft-cli"
probe="$2"

require_provider() {
  local id="$1" name="$2" listing paths expected
  expected="$app/Contents/PlugIns/$name.appex"
  listing="$(pluginkit -m -v -A -D -i "$id")"
  paths="$(printf '%s\n' "$listing" | awk -F '\t' 'NF >= 4 { print $NF }')"
  if [[ "$paths" != "$expected" || "$listing" =~ ^[[:space:]]*- ]]; then
    printf 'Expected exactly one enabled registration for %s, at %s\n%s\n' "$id" "$expected" "$listing" >&2
    return 1
  fi
}

require_provider ai.storyteller.vectorcraft.thumbnail VectorCraftThumbnail
require_provider ai.storyteller.vectorcraft.preview VectorCraftPreview

fixtures="$(mktemp -d "${TMPDIR:-/tmp}/vc-finder-fixtures.XXXXXX")"
trap 'rm -rf "$fixtures"' EXIT
params="$(python3 - "$fixtures/normal.vectorcraft" <<'PY'
import json, sys
print(json.dumps({"path": sys.argv[1], "preview": True, "compress": False}))
PY
)"
"$cli" run --cmd file.new --params '{"width":600,"height":400}' \
  --cmd shape.rectangle --params '{"x":40,"y":40,"width":320,"height":220}' \
  --cmd paint.setFill --params '{"color":"#d0402c"}' \
  --cmd document.save --params "$params" >/dev/null

# Keep the original saved artwork in each fixture. The gzip fixture exceeds the decoded JSON
# budget. The sparse file exceeds the disk-read budget only if the unrelated blob tail is read.
python3 - "$fixtures" <<'PY'
import gzip, json, sys
from pathlib import Path

folder = Path(sys.argv[1])
plain = (folder / "normal.vectorcraft").read_bytes()
doc = json.loads(plain)
assert doc["preview"]
(folder / "legacy.drawcraft").write_bytes(plain.replace(b'"vectorcraft"', b'"drawcraft"', 1))
with (folder / "large-tail.vectorcraft").open("wb") as file:
    file.write(plain + b"\n\0VCBLOBS\0")
    file.truncate(40 << 20)
with gzip.open(folder / "over-budget.vectorcraft", "wb", compresslevel=1) as file:
    file.write(b'{"padding":"')
    for _ in range(16):
        file.write(b"x" * (1 << 20))
    file.write(b'",' + plain[1:])
(folder / "after-fallback.vectorcraft").write_bytes(plain)
PY

status=0
"$probe" "$fixtures/normal.vectorcraft" thumbnail || status=1
"$probe" "$fixtures/legacy.drawcraft" thumbnail || status=1
"$probe" "$fixtures/large-tail.vectorcraft" thumbnail || status=1
"$probe" "$fixtures/over-budget.vectorcraft" icon || status=1
"$probe" "$fixtures/after-fallback.vectorcraft" thumbnail || status=1
exit "$status"
