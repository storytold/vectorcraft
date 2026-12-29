# shellcheck shell=bash
# Stages of the packaging scripts' cargo build. Sourced after env.sh by linux/package.sh and
# macos/package.sh, and by nightly-common.sh for the nightly scripts. packaging/windows/build-stage.ps1
# does the same for Windows.
#
# `--stage <name>` runs a part of the build, so that several CI jobs can share it:
#
#   all           (default) build and package in one cargo run, as without the argument
#   libraries     compile every crate except the programs, then stop
#   link          build the programs from the compiled crates, then stop
#   package       package the programs that a link stage built
#   link-package  link, then package
#
# Between two jobs, hand over the target folder and keep its permissions and file times. Cargo
# compares the times with those of the sources, so the checkout and Cargo's home folder need the same
# paths and file times too. link and link-package fail when Cargo compiles a library crate again. A
# stage also fails when the stage before it has not finished in this target folder for the same
# commit, version, date, channel, fonts folder (CRAFT_FONTS_DIR) and cargo arguments. package also
# fails when a program changed after the link stage.

BUILD_STAGE=all
STAGE_RECORD=
STAGE_IDENTITY=
# The files the link stage builds, set by the packaging script before stage_build.
STAGE_PROGRAMS=()

# Print an error and exit the calling script with status 2.
stage_die() { printf 'error: %s\n' "$*" >&2; exit 2; }

# Set BUILD_STAGE from the value of --stage.
stage_select() {
  case "${1:-}" in
    all | libraries | link | package | link-package) BUILD_STAGE="$1" ;;
    *) stage_die "--stage needs all, libraries, link, package or link-package, not '${1:-}'" ;;
  esac
}

# Whether this run ends before packaging.
stage_ends_before_packaging() { [[ "$BUILD_STAGE" == libraries || "$BUILD_STAGE" == link ]]; }

# Compile the rustc wrapper for this machine and print its path.
stage_wrapper() {
  local wrapper="$1/stage-rustc"
  (cd "$ROOT" && rustc --edition 2024 -o "$wrapper" packaging/stage-rustc.rs) >&2 || return 1
  printf '%s\n' "$wrapper"
}

# Run cargo build for one stage: stage_cargo libraries|link <folder> <cargo arguments...>
# A rustc wrapper named by the environment must be a command name or an absolute path. A wrapper
# from a Cargo configuration file does not run.
stage_cargo() {
  local stage="$1" folder="$2" inner="${RUSTC_WRAPPER-${CARGO_BUILD_RUSTC_WRAPPER:-}}" wrapper
  shift 2
  wrapper="$(stage_wrapper "$folder")"
  (cd "$ROOT" && VECTORCRAFT_STAGE="$stage" VECTORCRAFT_STAGE_INNER_WRAPPER="$inner" RUSTC_WRAPPER="$wrapper" cargo build "$@")
}

# Fail unless the stage $1 finished for this identity; $2 is the stage that needs it.
stage_require() {
  [[ -f "$STAGE_RECORD.$1" ]] || stage_die "--stage $2 needs a finished --stage $1 in $CARGO_TARGET_DIR"
  [[ "$(cat "$STAGE_RECORD.$1")" == "$STAGE_IDENTITY" ]] ||
    stage_die "--stage $1 ran for another commit, version, date, channel, fonts folder or cargo arguments than this --stage $2"
}

# Print the SHA-256 of every file of STAGE_PROGRAMS, one per line.
stage_program_hashes() {
  local program
  for program in "${STAGE_PROGRAMS[@]}"; do
    [[ -f "$program" && -x "$program" ]] || { echo "error: $program is missing or not executable" >&2; return 1; }
    sha256 "$program" || return 1
  done
}

# The build of a packaging script: stage_build <name> <cargo build arguments...>
# <name> tells apart the builds that share a target folder. Set STAGE_PROGRAMS first.
stage_build() {
  local name="$1" commit folder hashes
  shift
  if [[ "$BUILD_STAGE" == all ]]; then
    (cd "$ROOT" && cargo build "$@")
    return
  fi
  commit="$(git -C "$ROOT" rev-parse HEAD)" || stage_die "--stage $BUILD_STAGE cannot read the checked-out commit"
  [[ "$CARGO_TARGET_DIR" == /* ]] || stage_die "--stage $BUILD_STAGE needs an absolute CARGO_TARGET_DIR, not '$CARGO_TARGET_DIR'"
  folder="$CARGO_TARGET_DIR/packaging-stages"
  mkdir -p "$folder"
  STAGE_RECORD="$folder/$name"
  STAGE_IDENTITY="$(printf '%s\n' "$commit" "$VERSION" "${VECTORCRAFT_BUILD_SHA:-}" \
    "$VECTORCRAFT_BUILD_DATE" "${VECTORCRAFT_BUILD_CHANNEL:-}" "${CRAFT_FONTS_DIR:-}" "$*")"
  case "$BUILD_STAGE" in
    libraries)
      rm -f "$STAGE_RECORD.libraries" "$STAGE_RECORD.link"
      stage_cargo libraries "$folder" "$@"
      printf '%s\n' "$STAGE_IDENTITY" >"$STAGE_RECORD.libraries"
      echo "==> compiled the library crates (--stage libraries)"
      ;;
    link | link-package)
      stage_require libraries "$BUILD_STAGE"
      rm -f "$STAGE_RECORD.link"
      stage_cargo link "$folder" "$@"
      hashes="$(stage_program_hashes)"
      printf '%s\n' "$hashes" >"$STAGE_RECORD.programs"
      printf '%s\n' "$STAGE_IDENTITY" >"$STAGE_RECORD.link"
      echo "==> built the programs (--stage $BUILD_STAGE)"
      ;;
    package)
      stage_require link package
      hashes="$(stage_program_hashes)"
      [[ "$(cat "$STAGE_RECORD.programs")" == "$hashes" ]] || stage_die 'the programs changed after --stage link built them'
      ;;
  esac
}
