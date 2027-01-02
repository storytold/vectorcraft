#!/usr/bin/env bash
# App-owned GUI-only nightly tar: no FUSE/AppImage, CLI, association or install hooks.
set -euo pipefail
# --stage builds or packages a part of it (../build-stage.sh); the default does all of it.
ARCH=
BUILD_STAGE=all
while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch) [[ $# -ge 2 ]] || { echo 'missing --arch value' >&2; exit 2; }; ARCH="$2"; shift 2 ;;
    --stage) [[ $# -ge 2 ]] || { echo 'missing --stage value' >&2; exit 2; }; BUILD_STAGE="$2"; shift 2 ;;
    -h|--help) echo 'Usage: nightly.sh --arch x86_64 [--stage all|libraries|link|package|link-package]'; exit 0 ;;
    *) echo "unsupported nightly argument: $1" >&2; exit 2 ;;
  esac
done
[[ "$ARCH" == x86_64 && "$(uname -s)" == Linux ]] || { echo 'only native Linux x86_64 nightly packaging is supported' >&2; exit 2; }
# shellcheck source=../nightly-common.sh
. "$(dirname "${BASH_SOURCE[0]}")/../nightly-common.sh"
nightly_init linux "$ARCH" x86_64-unknown-linux-gnu "$BUILD_STAGE"
OUTPUT="$DIST/vectorcraft-$VERSION-linux-x86_64-nightly.tar.gz"
[[ ! -e "$OUTPUT" && ! -L "$OUTPUT" ]] || nightly_die 'refusing to replace an existing nightly archive'
nightly_build_gui
if stage_ends_before_packaging; then exit 0; fi
STAGE="$NIGHTLY_WORK/stage"
mkdir -p "$STAGE"
# The standard Nightly layout: `<app>` is the launcher and `<app>-bin` the GUI it starts, so an
# unpacked tar is isolated like the packages and the shared smoke can query the entrypoint. The
# launcher is craft-common-actions' canonical template rendered for this app (scripts/nightly_app.py
# launcher); the formats package.sh stages keep their own launcher.
cp "$NIGHTLY_GUI" "$STAGE/vectorcraft-bin"
# Stripped as package.sh strips every other Linux package. nightly-archive.py refuses a member over 1 GiB.
strip "$STAGE/vectorcraft-bin" || nightly_die 'could not strip the staged GUI'
chmod 755 "$STAGE/vectorcraft-bin"
cp "$ROOT/packaging/linux/nightly-tar-launch.sh" "$STAGE/vectorcraft"
chmod 755 "$STAGE/vectorcraft"
# The Nightly art, not stable's: with both channels open the two tars must not share an icon.
cp "$ROOT/assets/app-icon/vectorcraft-nightly.png" "$STAGE/vectorcraft.png"
nightly_copy_notices "$STAGE"
# The private mktemp cwd is the helper authority root, not a CLI path parent.
(cd "$NIGHTLY_WORK" && python3 "$ROOT/packaging/nightly-archive.py" linux stage archive.tar.gz)
nightly_publish_archive "$NIGHTLY_WORK/archive.tar.gz" "$OUTPUT"
