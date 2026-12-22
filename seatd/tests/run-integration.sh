#!/bin/bash
# Integrationstest av woof-seatd mot låtsas-Wolf och låtsas-Sway (ingen GPU eller riktig
# Wolf behövs). Kör från repots rot eller härifrån:
#
#   cargo build --release --manifest-path seatd/Cargo.toml
#   seatd/tests/run-integration.sh
#
# Kontrollerar: skrivbordsavbildningen hämtas före första skrivbordet, lobbies skapas per plats (med PIN), lokal session ansluts, plats utan skärm
# körs bara via Moonlight, lokal visning av/på, Moonlight-parning, koppla från Moonlight,
# inloggning och byte av lösenord, återanvändning av lobby efter omstart och att lobbyn
# startas om när upplösningen ändras.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
BIN="${WOOF_SEATD:-$HERE/../target/release/woof-seatd}"
[[ -x "$BIN" ]] || { echo "bygg först: cargo build --release (saknar $BIN)"; exit 1; }
command -v curl >/dev/null || { echo "curl saknas"; exit 1; }

T="$(mktemp -d)"
PORT=18091
export MOCK_LOG="$T/wolf.log" FAKE_SWAY_LOG="$T/sway.log" FAKE_PODMAN_LOG="$T/podman.log" FAKE_PODMAN_DIR="$T/images"
export FAKE_SWAY_UNPLUGGED="$T/urkopplad"
export WOOF_STATE_DIR="$T/state" WOOF_RUN_DIR="$T/run" WOOF_SSH_DIR="$T/ssh"
mkdir -p "$T/bin" "$T/state" "$T/run" "$T/sockets" "$T/images"
cp "$HERE/fake-swaymsg" "$T/bin/swaymsg"
cp "$HERE/fake-podman" "$T/bin/podman"
printf 'config_version = 7\npaired_clients = []\n' > "$T/wolfcfg.toml"

write_config() {
    cat > "$T/seats.toml" <<EOF
[wolf]
socket = "$T/wolf.sock"
config_file = "$T/wolfcfg.toml"
socket_dir = "$T/sockets"
video_port = 49110
audio_port = 49210
[web]
listen = "127.0.0.1:$PORT"
auth_file = "$T/auth.json"
[updates]
automatic = false
[storage]
dedup = false
[[seat]]
name = "plats1"
width = $1
height = ${2:-1080}
refresh = ${3:-60}
default = true
[[seat]]
name = "plats2"
output = "DP-2"
pin = "1234"
devices = ["usb:046d:c52b"]
[[seat]]
name = "plats3"
output = "HDMI-A-9"
EOF
}

PIDS=()
cleanup() { kill "${PIDS[@]}" 2>/dev/null || true; [[ -n "${KEEP:-}" ]] && echo "behåller $T" || rm -rf "$T"; }
trap cleanup EXIT

fails=0
check() { if eval "$2"; then echo "  OK   $1"; else echo "  FEL  $1"; fails=$((fails + 1)); fi; }
state() { curl -s -u "$AUTH" "http://127.0.0.1:$PORT/api/state"; }
post() { curl -s -u "$AUTH" -X POST -d "$2" "http://127.0.0.1:$PORT$1" >/dev/null; }
seat_field() { state | python3 -c "import json,sys; v=json.load(sys.stdin); print([s for s in v['seats'] if s['config']['name']=='$1'][0]['$2'])"; }
run_seatd() {
    SWAYSOCK="$T/fake" PATH="$T/bin:$PATH" "$BIN" run "$T/seats.toml" >> "$T/seatd.log" 2>&1 &
    SEATD=$!
    PIDS+=("$SEATD")
    for _ in $(seq 1 40); do curl -s -o /dev/null "http://127.0.0.1:$PORT/" && break; sleep 0.25; done
}
stop_seatd() { kill "$SEATD" 2>/dev/null || true; wait "$SEATD" 2>/dev/null || true; }

python3 "$HERE/mock_wolf.py" "$T/wolf.sock" "$T/wolfcfg.toml" 49110 49210 &
PIDS+=("$!")
sleep 0.5

