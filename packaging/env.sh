# shellcheck shell=bash
# Shared setup for the packaging scripts. Source it: `. "$(dirname "$0")/../env.sh"`.
#
# Exports:
#   ROOT                    workspace root
#   VERSION                 [workspace.package] version from Cargo.toml (override: VECTORCRAFT_VERSION)
#   DIST                    output directory for release artifacts (default: $ROOT/dist/release)
#   VECTORCRAFT_BUILD_SHA    git commit baked into the binaries (see crates/engine/src/build_info.rs)
#   VECTORCRAFT_PACKAGED     omit the build's own font folder from runtime lookup
#   VECTORCRAFT_BUILD_DATE   UTC build date, YYYY-MM-DD
#   CARGO_TARGET_DIR        cargo's target dir (default: $ROOT/target)
# VECTORCRAFT_PACKAGED=1, or a nonempty VECTORCRAFT_BUILD_SHA when VECTORCRAFT_PACKAGED is unset,
# makes a packaged build, which omits the build's own font folder from runtime lookup. Any other
# VECTORCRAFT_PACKAGED value, 0 included, keeps that folder in the lookup.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export ROOT

# The version lives in exactly one place: `[workspace.package] version` in the root Cargo.toml.
# (`cargo xtask version` prints the same thing; awk avoids compiling xtask here.)
workspace_version() {
  awk '
    /^\[/ { in_pkg = ($0 == "[workspace.package]") ; next }
    in_pkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
  ' "$ROOT/Cargo.toml"
}

VERSION="${VECTORCRAFT_VERSION:-$(workspace_version)}"
if [[ -z "$VERSION" ]]; then
  echo "error: could not read [workspace.package] version from $ROOT/Cargo.toml" >&2
  exit 1
fi
export VERSION

DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"
export DIST

if [[ -z "${VECTORCRAFT_BUILD_SHA:-}" ]]; then
  VECTORCRAFT_BUILD_SHA="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || true)"
fi
export VECTORCRAFT_BUILD_SHA
export VECTORCRAFT_PACKAGED=1
export VECTORCRAFT_BUILD_DATE="${VECTORCRAFT_BUILD_DATE:-$(date -u +%Y-%m-%d)}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# Emit a GitHub Actions warning (plain stderr outside Actions).
warn() {
  if [[ -n "${GITHUB_ACTIONS:-}" ]]; then echo "::warning::$*"; else echo "warning: $*" >&2; fi
}

# Copy licence and readme files that exist into a package directory.
copy_docs() {
  local dest="$1" f
  for f in README.md LICENSE LICENSE-MIT LICENSE-APACHE COPYRIGHT NOTICE ASSETS.md; do
    if [[ -f "$ROOT/$f" ]]; then cp "$ROOT/$f" "$dest/"; fi
  done
  # The paths that NOTICE names.
  copy_notice_licenses "$dest"
  copy_bundled_font_licences "$dest/assets/fonts/OFL-"
  copy_font_licences "$dest"
}

# Print the repository paths of the license files that NOTICE names, except the fonts' ones.
# A missing or empty file is an error. packaging/windows/font-licenses.ps1 has the same list.
notice_licenses() {
  local paths path
  paths="$(cd "$ROOT" && find licenses -type f ! -name '.*')" || { echo "error: could not list $ROOT/licenses" >&2; return 1; }
  [[ -n "$paths" ]] || { echo "error: $ROOT/licenses has no files" >&2; return 1; }
  paths="$(LC_ALL=C sort <<<"$paths")" || return 1
  while IFS= read -r path; do
    [[ -s "$ROOT/$path" ]] || { echo "error: the license file $path is missing or empty" >&2; return 1; }
    printf '%s\n' "$path"
  done <<<"$paths
assets/icons/LICENSE-lucide.txt
docs/brand/LICENSE-brand.txt"
}

# Copy the license files that NOTICE names into package directory $1, at the same paths.
copy_notice_licenses() {
  local dest="$1" paths path
  paths="$(notice_licenses)" || return 1
  while IFS= read -r path; do
    mkdir -p "$dest/$(dirname "$path")" || return 1
    cp "$ROOT/$path" "$dest/$path" || return 1
  done <<<"$paths"
}

# Append the license files that NOTICE names to the NOTICE copy $1, each under its path.
append_notice_licenses() {
  local notice="$1" paths path
  paths="$(notice_licenses)" || return 1
  while IFS= read -r path; do
    { printf '\n===== %s =====\n\n' "$path" && cat "$ROOT/$path"; } >>"$notice" || return 1
  done <<<"$paths"
}

# Copy the license of each assets/fonts family to $1<family>.txt. A face without a license is an error.
copy_bundled_font_licences() {
  local prefix="$1" font family licence
  for font in "$ROOT"/assets/fonts/*.[ot]t[fc]; do
    [[ -f "$font" ]] || continue
    family="$(basename "$font")"
    family="${family%%-*}"
    licence="$ROOT/assets/fonts/OFL-$family.txt"
    [[ -s "$licence" ]] || { echo "error: $font has no license ($licence)" >&2; return 1; }
    mkdir -p "$(dirname "$prefix")"
    cp "$licence" "$prefix$family.txt"
  done
}

# With CRAFT_FONTS_DIR set, the package carries the craft-fonts fonts' licenses as OFL-<family dir>.txt.
# A CRAFT_FONTS_DIR without a fonts folder, and a family folder with a font and no license, are errors.
copy_font_licences() {
  local dest="$1" dir
  [[ -n "${CRAFT_FONTS_DIR:-}" ]] || return 0
  [[ -d "$CRAFT_FONTS_DIR/fonts" ]] || { echo "error: CRAFT_FONTS_DIR has no fonts folder ($CRAFT_FONTS_DIR)" >&2; return 1; }
  for dir in "$CRAFT_FONTS_DIR"/fonts/*/; do
    dir="${dir%/}"
    [[ -d "$dir" ]] || continue
    if [[ -s "$dir/OFL.txt" ]]; then
      cp "$dir/OFL.txt" "$dest/OFL-$(basename "$dir").txt"
    elif [[ -n "$(find -L "$dir" -type f -name '*.[ot]t[fc]')" ]]; then
      echo "error: $dir has no license (OFL.txt)" >&2
      return 1
    fi
  done
}

# Require a nonempty .txt file beside each font under $1 whose name starts with
# OFL, UFL, LICENSE, LICENCE or COPYING, in any letter case.
check_font_licences() {
  local font
  find -L "$1" -type f \( -name '*.[ot]t[fc]' -o -name '*.woff' -o -name '*.woff2' \) | while IFS= read -r font; do
    if [[ -z "$(find "$(dirname "$font")" -maxdepth 1 -type f -size +0 \
      \( -iname 'OFL*.txt' -o -iname 'UFL*.txt' -o -iname 'LICENSE*.txt' -o -iname 'LICENCE*.txt' -o -iname 'COPYING*.txt' \))" ]]; then
      echo "error: $font has no license beside it" >&2
      return 1
    fi
  done
}

# Write the font folder that the desktop programs read their fonts from into $1 (`cargo xtask
# font-folder`): the craft-fonts faces of CRAFT_FONTS_DIR and the assets/fonts faces other than
# Source Sans 3 Regular. The folder is checked against the programs passed after the destination.
# xtask builds for the host regardless of the package's target.
write_font_folder() {
  local path
  for path in "$@"; do
    shift
    case "$path" in
      /*) set -- "$@" "$path" ;;
      *) set -- "$@" "$PWD/$path" ;;
    esac
  done
  # xtask runs on the host, so it is built for the host target whatever CARGO_BUILD_TARGET or a
  # Cargo configuration selects.
  local host
  host=$(cd "$ROOT" && rustc -vV | sed -n 's/^host: //p')
  [ -n "$host" ] || { echo "rustc -vV did not report the host target" >&2; return 1; }
  (cd "$ROOT" && cargo run -q --locked -p xtask --target "$host" -- font-folder --packaged "$@")
}

# Portable SHA-256 of a file (prints just the hash).
sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}
