# syntax=docker/dockerfile:1
# Community-maintained self-hosting recipe (see packaging/web/README.md#docker); the official
# web build is the `web` job in .github/workflows/release.yml (packaging/web/package.sh).
#
# Source of truth for the toolchain: release.yml and ci.yml build with the latest *stable* Rust
# (dtolnay/rust-toolchain@stable), not a pinned version. This default is the stable release CI
# used when it was last bumped; raise it when CI's stable moves on. It must stay >= the
# workspace `rust-version` in Cargo.toml.
ARG RUST_VERSION=1.100
ARG NGINX_VERSION=1.28-alpine

FROM rust:${RUST_VERSION}-slim-trixie AS builder
# Must match `TRUNK_VERSION` in the `web` job of .github/workflows/release.yml.
ARG TRUNK_VERSION=0.21.14
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown
RUN set -eu; \
    case "$(uname -m)" in \
        x86_64) arch=x86_64 ;; \
        aarch64) arch=aarch64 ;; \
        *) echo 'The web builder supports amd64 and arm64' >&2; exit 1 ;; \
    esac; \
    asset="trunk-${arch}-unknown-linux-musl.tar.gz"; \
    url="https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}"; \
    cd /tmp; \
    curl -fsSL --retry 3 -A Vectorcraft-dev "$url/$asset" -o "$asset"; \
    curl -fsSL --retry 3 -A Vectorcraft-dev "$url/$asset.sha256" -o "$asset.sha256"; \
    printf '%s  %s\n' "$(cat "$asset.sha256")" "$asset" | sha256sum -c -; \
    tar -xzf "$asset" -C /usr/local/bin trunk; \
    rm "$asset" "$asset.sha256"; \
    trunk --version

# Optional: Fetch craft-fonts for full web font support (e.g. Arabic, CJK)
ARG CRAFT_FONTS=true
ARG CRAFT_FONTS_REPO=https://github.com/storytold/craft-fonts.git
ARG CRAFT_FONTS_REF=b076417b5880bd4154bd22f00695b1d28c6bea83
RUN set -eu; \
    if [ "${CRAFT_FONTS}" = "true" ]; then \
        git clone --depth 1 "${CRAFT_FONTS_REPO}" /craft-fonts \
        && cd /craft-fonts && git fetch --depth 1 origin "${CRAFT_FONTS_REF}" && git checkout "${CRAFT_FONTS_REF}"; \
    fi

WORKDIR /src
COPY . .
WORKDIR /src/apps/vectorcraft-web
# Trunk's `--release` selects Cargo's `release` profile. Set its actual LTO
# override explicitly (the workspace release profile also defaults to thin LTO).
ARG CARGO_PROFILE_RELEASE_LTO=thin
# One codegen unit matches the release CI build but compiles the final crate
# serially, which can take a quarter of an hour on a large workspace. 16 is much
# faster and only slightly larger and slower at run time, so it is the default
# here; pass --build-arg CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 to match CI exactly.
# For the fastest local build, also pass --build-arg CARGO_PROFILE_RELEASE_LTO=false.
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
# Optimize for size and strip the wasm name section before wasm-bindgen runs. The
# unoptimized module is hundreds of MB, and wasm-bindgen holds a multiple of that
# in memory; this keeps the step within a typical Docker VM's RAM. wasm-opt -Oz
# optimizes the final module for size anyway, and the symbol names only serve
# stack traces. Set this to 3 and strip=none for a faster-running artifact.
ARG CARGO_PROFILE_RELEASE_OPT_LEVEL=z
ARG CARGO_PROFILE_RELEASE_STRIP=symbols
# Parallel rustc jobs. Empty uses one per available CPU, which is fastest; set a
# number on a memory-constrained Docker VM if the OOM killer stops the build, e.g.
#   --build-arg CARGO_BUILD_JOBS=2
ARG CARGO_BUILD_JOBS=
# Optional build provenance shown in About and `--version` (crates/engine/src/build_info.rs).
# .git is not in the build context, so pass it in, e.g.
#   --build-arg VECTORCRAFT_BUILD_SHA=$(git rev-parse HEAD) --build-arg VECTORCRAFT_BUILD_DATE=$(date -u +%F)
# Left empty, the build reports itself as a dev build.
ARG VECTORCRAFT_BUILD_SHA=
ARG VECTORCRAFT_BUILD_DATE=
# index.html selects the wasm target and wasm-opt -Oz; Trunk's --release uses Cargo's release profile.
# The cache mounts keep the downloaded crates, the git checkouts (the egui fork and craft-libs,
# which Cargo would otherwise clone again) and compiled artifacts between builds.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    --mount=type=cache,target=/root/.cache/trunk \
    set -eu; \
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$(nproc)}"; \
    if [ "${CRAFT_FONTS}" = "true" ]; then \
        export CRAFT_FONTS_DIR=/craft-fonts; \
    fi; \
    trunk build --release --locked \
    && test -s /src/dist/web/index.html \
    && gzip -9 -k /src/dist/web/*.wasm /src/dist/web/*.js /src/dist/web/index.html \
    && mkdir -p /distribution-notices \
    && for f in README.md LICENSE LICENSE-MIT LICENSE-APACHE COPYRIGHT NOTICE ASSETS.md; do \
         if [ -f "/src/$f" ]; then cp "/src/$f" /distribution-notices/; fi; \
       done \
    && if [ -d /src/licenses ]; then \
         mkdir -p /distribution-notices/licenses \
         && cp -R /src/licenses/. /distribution-notices/licenses/; \
       fi \
    && if [ -d /craft-fonts/fonts ]; then \
         for ofl in /craft-fonts/fonts/*/OFL.txt; do \
           [ -f "$ofl" ] || continue; \
           family="$(basename "$(dirname "$ofl")")"; \
           cp "$ofl" "/distribution-notices/OFL-$family.txt"; \
         done; \
       fi

FROM nginx:${NGINX_VERSION} AS runtime
COPY packaging/web/nginx.conf /etc/nginx/nginx.conf
COPY --from=builder /src/dist/web/ /usr/share/nginx/html/
COPY --from=builder /distribution-notices/ /usr/share/nginx/html/
# Bypass the stock entrypoint: this configuration needs no runtime rewriting.
USER nginx
EXPOSE 8080
ENTRYPOINT []
CMD ["nginx", "-g", "daemon off;"]
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:8080/healthz || exit 1