echo "== Första start"
write_config 1920
AUTH="admin:JesusRules!"
run_seatd
sleep 5
check "väntar på att skrivbordet hämtas" 'state | grep -q "hämtar skrivbordet"'
check "inga lobbies innan hämtningen är klar" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == 0 ]]'
sleep 15
check "avbildningen hämtas bara en gång" '[[ "$(grep -c "podman pull" "$FAKE_PODMAN_LOG")" == 1 ]]'
AUTH="admin:x"
check "fel lösenord nekas" '[[ "$(curl -s -o /dev/null -w "%{http_code}" -u admin:x http://127.0.0.1:$PORT/api/state)" == 401 ]]'
AUTH="admin:JesusRules!"
check "standardinloggning fungerar" '[[ "$(curl -s -o /dev/null -w "%{http_code}" -u "$AUTH" http://127.0.0.1:$PORT/api/state)" == 200 ]]'
check "tre lobbies skapade" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == 3 ]]'
check "PIN skickas för plats2" 'grep -aq "Woof: plats2.*pin \[1, 2, 3, 4\]" "$MOCK_LOG"'
check "lokala sessioner ansluts till lobbyn" '[[ "$(grep -ac "lobbies/join" "$MOCK_LOG")" -ge 2 ]]'
check "plats3 utan skärm körs bara via Moonlight" '[[ "$(seat_field plats3 status)" == *"bara Moonlight"* ]]'
check "fasta klienter lagda i Wolfs config" 'grep -q woof-seat-plats3 "$T/wolfcfg.toml"'
titles() { state | python3 -c "import json,sys; print(','.join(sorted(a['title'] for a in json.load(sys.stdin)['moonlight_apps'])))"; }
check "Moonlight visar bara Woofs två val" '[[ "$(titles)" == "Skrivbord,Steam Big Picture" ]]'
check "Desktop (xfce) göms i listan" '! state | grep -q "Desktop (xfce)"'
post /api/clients '[{"id":"777","name":"TV","user":"plats3","app":""}]'
curl -s --unix-socket "$T/wolf.sock" http://localhost/mock/start/Skrivbord >/dev/null
sleep 9
check "Moonlight öppnar skrivbordet för klientens användare" '[[ "$(grep -ac "lobbies/join.*\"777\"" "$MOCK_LOG")" == 1 && "$(seat_field plats3 moonlight)" == 1 ]]'
post /api/seat/kick '{"name":"plats3"}'
sleep 6

echo "== Användare"
post /api/clients '[{"id":"777","name":"TV","user":"anna","app":"Skrivbord"}]'
curl -s --unix-socket "$T/wolf.sock" http://localhost/mock/start/Skrivbord >/dev/null
sleep 10
check "användare utan plats får ett eget skrivbord" 'grep -aq "lobbies/create.*woof-anna\"" "$MOCK_LOG" && [[ "$(seat_field moonlight-anna moonlight)" == 1 ]]'
check "platsens hemmapp är platsens namn om ingen användare valts" 'grep -aq "lobbies/create.*woof-plats3\"" "$MOCK_LOG"'
check "samma användare på två platser nekas" 'curl -s -u "$AUTH" -X POST -d "[{\"name\":\"a\",\"user\":\"x\"},{\"name\":\"b\",\"user\":\"x\"}]" "http://127.0.0.1:$PORT/api/seats" | grep -q "två platser"'
post /api/seat/kick '{"name":"moonlight-anna"}'
sleep 3
post /api/seat/close '{"name":"moonlight-anna"}'
sleep 4
check "skrivbordet för Moonlight går att stänga" '! state | python3 -c "import json,sys; sys.exit(not any(s[\"user\"]==\"anna\" for s in json.load(sys.stdin)[\"seats\"]))"'

echo "== Lokal visning av/på, Moonlight, parning"
post /api/seat/local '{"name":"plats2","on":false}'
sleep 3
check "plats2 lokal av" '[[ "$(seat_field plats2 local_on)" == False ]]'
check "skärmen släcks" 'grep -q "output DP-2 power off" "$FAKE_SWAY_LOG"'
curl -s --unix-socket "$T/wolf.sock" http://localhost/mock/moonlight >/dev/null
sleep 7
check "Moonlight-klient syns på platsen" '[[ "$(state | python3 -c "import json,sys; print(sum(s[\"moonlight\"] for s in json.load(sys.stdin)[\"seats\"]))")" == 1 ]]'
ml_seat="$(state | python3 -c "import json,sys; print([s['config']['name'] for s in json.load(sys.stdin)['seats'] if s['moonlight']][0])")"
post /api/seat/kick "{\"name\":\"$ml_seat\"}"
sleep 2
check "koppla från Moonlight" 'grep -aq "sessions/stop.*\"999\"" "$MOCK_LOG"'
post /api/seat/local '{"name":"plats2","on":true}'
sleep 3
check "plats2 lokal på igen" '[[ "$(seat_field plats2 local_on)" == True ]]'
post /api/pair '{"secret":"abc","pin":"1234"}'
sleep 1
check "parning skickas till Wolf" 'grep -aq "PAIRED.*1234" "$MOCK_LOG"'

