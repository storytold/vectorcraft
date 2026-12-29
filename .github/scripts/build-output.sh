#!/usr/bin/env bash
# Passes a build from one job of a workflow run to the next, which goes on with it.
#
#   build-output.sh save <archive>      packs the build
#   build-output.sh restore <archive>   unpacks it and deletes the archive
#
# The archive holds the target directory, the marker that craft-common-actions' restore-mtimes action
# reads (.ci-cache-meta), and the crates and git repositories that Cargo downloaded. Both jobs need the
# same checkout path. File times keep their fractions of a second, which Cargo compares.
set -euo pipefail

mode=${1:?save or restore}
archive=${2:?the archive}
home=${CARGO_HOME:-$HOME/.cargo}
if command -v cygpath >/dev/null; then
  archive=$(cygpath -u "$archive")
  home=$(cygpath -u "$home")
fi

case "$mode" in
  save)
    paths=("$PWD/target" "$PWD/.ci-cache-meta")
    for path in "$home/registry/index" "$home/registry/cache" "$home/git/db"; do
      if [ -e "$path" ]; then paths+=("$path"); fi
    done
    tar --posix -P --use-compress-program 'zstd -T0' -cf "$archive" "${paths[@]}"
    ls -l "$archive"
    ;;
  restore)
    tar -P --use-compress-program 'zstd -T0' -xf "$archive"
    rm -- "$archive"
    ;;
  *)
    echo "build-output.sh: '$mode' is not save or restore" >&2
    exit 2
    ;;
esac
