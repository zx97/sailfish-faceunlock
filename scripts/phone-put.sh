#!/bin/sh
# Copy a file to the device and install it atomically.
#
#   ./scripts/phone-put.sh ./libvela_core.so /usr/share/harbour-vela/lib/libvela_core.so
#
# Writing over a running binary fails with "text file busy". The file is copied beside the
# target as defaultuser, then installed as root with one mv, so the running process keeps
# its old inode until it is restarted.
set -eu

HOST=${SFOS_HOST:-phone}
MODE=${SFOS_MODE:-0644}

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <local file> <absolute path on the device>" >&2
    exit 64
fi

SRC=$1
DST=$2

if [ ! -f "$SRC" ]; then
    echo "$0: no such file: $SRC" >&2
    exit 66
fi

case "$DST" in
    /*) ;;
    *)
        echo "$0: the destination must be absolute" >&2
        exit 64
        ;;
esac

NAME=$(basename "$DST")
TMP="/home/defaultuser/.cache/$NAME.new"

ssh "$HOST" 'mkdir -p ~/.cache'
scp -C -q "$SRC" "$HOST:$TMP"
"$(dirname "$0")/phone-exec.sh" "install -m $MODE '$TMP' '$DST' && rm -f '$TMP'"
echo "installed $DST ($MODE)"
