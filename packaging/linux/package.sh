#!/usr/bin/env bash
# Build and package VectorCraft for Linux (<arch> is x86_64 or aarch64, or riscv64 when cross-compiling):
#
#   $DIST/vectorcraft-<version>-linux-<arch>.AppImage  any distro with glibc >= the build host's
#   $DIST/vectorcraft-<version>-linux-<arch>.AppImage.zsync  delta updates (needs zsyncmake)
#   $DIST/vectorcraft-<version>-linux-<arch>.deb       Debian, Ubuntu, Mint, Pop!_OS, ...
#   $DIST/vectorcraft-<version>-linux-<arch>.rpm       Fedora, openSUSE, RHEL, ...
#   $DIST/vectorcraft-<version>-linux-<arch>.tar.gz    plain FHS-style tree (bin/, share/)
#
# Usage: packaging/linux/package.sh [--skip-build] [--formats "appimage deb rpm tar"] [--arch-tar-dir DIRECTORY]
#                                   [--stage all|libraries|link|package|link-package]
# --stage builds or packages a part of it (../build-stage.sh); the default does all of it.
#
# Cross-compiling (release.yml's linux-riscv64 job): set CROSS_ARCH (riscv64), CROSS_TARGET (the Rust
# target), CROSS_COMPILE (the binutils prefix, for strip) and EMULATOR (e.g. qemu-riscv64, to
# smoke-test the CLI), and pass --formats "deb rpm tar". GLIBC_FLOOR is the oldest glibc the .deb and
# .rpm accept: by default 2.39 for riscv64 (built on Ubuntu 24.04) and 2.35 for the others.
#
# Needs: cargo; nfpm for deb/rpm (https://nfpm.goreleaser.com); appimagetool for the AppImage
# (downloaded into $CARGO_TARGET_DIR if missing). Build on an old distro (CI: Ubuntu 22.04,
# glibc 2.35) so the binaries run on newer ones. Optional: desktop-file-validate, appstreamcli,
# zsyncmake (the zsync package) for the AppImage's .zsync.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
# shellcheck source=../build-stage.sh
. "$ROOT/packaging/build-stage.sh"
HERE="$ROOT/packaging/linux"
APP_ID=ai.storyteller.vectorcraft

SKIP_BUILD=0
FORMATS="appimage deb rpm tar"
ARCH_TAR_DIR=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --formats) FORMATS="$2"; shift 2 ;;
    --arch-tar-dir)
      [[ -n "${2:-}" ]] || { echo "error: --arch-tar-dir needs a directory" >&2; exit 2; }
      ARCH_TAR_DIR="$2"
      shift 2
      ;;
    --stage) stage_select "${2:-}"; shift 2 ;;
    -h | --help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[[ "$SKIP_BUILD" = 0 || "$BUILD_STAGE" == all ]] || stage_die '--skip-build and --stage cannot be used together'

ARCH="${CROSS_ARCH:-$(uname -m)}"
case "$ARCH" in
  riscv64) DEB_ARCH=riscv64; GLIBC_FLOOR="${GLIBC_FLOOR-2.39}" ;;
  x86_64) DEB_ARCH=amd64 ;;
  aarch64 | arm64) ARCH=aarch64; DEB_ARCH=arm64 ;;
  *) echo "unsupported architecture $ARCH" >&2; exit 2 ;;
esac
GLIBC_FLOOR="${GLIBC_FLOOR-2.35}"
# The .rpm asks for the symbol version of this name, and not every glibc release has one (2.37 has none).
case "$ARCH:$GLIBC_FLOOR" in
  riscv64:2.39 | x86_64:2.35 | x86_64:2.39 | aarch64:2.35 | aarch64:2.39) ;;
  riscv64:*) echo "error: GLIBC_FLOOR must be 2.39 for $ARCH (got '$GLIBC_FLOOR')" >&2; exit 2 ;;
  *) echo "error: GLIBC_FLOOR must be 2.35 or 2.39 for $ARCH (got '$GLIBC_FLOOR')" >&2; exit 2 ;;
esac
export VECTORCRAFT_MAINTAINER="${VECTORCRAFT_MAINTAINER:-VectorCraft maintainers <vectorcraft@storyteller.ai>}"
IS_NIGHTLY=0
if [[ "${VECTORCRAFT_BUILD_CHANNEL:-}" == nightly-v1 || "$VERSION" == *-nightly* ]]; then
  IS_NIGHTLY=1
  export VECTORCRAFT_BUILD_CHANNEL=nightly-v1
  export VECTORCRAFT_OVERRIDE_VERSION="$VERSION"
