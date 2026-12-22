#!/bin/bash
# Testar /usr/libexec/woof/testpaket mot en låtsad rot: rätt filer läggs in, rätt tjänster
# startas om, och en andra körning ändrar ingenting.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$HERE/../.."
SCRIPT="$REPO/system_files/usr/libexec/woof/testpaket"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

# Låtsas-woof-seatd som skriver ut sin användningstext.
printf '#!/bin/sh\necho "Användning: woof-seatd list | run"\n' > "$T/woof-seatd"
"$REPO/build_files/make-testpaket.sh" "$T/woof-seatd" "$T/paket.tar.gz" test123 >/dev/null

# Låtsad installerad rot: samma filer som avbildningen, men prepare.sh och woof-seatd äldre.
R="$T/root"
mkdir -p "$R/etc/containers"
cp -a "$REPO/system_files/usr" "$R/usr"
cp -a "$REPO/system_files/etc/containers/systemd" "$R/etc/containers/systemd"
mkdir -p "$R/usr/bin"
printf '#!/bin/sh\necho gammal\n' > "$R/usr/bin/woof-seatd"
echo "# gammal" >> "$R/usr/libexec/woof/prepare.sh"

run() {
    : > "$T/calls"
    WOOF_TESTPAKET_URL="file://$T/paket.tar.gz" WOOF_ROOT="$R" WOOF_STATUS="$T/status.json" \
    WOOF_SYSTEMCTL="$HERE/fake-cmd" WOOF_BOOTC="$HERE/fake-cmd" FAKE_CMD_LOG="$T/calls" \
        bash "$SCRIPT" > "$T/out" 2>&1
}
fails=0
check() { if eval "$2"; then echo "  OK   $1"; else echo "  FEL  $1"; fails=$((fails + 1)); fi; }

echo "== Första körning"
run
check "status klart" 'grep -q "\"state\":\"klart\"" "$T/status.json"'
check "version i status" 'grep -q "test123" "$T/status.json"'
check "woof-seatd ersatt" 'grep -q Användning "$R/usr/bin/woof-seatd"'
check "prepare.sh ersatt" '! grep -q "# gammal" "$R/usr/libexec/woof/prepare.sh"'
check "wolf startas om" 'grep -q "restart wolf.service" "$T/calls"'
check "woof-seatd startas om sist" '[[ "$(tail -n1 "$T/calls")" == "restart woof-seatd.service" ]]'
check "sway startas inte om" '! grep -q "woof-sway" "$T/calls"'
check "Quadlet inte kopierad (oförändrad)" '[[ ! -e "$R/run/containers/systemd/wolf.container" ]]'

echo "== Andra körning"
run
check "inget att ändra" 'grep -q "inget att ändra" "$T/status.json"'
check "inga omstarter" '[[ ! -s "$T/calls" ]]'

echo "== Ändrad Quadlet hamnar i /run"
sed -i 's/^Image=.*/Image=example\/wolf:gammal/' "$R/etc/containers/systemd/wolf.container"
run
check "Quadlet i /run" 'grep -q "karlandreasa/woof-wolf" "$R/run/containers/systemd/wolf.container"'
check "/etc orört" 'grep -q "example/wolf:gammal" "$R/etc/containers/systemd/wolf.container"'
check "daemon-reload" 'grep -q "daemon-reload" "$T/calls"'

echo "== Trasigt paket"
echo skräp > "$T/paket.tar.gz"
run || true
check "status fel" 'grep -q "\"state\":\"fel\"" "$T/status.json"'

if [[ $fails -ne 0 ]]; then cat "$T/out"; exit 1; fi
echo "Alla kontroller gick igenom."
