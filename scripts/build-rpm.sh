#!/bin/sh
# Build the sailfish-faceunlock RPM for aarch64.
#
#   scripts/build-rust.sh aarch64    # prebuilt binary first
#   scripts/build-rpm.sh             # then this
#
# The payload is prebuilt, so the Sailfish SDK image only supplies rpmbuild;
# no Qt or C toolchain is involved. Works the way harbour-vela does it.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

IMAGE=${SFOS_SDK_IMAGE:-ghcr.io/r1tschy/sailfishos-platform-sdk:5.1.0.11-aarch64}
NAME=sailfish-faceunlock
VERSION=0.1.0
BIN=target/aarch64-unknown-linux-gnu/release/faced

if [ ! -x "$BIN" ]; then
    echo "$0: $BIN is missing; run scripts/build-rust.sh aarch64 first" >&2
    exit 1
fi

work=$(mktemp -d -p /dev/shm)
chmod 700 "$work"
trap 'rm -rf "$work"' EXIT INT TERM

pkg="$work/pkg/$NAME-$VERSION"
mkdir -p "$pkg"
cp "$BIN" "$pkg/faced"
cp rpm/sailfish-faced.service rpm/sailfish-faceunlock.conf rpm/sailfish-faceunlock-switch "$pkg/"
cp -r settings "$pkg/"
cp scripts/patch-devicelock.sh "$pkg/"
cp -r translations/qm "$pkg/qm"
cp rpm/sailfish-faceunlock.spec "$pkg/"
tar -C "$work/pkg" -cjf "$work/$NAME-$VERSION.tar.bz2" "$NAME-$VERSION"

if command -v rpmbuild >/dev/null 2>&1; then
    # Native rpmbuild (CI images that ship rpm, or a workstation with rpm).
    rb="$work/rpmbuild"
    for d in SOURCES BUILD RPMS SPECS SRPMS; do
        mkdir -p "$rb/$d"
    done
    cp "$work/$NAME-$VERSION.tar.bz2" "$rb/SOURCES/"
    rpmbuild -bb --target aarch64 --define "_topdir $rb" \
        "$pkg/sailfish-faceunlock.spec"
    find "$rb/RPMS" -name "*.rpm" -exec cp -v {} "$work/" \;
else
    podman run --rm --user root -v "$work:/w:z" "$IMAGE" sh -c '
set -eu
mkdir -p /tmp/rpmbuild/{SOURCES,BUILD,RPMS,SPECS,SRPMS}
cp /w/'"$NAME-$VERSION"'.tar.bz2 /tmp/rpmbuild/SOURCES/
rpmbuild -bb --target aarch64 --define "_topdir /tmp/rpmbuild" /w/pkg/'"$NAME-$VERSION"'/sailfish-faceunlock.spec
find /tmp/rpmbuild/RPMS -name "*.rpm" -exec cp -v {} /w/ \;
'
fi

cp "$work"/*.rpm "$root/"
ls -l "$root"/*.rpm
