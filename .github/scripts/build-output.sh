#!/usr/bin/env bash
# Passes a build of windows-tests.yml from one job to the next, which goes on with it, and to the first
# job of a later run (earlier_build.py).
#
#   build-output.sh save <archive>      packs the build
#   build-output.sh restore <archive>   unpacks it and deletes the archive
#   build-output.sh tools <archive>     prints the tools it was built with, and unpacks nothing
#
# The archive holds the target directory, the markers in .ci-cache-meta, and the crates and git
# repositories that Cargo downloaded. craft-common-actions' restore-mtimes action writes and reads the
# markers, except `tools`: `save` writes the output of `earlier_build.py tools` there. Without that output
# the next job can still use the build, but a later run cannot. Both jobs need the same checkout path.
# File times keep their fractions of a second, which Cargo compares.
set -euo pipefail

mode=${1:?save, restore or tools}
archive=${2:?the archive}
home=${CARGO_HOME:-$HOME/.cargo}
tools=$PWD/.ci-cache-meta/tools

case "$mode" in
  save)
    if ! python3 .github/scripts/earlier_build.py tools > "$tools"; then rm -f -- "$tools"; fi
    # The markers come first, so that `tools` reads only the start of the archive.
    paths=("$PWD/.ci-cache-meta" "$PWD/target")
    for path in "$home/registry/index" "$home/registry/cache" "$home/git/db"; do
      if [ -e "$path" ]; then paths+=("$path"); fi
    done
    tar --posix -P --use-compress-program 'zstd -T0' -cf "$archive" "${paths[@]}"
    ls -l "$archive"
    ;;
  restore)
    tar -P --use-compress-program zstd -xf "$archive"
    rm -- "$archive"
    ;;
  tools)
    tar -P --use-compress-program zstd --occurrence=1 -xOf "$archive" "$tools"
    ;;
  *)
    echo "build-output.sh: '$mode' is not save, restore or tools" >&2
    exit 2
    ;;
esac
