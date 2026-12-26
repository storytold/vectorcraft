#!/usr/bin/env bash
# The AppleScript dictionary of an app bundle.
#
#   scripting.sh stage APP   copy the dictionary into the bundle (before signing), then check it
#   scripting.sh check APP   fail unless the bundle turns scripting on and holds a valid dictionary
#
# package.sh and `cargo xtask bundle` stage it, and verify.sh checks the app in the DMG. The Nightly
# bundle has none: the ArtCraft Launcher accepts no other file in its Resources (nightly_plist.py).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dictionary="$here/../../crates/ui-egui/src/apple_events/VectorCraft.sdef"
# The system's grammar of these files.
dtd=/System/Library/DTDs/sdef.dtd

die() {
  echo "error: $*" >&2
  exit 1
}

check() {
  local contents="$1/Contents" name enabled
  enabled="$(plutil -extract NSAppleScriptEnabled raw -o - "$contents/Info.plist")" || die 'Info.plist has no NSAppleScriptEnabled'
  [[ "$enabled" == true ]] || die 'Info.plist does not turn NSAppleScriptEnabled on'
  name="$(plutil -extract OSAScriptingDefinition raw -o - "$contents/Info.plist")" || die 'Info.plist has no OSAScriptingDefinition'
  [[ -f "$contents/Resources/$name" ]] || die "Contents/Resources has no $name, the dictionary Info.plist names"
  xmllint --nonet --noout --dtdvalid "$dtd" "$contents/Resources/$name" || die "$name is not a valid scripting dictionary"
  echo "scripting dictionary ok: $name"
}

[[ $# -eq 2 && -d "$2/Contents" ]] || die 'usage: scripting.sh stage|check APP'
case "$1" in
  stage)
    cp "$dictionary" "$2/Contents/Resources/"
    check "$2"
    ;;
  check) check "$2" ;;
  *) die 'usage: scripting.sh stage|check APP' ;;
esac