echo "== Skärm kopplas ur och in"
# shellcheck disable=SC2034 # används i check-strängen nedan
creates_before="$(grep -ac LOBBY-CREATE "$MOCK_LOG")"
touch "$FAKE_SWAY_UNPLUGGED"
sleep 13
check "plats2 tappar sin skärm" '[[ "$(seat_field plats2 status)" == *"bara Moonlight"* ]]'
rm "$FAKE_SWAY_UNPLUGGED"
sleep 14
check "plats2 visas igen på DP-2" '[[ "$(seat_field plats2 output)" == DP-2 && "$(seat_field plats2 status)" != *"bara Moonlight"* ]]'
check "skrivbordet startades inte om" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == "$creates_before" ]]'

echo "== SSH"
post /api/ssh '{"enabled":false,"keys":"ssh-ed25519 AAAATEST test@dator\nskräp"}'
check "ogiltig nyckel nekas" '[[ ! -e "$T/ssh/authorized_keys" ]]'
post /api/ssh '{"enabled":false,"keys":"ssh-ed25519 AAAATEST test@dator"}'
sleep 2
sleep 1
check "nyckel sparas" 'grep -q AAAATEST "$T/ssh/authorized_keys"'
check "nyckel syns i gränssnittet" 'state | grep -q AAAATEST'

echo "== Inloggning"
post /api/auth '{"current":"JesusRules!","user":"andreas","password":"hemligt1"}'
check "gammalt lösenord nekas" '[[ "$(curl -s -o /dev/null -w "%{http_code}" -u "$AUTH" http://127.0.0.1:$PORT/api/state)" == 401 ]]'
AUTH="andreas:hemligt1"
check "nytt lösenord fungerar" '[[ "$(curl -s -o /dev/null -w "%{http_code}" -u "$AUTH" http://127.0.0.1:$PORT/api/state)" == 200 ]]'

echo "== Omstart av woof-seatd återanvänder skrivborden"
stop_seatd
# shellcheck disable=SC2034 # används i check-strängen nedan
creates_before="$(grep -ac LOBBY-CREATE "$MOCK_LOG")"
run_seatd
sleep 6
check "inga nya lobbies" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == "$creates_before" ]]'

echo "== Ändrad upplösning startar om skrivbordet"
stop_seatd
write_config 2560
run_seatd
sleep 6
check "plats1 får ny lobby i 2560" 'grep -a "LOBBY-CREATE" "$MOCK_LOG" | tail -n1 | grep -q "\"width\": 2560"'
stop_seatd

echo "== Automatisk upplösning följer skärmen"
write_config 0 0 0
run_seatd
sleep 6
check "plats1 får skärmens egen upplösning och högsta Hz" 'grep -a "LOBBY-CREATE" "$MOCK_LOG" | tail -n1 | grep "\"width\": 3840" | grep "\"height\": 2160" | grep -q "\"refresh_rate\": 60"'
check "skärmen ställs in på samma läge" 'grep -q "output HDMI-A-1 mode 3840x2160@59.997Hz" "$FAKE_SWAY_LOG"'
check "skärmens lägen syns i gränssnittet" 'state | grep -q "\"hz\": *30"'
stop_seatd

echo "== Borttagen PIN: det gamla skrivbordet stängs med sin gamla kod"
grep -q 'pin = "1234"' "$T/seats.toml" || echo "  (ingen PIN i testkonfigurationen)"
sed -i 's/pin = "1234"/pin = ""/' "$T/seats.toml"
# shellcheck disable=SC2034 # används i check-strängen nedan
stops_before="$(grep -ac LOBBY-STOP "$MOCK_LOG")"
run_seatd
sleep 11
check "plats2:s gamla skrivbord stängdes" '[[ "$(grep -ac LOBBY-STOP "$MOCK_LOG")" == $((stops_before + 1)) ]]'
check "valen i Moonlight är kvar" '[[ "$(titles)" == "Skrivbord,Steam Big Picture" ]]'
stop_seatd

echo
if [[ $fails -eq 0 ]]; then
    echo "Alla kontroller gick igenom."
else
    echo "$fails kontroll(er) misslyckades. Logg från woof-seatd:"
    tail -n 40 "$T/seatd.log"
    exit 1
fi
