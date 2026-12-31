#!/bin/sh
# Add (apply) or remove (revert) the "Visage" section in Jolla's Device lock
# settings page. The stock page is owned by jolla-settings-system; a copy of
# the original file is kept under /var/lib/sailfish-faceunlock so revert
# restores it. Running apply twice is harmless.
set -eu

TARGET=/usr/share/jolla-settings/pages/devicelock/devicelock.qml
BLOCK=/usr/share/sailfish-faceunlock/devicelock-face-section.qml
STATE_DIR=/var/lib/sailfish-faceunlock
BACKUP=$STATE_DIR/devicelock.qml.orig

case "${1:-apply}" in
    apply)
        if [ ! -f "$TARGET" ] || [ ! -f "$BLOCK" ]; then
            echo "faceunlock: $TARGET or $BLOCK missing" >&2
            exit 0
        fi
        if grep -q 'sailfish-faceunlock begin' "$TARGET"; then
            exit 0
        fi
        mkdir -p "$STATE_DIR"
        [ -f "$BACKUP" ] || cp -p "$TARGET" "$BACKUP"
        tmp="$TARGET.faceunlock"
        awk -v block="$BLOCK" '
            BEGIN {
                n = 0
                while ((getline b < block) > 0) {
                    blocklines[++n] = b
                }
                close(block)
            }
            { line[NR] = $0 }
            END {
                inserted = 0
                for (i = 1; i <= NR; i++) {
                    if (!inserted && line[i] == "            SectionHeader {" && (i + 1) in line && line[i + 1] ~ /Security code/) {
                        for (j = 1; j <= n; j++) print blocklines[j]
                        inserted = 1
                    }
                    print line[i]
                }
            }' "$TARGET" > "$tmp"
        if grep -q 'sailfish-faceunlock begin' "$tmp"; then
            chmod 0644 "$tmp"
            mv "$tmp" "$TARGET"
            echo "faceunlock: Visage section added to the Device lock page"
        else
            rm -f "$tmp"
            echo "faceunlock: anchor not found in $TARGET (SFOS page changed?)" >&2
        fi
        ;;
    revert)
        if [ -f "$BACKUP" ]; then
            cp -p "$BACKUP" "$TARGET"
            rm -f "$BACKUP"
        fi
        ;;
    *)
        echo "usage: $0 apply|revert" >&2
        exit 64
        ;;
esac