fi
if [[ "$IS_NIGHTLY" = 1 && "$VERSION" != *-nightly* ]]; then
  BASENAME="vectorcraft-$VERSION-nightly-linux-$ARCH"
else
  BASENAME="vectorcraft-$VERSION-linux-$ARCH"
fi

if [[ -n "$ARCH_TAR_DIR" && "$IS_NIGHTLY" != 1 ]]; then
  echo "error: --arch-tar-dir is only for Nightly builds" >&2
  exit 2
fi

echo "==> VectorCraft $VERSION for Linux $ARCH ($FORMATS, channel=${VECTORCRAFT_BUILD_CHANNEL:-stable})"

# Nightly builds use Cargo.toml's nightly profile; stable releases keep the release profile.
CARGO_PROFILE=release
if [[ "$IS_NIGHTLY" = 1 ]]; then
  CARGO_PROFILE=nightly
  # Nightly programs compile their fonts in and have no font folder.
  export VECTORCRAFT_EMBED_FONTS=1
fi
BIN="$CARGO_TARGET_DIR/${CROSS_TARGET:+$CROSS_TARGET/}$CARGO_PROFILE"
if [[ "$SKIP_BUILD" = 0 ]]; then
  STAGE_PROGRAMS=("$BIN/vectorcraft" "$BIN/vectorcraft-cli")
  stage_build "linux-$ARCH-$CARGO_PROFILE" --profile "$CARGO_PROFILE" --locked -p vectorcraft -p vectorcraft-cli \
    ${CROSS_TARGET:+--target "$CROSS_TARGET"}
fi
if stage_ends_before_packaging; then exit 0; fi
WORK="$CARGO_TARGET_DIR/linux-package"
STAGE="$WORK/root"
rm -rf "$WORK"

# ---- stage an FHS tree (shared by every format) -------------------------------------------------
install -Dm755 "$BIN/vectorcraft" "$STAGE/usr/bin/vectorcraft"
install -Dm755 "$BIN/vectorcraft-cli" "$STAGE/usr/bin/vectorcraft-cli"
"${CROSS_COMPILE:-}strip" "$STAGE/usr/bin/vectorcraft" "$STAGE/usr/bin/vectorcraft-cli" 2>/dev/null || true
# A Nightly's command line reports the version the package has.
if [[ "$IS_NIGHTLY" = 1 && ( -z "${CROSS_TARGET:-}" || -n "${EMULATOR:-}" ) ]]; then
  cli_version="$(${CROSS_TARGET:+"$EMULATOR"} "$STAGE/usr/bin/vectorcraft-cli" --version)"
  if [[ "$cli_version" != "vectorcraft-cli $VERSION" ]]; then
    echo "error: vectorcraft-cli --version printed \"$cli_version\", not the Nightly's version $VERSION" >&2
    exit 2
  fi
fi
if [[ "$IS_NIGHTLY" = 1 ]]; then
  # The standard Nightly layout, for every format this tree feeds (tar, deb/rpm, AppImage, Flatpak):
  # `<app>` is the launcher and `<app>-bin` the GUI it starts in the channel's own profile.
  mv "$STAGE/usr/bin/vectorcraft" "$STAGE/usr/bin/vectorcraft-bin"
  install -Dm755 "$HERE/nightly-launch.sh" "$STAGE/usr/bin/vectorcraft"
fi
install -Dm644 "$HERE/$APP_ID.desktop" "$STAGE/usr/share/applications/$APP_ID.desktop"
if [[ "$IS_NIGHTLY" = 1 ]]; then
  sed -e 's|^StartupWMClass=.*|StartupWMClass=ai.storyteller.vectorcraft.nightly-v1|' \
      "$STAGE/usr/share/applications/$APP_ID.desktop" >"$STAGE/usr/share/applications/$APP_ID.desktop.tmp"
  mv "$STAGE/usr/share/applications/$APP_ID.desktop.tmp" "$STAGE/usr/share/applications/$APP_ID.desktop"
fi
install -Dm644 "$HERE/$APP_ID.mime.xml" "$STAGE/usr/share/mime/packages/$APP_ID.xml"
install -Dm644 "$HERE/$APP_ID.thumbnailer" "$STAGE/usr/share/thumbnailers/$APP_ID.thumbnailer"
mkdir -p "$STAGE/usr/share/metainfo"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@DATE@/$VECTORCRAFT_BUILD_DATE/g" \
  "$HERE/$APP_ID.metainfo.xml.in" >"$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
