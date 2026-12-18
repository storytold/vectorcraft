#!/usr/bin/env bash
# Stage both extensions in an app bundle before signing. Usage: stage.sh APP BIN_DIR VERSION
set -euo pipefail
app="$1"
bins="$2"
short="${3%%-*}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

stage() {
  local kind="$1" binary="$2" name="VectorCraft$1"
  local contents="$app/Contents/PlugIns/$name.appex/Contents"
  mkdir -p "$contents/MacOS"
  cp "$bins/$binary" "$contents/MacOS/$name"
  sed "s/@SHORT_VERSION@/$short/g" "$here/$kind-Info.plist.in" >"$contents/Info.plist"
  plutil -lint "$contents/Info.plist"
}

stage Thumbnail vectorcraft-ql-thumbnail
stage Preview vectorcraft-ql-preview
