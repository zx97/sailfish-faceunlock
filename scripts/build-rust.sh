#!/bin/sh
# Build sailfish-faceunlock for the phone (aarch64) or the host.
#
#   scripts/build-rust.sh              # host build (tests, development)
#   scripts/build-rust.sh aarch64      # cross-build in podman, goes on the phone
#
# The host rustc ships only the host std, so the cross build runs in Debian 12
# with rustup and the aarch64 gcc. The phone has glibc 2.41, Debian 12 has
# 2.36: building against the older one is the right direction.
#
# The crate registry and the build output live in the project tree
# (.cargo-home/ and target/) so a second run skips most of the compilation.
# Nothing links GStreamer or Qt at build time: the binary is libc-only and
# dlopen()s libgstreamer at run time.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

arch=${1:-host}

case "$arch" in
    host)
        cargo test
        cargo build --release
        ;;
    aarch64)
        work=$(mktemp -d -p /dev/shm)
        chmod 700 "$work"
        trap 'rm -rf "$work"' EXIT INT TERM
        cat > "$work/build.sh" <<'INNER'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    ca-certificates curl file build-essential \
    gcc-aarch64-linux-gnu libc6-dev-arm64-cross
export RUSTUP_HOME=/usr/local/rustup
export CARGO_HOME=/usr/local/cargo
export PATH=/usr/local/cargo/bin:$PATH
if ! command -v cargo >/dev/null 2>&1; then
    curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
fi
rustup target add aarch64-unknown-linux-gnu
# Keep the crate registry in the project tree so later runs (and the host)
# reuse the downloads.
export CARGO_HOME=/src/.cargo-home
export PATH=/usr/local/cargo/bin:$PATH
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
cd /src
cargo build --release --target aarch64-unknown-linux-gnu -p faced
ls -lh target/aarch64-unknown-linux-gnu/release/faced
file target/aarch64-unknown-linux-gnu/release/faced
aarch64-linux-gnu-readelf -d target/aarch64-unknown-linux-gnu/release/faced | grep NEEDED || true
INNER
        podman run --rm -v "$root:/src:z" -v "$work/build.sh:/build.sh:ro,z" \
            docker.io/library/debian:12-slim bash /build.sh
        ;;
    *)
        echo "unknown architecture: $arch (host or aarch64)" >&2
        exit 64
        ;;
esac