mkdir -p "$STAGE/usr/share/icons"
cp -R "$ROOT/assets/app-icon/hicolor" "$STAGE/usr/share/icons/"
mkdir -p "$STAGE/usr/share/doc/vectorcraft"
copy_docs "$STAGE/usr/share/doc/vectorcraft"
if [[ "$IS_NIGHTLY" != 1 ]]; then
  # The fonts the programs read from ../share/vectorcraft/fonts beside usr/bin.
  write_font_folder "$STAGE/usr/share/vectorcraft/fonts" "$STAGE/usr/bin/vectorcraft" "$STAGE/usr/bin/vectorcraft-cli"
fi

if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$STAGE/usr/share/applications/$APP_ID.desktop"
fi
if command -v appstreamcli >/dev/null; then
  appstreamcli validate --no-net --explain "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
fi

has() { case " $FORMATS " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
verify_sha256() { printf '%s  %s\n' "$1" "$2" | sha256sum -c -; }

# ---- .tar.gz ------------------------------------------------------------------------------------
if has tar; then
  mkdir -p "$WORK/tar"
  cp -R "$STAGE/usr" "$WORK/tar/$BASENAME"
  tar -C "$WORK/tar" -czf "$DIST/$BASENAME.tar.gz" "$BASENAME"
  echo "wrote $DIST/$BASENAME.tar.gz"
fi

# The Arch handoff keeps the same basename as the plain tarball in a separate directory.
# Flatpak, OCI and direct tar consumers still get the original binary, not this launcher.
if [[ -n "$ARCH_TAR_DIR" ]]; then
  mkdir -p "$ARCH_TAR_DIR"
  if [[ "$(cd "$ARCH_TAR_DIR" && pwd -P)" == "$(cd "$DIST" && pwd -P)" ]]; then
    echo "error: the Arch tar directory must differ from the release directory" >&2
    exit 2
  fi
  bash "$HERE/nightly-arch-tar.sh" "$STAGE/usr" "$WORK/arch-tar" "$ARCH_TAR_DIR" "$BASENAME"
fi

# ---- .deb / .rpm --------------------------------------------------------------------------------
if has deb || has rpm; then
  command -v nfpm >/dev/null || { echo "error: nfpm not found (https://nfpm.goreleaser.com/install/)" >&2; exit 1; }
  export VERSION
  export NFPM_ARCH="$DEB_ARCH"
  NFPM_STAGE="$STAGE"
  export NFPM_NAME="vectorcraft"
  export NFPM_BIN="vectorcraft"
  export NFPM_CLI="vectorcraft-cli"
  if [[ "$IS_NIGHTLY" = 1 ]]; then
    NIGHTLY_DESK_ID="$APP_ID.nightly-v1"
    export NFPM_NAME="vectorcraft-nightly"
    export NFPM_BIN="vectorcraft-nightly"
    export NFPM_CLI="vectorcraft-nightly-cli"
    NFPM_STAGE="$WORK/nfpm-root"
    rm -rf "$NFPM_STAGE"
    cp -R "$STAGE" "$NFPM_STAGE"
    install -Dm755 "$NFPM_STAGE/usr/bin/vectorcraft-bin" "$NFPM_STAGE/usr/lib/vectorcraft-nightly/vectorcraft-bin"
    # The nightly is started the Launcher's way, with its own profile root: the same launcher every
    # other format uses, which finds the GUI at ../lib/vectorcraft-nightly/vectorcraft-bin.
    install -Dm755 "$HERE/nightly-launch.sh" "$NFPM_STAGE/usr/bin/$NFPM_BIN"
    rm -f "$NFPM_STAGE/usr/bin/vectorcraft" "$NFPM_STAGE/usr/bin/vectorcraft-bin"
    # The CLI is a separate program that keeps the environment override: it follows the same folder.
    install -Dm755 "$NFPM_STAGE/usr/bin/vectorcraft-cli" "$NFPM_STAGE/usr/lib/vectorcraft-nightly/vectorcraft-cli"
    cat >"$NFPM_STAGE/usr/bin/$NFPM_CLI" <<'CLI_WRAPPER'
#!/bin/sh
set -eu
if [ -z "${VECTORCRAFT_CONFIG_DIR+x}" ]; then
  profile_base="${XDG_DATA_HOME:-${HOME:?HOME is required}/.local/share}"
  export VECTORCRAFT_CONFIG_DIR="$profile_base/vectorcraft-nightly"
fi
exec /usr/lib/vectorcraft-nightly/vectorcraft-cli "$@"
CLI_WRAPPER
    chmod 755 "$NFPM_STAGE/usr/bin/$NFPM_CLI"
    mv "$NFPM_STAGE/usr/share/doc/vectorcraft" "$NFPM_STAGE/usr/share/doc/$NFPM_NAME"
    sed -e "s#^Exec=vectorcraft\([[:space:]]\|$\)#Exec=$NFPM_BIN\1#" \
        -e "s|^TryExec=vectorcraft$|TryExec=$NFPM_BIN|" \
        -e "s|^Icon=$APP_ID$|Icon=$NIGHTLY_DESK_ID|" \
        -e "s|^Name=VectorCraft$|Name=VectorCraft Nightly|" \
        -e '/^MimeType=/d' \
        "$NFPM_STAGE/usr/share/applications/$APP_ID.desktop" >"$NFPM_STAGE/usr/share/applications/$NIGHTLY_DESK_ID.desktop"
    rm -f "$NFPM_STAGE/usr/share/applications/$APP_ID.desktop"
    sed -e "s|<id>$APP_ID</id>|<id>$NIGHTLY_DESK_ID</id>|g" \
        -e "s|<name>VectorCraft</name>|<name>VectorCraft Nightly</name>|g" \
        -e "s|<launchable type=\"desktop-id\">$APP_ID.desktop</launchable>|<launchable type=\"desktop-id\">$NIGHTLY_DESK_ID.desktop</launchable>|g" \
        -e "s|<icon type=\"stock\">$APP_ID</icon>|<icon type=\"stock\">$NIGHTLY_DESK_ID</icon>|g" \
        -e "s|<binary>vectorcraft</binary>|<binary>$NFPM_BIN</binary>|g" \
        "$NFPM_STAGE/usr/share/metainfo/$APP_ID.metainfo.xml" >"$NFPM_STAGE/usr/share/metainfo/$NIGHTLY_DESK_ID.metainfo.xml"
    rm -f "$NFPM_STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
    rm -rf "$NFPM_STAGE/usr/share/mime"
    rm -rf "$NFPM_STAGE/usr/share/thumbnailers"
    rm -rf "$NFPM_STAGE/usr/share/icons/hicolor"
    NIGHTLY_ICON="$ROOT/assets/app-icon/vectorcraft-nightly.png"
    [[ -f "$NIGHTLY_ICON" ]] || NIGHTLY_ICON="$ROOT/assets/app-icon/hicolor/256x256/apps/$APP_ID.png"
    install -Dm644 "$NIGHTLY_ICON" \
      "$NFPM_STAGE/usr/share/icons/hicolor/256x256/apps/$NIGHTLY_DESK_ID.png"
    # No stable command name stays in the tree: an installed nightly must not replace or conflict
    # with the stable package's own /usr/bin/vectorcraft-cli.
    rm -f "$NFPM_STAGE/usr/bin/vectorcraft-cli"
  fi
  # nfpm expands env vars in fields like `version` and `arch`, but not in `contents[].src`. The glibc
  # version in the dependencies is filled in here too.
  DROP_LIB_TREE=
  # shellcheck disable=SC2016
  [[ -d "$NFPM_STAGE/usr/lib" ]] || DROP_LIB_TREE='\|^  - src: \${STAGE}/usr/lib/|,+2d;'
  # shellcheck disable=SC2016
  sed "${DROP_LIB_TREE}s|\${STAGE}|$NFPM_STAGE|g;s|\${NFPM_BIN}|$NFPM_BIN|g;s|\${NFPM_CLI}|$NFPM_CLI|g;s|\${GLIBC_FLOOR}|$GLIBC_FLOOR|g" "$HERE/nfpm.yaml" >"$WORK/nfpm.yaml"
  # RPM gives a scriptlet a count, not a package name. Stamp only the staged install
  # hook. The removal hook and direct, unstamped RPM builds refresh desktop caches only.
  if [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$VERSION" =~ (^|\.)0[0-9] ]]; then
    echo "error: stable package version components must not have leading zeros: $VERSION" >&2
    exit 2
  fi
  package_id=skip
  if [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$NFPM_NAME" != *-nightly ]]; then
    package_id="${NFPM_NAME}-$VERSION-1.$ARCH"
    [[ "$package_id" =~ ^[a-zA-Z0-9._-]+$ ]] || exit 1
  fi
  sed "s|@ARTCRAFT_PACKAGE@|$package_id|" "$HERE/postinst.sh" >"$WORK/postinstall.sh"
  sed -i "s|^  postinstall: packaging/linux/postinst.sh$|  postinstall: $WORK/postinstall.sh|" "$WORK/nfpm.yaml"
  for fmt in deb rpm; do
    if has "$fmt"; then (cd "$ROOT" && nfpm package -f "$WORK/nfpm.yaml" -p "$fmt" -t "$DIST/$BASENAME.$fmt"); fi
  done
fi

# ---- AppImage -----------------------------------------------------------------------------------
if has appimage; then
  APPIMAGETOOL_VERSION=1.9.1
  case "$ARCH" in
    x86_64) APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
    aarch64) APPIMAGETOOL_SHA256=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
    *) APPIMAGETOOL_SHA256="" ;;
  esac
  # appimagetool otherwise fetches the unpinned type2-runtime `continuous` build and embeds it.
  APPIMAGE_RUNTIME_VERSION=20251108
  case "$ARCH" in
    x86_64) APPIMAGE_RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64) APPIMAGE_RUNTIME_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) APPIMAGE_RUNTIME_SHA256="" ;;
  esac
  if [[ -z "$APPIMAGE_RUNTIME_SHA256" ]]; then
    echo "no pinned AppImage runtime for $ARCH; build the AppImage on x86_64 or aarch64" >&2
    exit 2
  fi
  APPDIR="$WORK/VectorCraft.AppDir"
  cp -R "$STAGE" "$APPDIR"
  # AppRun starts usr/bin/vectorcraft-cli for a leading --cli or a vectorcraft-cli symlink, and
  # usr/bin/vectorcraft otherwise: the GUI, or in a Nightly the launcher every other format uses,
  # which finds the GUI at usr/bin/vectorcraft-bin.
  install -Dm755 "$HERE/AppRun" "$APPDIR/AppRun"
  if [[ "$IS_NIGHTLY" = 1 ]]; then
    APPIMAGE_ID="$APP_ID.nightly-v1"
    sed -e "s|^Icon=$APP_ID$|Icon=$APPIMAGE_ID|" \
        -e "s|^Name=VectorCraft$|Name=VectorCraft Nightly|" \
        -e '/^MimeType=/d' \
        "$APPDIR/usr/share/applications/$APP_ID.desktop" >"$APPDIR/usr/share/applications/$APPIMAGE_ID.desktop"
    rm -f "$APPDIR/usr/share/applications/$APP_ID.desktop"
    cp "$APPDIR/usr/share/applications/$APPIMAGE_ID.desktop" "$APPDIR/$APPIMAGE_ID.desktop"
    rm -rf "$APPDIR/usr/share/icons/hicolor"
    NIGHTLY_ICON="$ROOT/assets/app-icon/vectorcraft-nightly.png"
    [[ -f "$NIGHTLY_ICON" ]] || NIGHTLY_ICON="$ROOT/assets/app-icon/hicolor/256x256/apps/$APP_ID.png"
    install -Dm644 "$NIGHTLY_ICON" \
      "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APPIMAGE_ID.png"
    cp "$NIGHTLY_ICON" "$APPDIR/$APPIMAGE_ID.png"
    ln -s "$APPIMAGE_ID.png" "$APPDIR/.DirIcon"
  else
    cp "$HERE/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
    cp "$ROOT/assets/app-icon/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
    ln -s "$APP_ID.png" "$APPDIR/.DirIcon"
  fi

  TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
  if [[ -z "$TOOL" ]]; then
    if [[ -z "$APPIMAGETOOL_SHA256" ]]; then
      echo "no pinned appimagetool for $ARCH; set APPIMAGETOOL or put appimagetool on PATH" >&2
      exit 2
    fi
    TOOL="$CARGO_TARGET_DIR/appimagetool-$APPIMAGETOOL_VERSION-$ARCH.AppImage"
    if [[ ! -x "$TOOL" ]]; then
      download="$TOOL.download"
      curl --proto '=https' -fsSL -o "$download" \
        "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-$ARCH.AppImage"
      verify_sha256 "$APPIMAGETOOL_SHA256" "$download"
      chmod 755 "$download"
      mv "$download" "$TOOL"
    fi
    verify_sha256 "$APPIMAGETOOL_SHA256" "$TOOL"
  fi
  RUNTIME="$CARGO_TARGET_DIR/appimage-runtime-$APPIMAGE_RUNTIME_VERSION-$ARCH"
  if [[ ! -f "$RUNTIME" ]]; then
    download="$RUNTIME.download"
    curl --proto '=https' -fsSL -o "$download" \
      "https://github.com/AppImage/type2-runtime/releases/download/$APPIMAGE_RUNTIME_VERSION/runtime-$ARCH"
    verify_sha256 "$APPIMAGE_RUNTIME_SHA256" "$download"
    mv "$download" "$RUNTIME"
  fi
  verify_sha256 "$APPIMAGE_RUNTIME_SHA256" "$RUNTIME"
  # Absolute, because appimagetool runs in $DIST below (CARGO_TARGET_DIR or APPIMAGETOOL may be
  # relative, e.g. target/agent-<name>).
  OUT="$(cd "$DIST" && pwd)/$BASENAME.AppImage"
  APPDIR="$(cd "$APPDIR" && pwd)"
  TOOL="$(cd "$(dirname "$TOOL")" && pwd)/$(basename "$TOOL")"
  RUNTIME="$(cd "$(dirname "$RUNTIME")" && pwd)/$(basename "$RUNTIME")"
  # A .zsync left by an earlier run would hide a missing zsyncmake and describe another file.
  rm -f "$OUT.zsync"
  # Update information: AppImageUpdate, AppImageLauncher and the like read it from the file and
  # fetch only the blocks that changed in a newer release, through the .zsync published next to
  # each AppImage on GitHub Releases. `latest` is the newest published release that is not a
  # pre-release. A fork's builds point at its own releases through GITHUB_REPOSITORY.
  REPO="${GITHUB_REPOSITORY:-storytold/vectorcraft}"
  UPDATE_ARGS=()
  if [[ "$IS_NIGHTLY" = 0 ]]; then
    UPDATE_INFO="gh-releases-zsync|${REPO%%/*}|${REPO#*/}|latest|vectorcraft-*-linux-$ARCH.AppImage.zsync"
    UPDATE_ARGS=(-u "$UPDATE_INFO")
  else
    # Nightly releases are GitHub pre-releases (`latest` only selects stable releases), so point
    # zsync update metadata at pre-release tags matching `-nightly` rather than stable `latest`.
    UPDATE_INFO="gh-releases-zsync|${REPO%%/*}|${REPO#*/}|latest-pre|vectorcraft-*-nightly*-linux-$ARCH.AppImage.zsync"
    UPDATE_ARGS=(-u "$UPDATE_INFO")
  fi
  # Extract-and-run: works without FUSE (containers, CI). The output embeds the static runtime,
  # so users don't need libfuse2 either. With zsyncmake on the host (CI installs the zsync
  # package) appimagetool also writes the .zsync, into its working directory, hence the cd.
  (cd "$DIST" && ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream \
    --runtime-file "$RUNTIME" "${UPDATE_ARGS[@]}" "$APPDIR" "$OUT")
  echo "wrote $OUT"
  if [[ -s "$OUT.zsync" ]]; then
    echo "wrote $OUT.zsync"
  else
    warn "zsyncmake not found, so $OUT.zsync was not written; AppImage delta updates need it"
  fi
fi

if [[ -z "${CROSS_TARGET:-}" ]]; then
  "$STAGE/usr/bin/vectorcraft-cli" --version
  if has appimage; then
    if ! appimage_cli_version="$("$APPDIR/AppRun" --cli --version)" ||
      [[ "$appimage_cli_version" != "vectorcraft-cli "* ]]; then
      printf '%s\n' "$appimage_cli_version" >&2
      echo 'AppRun --cli --version failed to produce the vectorcraft-cli version line.' >&2
      exit 2
    fi
    printf '%s\n' "$appimage_cli_version"
  fi
elif [[ -n "${EMULATOR:-}" ]]; then
  "$EMULATOR" "$STAGE/usr/bin/vectorcraft-cli" --version
fi
# Start the app with saved settings. A nightly build has no control channel to open the document over.
if [[ -z "${CROSS_TARGET:-}" && "$IS_NIGHTLY" = 0 ]]; then
  python3 "$ROOT/packaging/start-check.py" "$STAGE/usr/bin/vectorcraft"
  if has appimage; then APPIMAGE_EXTRACT_AND_RUN=1 python3 "$ROOT/packaging/start-check.py" "$OUT"; fi
fi
echo "==> done"
ls -lh "$DIST"
