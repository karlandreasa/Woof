#!/bin/bash
# Packar Woofs testpaket: woof-seatd + systemfilerna (utom användarens inställningar).
# Används av GitHub Actions ("Build testpaket") och av testerna.
# Användning: make-testpaket.sh <woof-seatd-binär> <utfil.tar.gz> <version>
set -euo pipefail
BIN="$1" OUT="$2" VER="$3"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
P="$T/woof-testpaket"
mkdir -p "$P"
cp -a "$REPO/system_files/usr" "$P/usr"
mkdir -p "$P/etc/containers"
cp -a "$REPO/system_files/etc/containers/systemd" "$P/etc/containers/systemd"
find "$P" -name .gitkeep -delete
install -D -m 0755 "$BIN" "$P/usr/bin/woof-seatd"
printf '%s\n%s\n' "$VER" "$(date -Is)" > "$P/VERSION"
tar -czf "$OUT" -C "$T" woof-testpaket
echo "testpaket $VER: $OUT"
