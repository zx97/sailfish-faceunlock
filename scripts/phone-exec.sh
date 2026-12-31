#!/bin/sh
# Run one command as root on the Sailfish device over SSH.
#
#   ./scripts/phone-exec.sh 'systemctl restart harbour-vela'
#
# devel-su reads the password from a terminal, so this allocates a pseudo-terminal and
# feeds the password followed by the command, with the delays that were found necessary.
# The password is read from a file and never appears on a command line.
set -eu

HOST=${SFOS_HOST:-phone}
PASSFILE=${SFOS_DEVEL_SU:-$HOME/.config/sfos-devel-su}

if [ "$#" -lt 1 ]; then
    echo "usage: $0 '<root command>'" >&2
    exit 64
fi

if [ ! -r "$PASSFILE" ]; then
    echo "$0: cannot read the devel-su password file ($PASSFILE)" >&2
    exit 77
fi

CMD="$*"
case "$CMD" in
    *'
'*)
        echo "$0: the command must be a single line" >&2
        exit 64
        ;;
esac

# Trailing newlines only; the file holds the password and one line ending.
PASS=$(tr -d '\r\n' < "$PASSFILE")

{
    sleep 1
    echo devel-su
    sleep 2
    printf '%s\n' "$PASS"
    sleep 2
    echo "$CMD"
    sleep 5
    echo exit
    sleep 1
} | timeout -k 5 "${SFOS_TIMEOUT:-90}" ssh -tt "$HOST"
