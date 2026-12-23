#!/bin/bash
# Integrationstest av woof-seatd mot låtsas-Wolf och låtsas-Sway (ingen GPU eller riktig
# Wolf behövs). Kör från repots rot eller härifrån:
#
#   cargo build --release --manifest-path seatd/Cargo.toml
#   seatd/tests/run-integration.sh
#
# Kontrollerar: skrivbordsavbildningen hämtas före första skrivbordet, äldre inställningar blir användare,
# inloggning från Moonlight (kod, fel kod, val av skrivbord, utloggning), en lobby per plats, lokal session ansluts, plats utan skärm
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
export WOOF_PROC_DIR="$T/proc"
mkdir -p "$T/bin" "$T/state" "$T/run" "$T/sockets" "$T/images" "$T/proc"
cp "$HERE/fake-swaymsg" "$T/bin/swaymsg"
cp "$HERE/fake-podman" "$T/bin/podman"
mkdir -p "$T/wolf/cfg"
printf 'config_version = 7\npaired_clients = []\n\n[gstreamer.video]\ndefault_sink = "queue ! rtpmoonlightpay_video name=moonlight_pay ! appsink"\n' > "$T/wolf/cfg/config.toml"

write_config() {
    cat > "$T/seats.toml" <<EOF
[wolf]
socket = "$T/wolf.sock"
config_file = "$T/wolf/cfg/config.toml"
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
user_field() { state | python3 -c "import json,sys; v=json.load(sys.stdin); print(([u for u in v['users'] if u['name']=='$1'] or [{}])[0].get('$2'))"; }
lobbies() { curl -s --unix-socket "$T/wolf.sock" http://localhost/api/v1/lobbies; }
# Frågar inloggningstjänsten som inloggningsappen i session $1 (dess container låtsas av
# WOOF_PROC_DIR och fake-podman).
login_ask() {
    echo "WoofLogin_$1" > "$T/images/login-name"
    python3 - "$T" "$1" "$2" <<'PY'
import json, os, socket, sys
t, session, msg = sys.argv[1:]
d = f"{t}/proc/{os.getpid()}"; os.makedirs(d, exist_ok=True)
if session != "ingen":
    open(d + "/cgroup", "w").write("0::/machine.slice/libpod-" + (session * 64)[:64] + ".scope/container\n")
s = socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect(t + "/run/login/login.sock")
s.sendall(msg.encode() + b"\n"); print(s.makefile().readline().strip())
PY
}
run_seatd() {
    SWAYSOCK="$T/fake" PATH="$T/bin:$PATH" "$BIN" run "$T/seats.toml" >> "$T/seatd.log" 2>&1 &
    SEATD=$!
    PIDS+=("$SEATD")
    for _ in $(seq 1 40); do curl -s -o /dev/null "http://127.0.0.1:$PORT/" && break; sleep 0.25; done
}
stop_seatd() { kill "$SEATD" 2>/dev/null || true; wait "$SEATD" 2>/dev/null || true; }

python3 "$HERE/mock_wolf.py" "$T/wolf.sock" "$T/wolf/cfg/config.toml" 49110 49210 &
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
check "äldre inställningar blir användare" '[[ "$(user_field plats2 login)" == digits && "$(user_field plats1 login)" == none ]]'
check "PIN ligger inte kvar i klartext" '! grep -q 1234 "$T/seats.toml" && grep -q "pin = \"1234\"" "$T/seats.toml.fore-anvandare"'
check "hash lämnar inte datorn" '! state | grep -qE "\"(hash|salt)\""'
check "lokala sessioner ansluts till lobbyn" '[[ "$(grep -ac "lobbies/join" "$MOCK_LOG")" -ge 2 ]]'
check "plats3 utan skärm körs bara via Moonlight" '[[ "$(seat_field plats3 status)" == *"bara Moonlight"* ]]'
check "fasta klienter lagda i Wolfs config" 'grep -q woof-seat-plats3 "$T/wolf/cfg/config.toml"'
titles() { state | python3 -c "import json,sys; print(','.join(sorted(a['title'] for a in json.load(sys.stdin)['moonlight_apps'])))"; }
check "Moonlight visar bara inloggningen" '[[ "$(titles)" == "Logga in" ]]'
check "Desktop (xfce) göms i listan" '! state | grep -q "Desktop (xfce)"'
check "valet läggs upp en gång" '[[ "$(grep -ac "APP-ADD Logga in" "$MOCK_LOG")" == 1 ]]'

echo "== Inloggning i Moonlight"
curl -s --unix-socket "$T/wolf.sock" "http://localhost/mock/start/Logga%20in" >/dev/null
sleep 4
check "ingen släpps in utan att logga in" '! grep -aq "lobbies/join.*\"777\"" "$MOCK_LOG"'
check "okänd uppringare får inget svar" '[[ -z "$(login_ask ingen "{\"op\":\"users\"}" 2>/dev/null)" ]]'
check "användarna visas" '[[ "$(login_ask 777 "{\"op\":\"users\"}")" == *plats2*digits* ]]'
check "fel kod nekas" '[[ "$(login_ask 777 "{\"op\":\"login\",\"user\":\"plats2\",\"code\":\"0000\"}")" == *"Fel kod"* ]]'
check "öppna utan inloggning nekas" '[[ "$(login_ask 777 "{\"op\":\"open\"}")" == *"Logga in igen"* ]]'
check "rätt kod fungerar" '[[ "$(login_ask 777 "{\"op\":\"login\",\"user\":\"plats2\",\"code\":\"1234\"}")" == *"\"running\":true"* ]]'
check "en annan klient kan inte använda inloggningen" '[[ "$(login_ask 888 "{\"op\":\"open\"}")" == *"Logga in igen"* ]]'
check "klienten släpps in på platsens skrivbord" '[[ "$(login_ask 777 "{\"op\":\"open\"}")" == *"\"ok\":true"* ]] && lobbies | python3 -c "import json,sys; sys.exit([\"777\"] != [c for l in json.load(sys.stdin)[\"lobbies\"] if l[\"name\"]==\"Woof: plats2\" for c in l[\"connected_sessions\"] if c==\"777\"])"'
check "inloggningen gäller en gång" '[[ "$(login_ask 777 "{\"op\":\"open\"}")" == *"Logga in igen"* ]]'
post /api/seat/kick '{"name":"plats2"}'
sleep 3

echo "== Användare"
post /api/user/save '{"name":"Anna Ö","login":"digits","code":"9663"}'
check "ny användare får ett eget id" '[[ "$(user_field "Anna Ö" id)" == anna-o ]]'
check "samma namn två gånger nekas" 'curl -s -u "$AUTH" -X POST -d "{\"name\":\"anna ö\",\"login\":\"none\"}" "http://127.0.0.1:$PORT/api/user/save" | grep -q "redan en användare"'
check "för kort kod nekas" 'curl -s -u "$AUTH" -X POST -d "{\"name\":\"Bo\",\"login\":\"digits\",\"code\":\"12\"}" "http://127.0.0.1:$PORT/api/user/save" | grep -q "4–12"'
curl -s --unix-socket "$T/wolf.sock" "http://localhost/mock/start/Logga%20in" >/dev/null
check "val av skrivbord när inget körs" '[[ "$(login_ask 777 "{\"op\":\"login\",\"user\":\"anna-o\",\"code\":\"9663\"}")" == *"Skrivbord KDE"*"\"running\":false"* ]]'
check "avbildningen hämtas under tiden" '[[ "$(login_ask 777 "{\"op\":\"open\",\"choice\":\"Skrivbord KDE\"}")" == *Hämtar* ]]'
sleep 9
check "skrivbordet öppnas när hämtningen är klar" '[[ "$(login_ask 777 "{\"op\":\"open\"}")" == *"\"ok\":true"* ]]'
check "eget skrivbord med egen hemmapp i klientens storlek" 'grep -aq "lobbies/create.*woof-anna-o\"" "$MOCK_LOG" && grep -a "LOBBY-CREATE.*moonlight-anna-o" "$MOCK_LOG" | grep -q "\"width\": 1600"'
check "valet av skrivbord sparas" '[[ "$(user_field "Anna Ö" app)" == "Skrivbord KDE" ]]'
post /api/user/save '{"id":"anna-o","name":"Anna","app":"Skrivbord KDE","login":"digits","code":""}'
sleep 3
check "namnbyte behåller id, kod och skrivbord" '[[ "$(user_field Anna id)" == anna-o && "$(user_field Anna running)" == True && "$(login_ask 777 "{\"op\":\"login\",\"user\":\"anna-o\",\"code\":\"9663\"}")" == *"\"running\":true"* ]]'
curl -s --unix-socket "$T/wolf.sock" "http://localhost/mock/logout/Woof:%20moonlight-anna-o" >/dev/null
sleep 8
check "utloggning stänger skrivbordet och det startas inte om" '[[ "$(user_field Anna running)" == False ]] && ! lobbies | grep -q moonlight-anna-o'

post /api/clients '[{"id":"777","name":"TV","user":"plats3"}]'
sleep 10
check "automatisk inloggning öppnar användarens skrivbord" '[[ "$(seat_field plats3 moonlight)" == 1 ]]'
check "inloggningsappen väntar vid automatisk inloggning" '[[ "$(login_ask 777 "{\"op\":\"users\"}")" == *"Loggar in plats3"* ]]'
check "utan skärm får skrivbordet klientens storlek, före anslutningen" '[[ "$(grep -aE "^RESIZE|lobbies/join.*\"777\"" "$MOCK_LOG" | tail -2 | head -1)" == "RESIZE Woof: plats3 1600x900@60" ]]'
post /api/seat/kick '{"name":"plats3"}'
post /api/clients '[]'
sleep 6
check "storleken behålls när klienten går" '[[ "$(grep -a ^RESIZE "$MOCK_LOG" | tail -1)" == "RESIZE Woof: plats3 1600x900@60" ]]'
check "en plats med skärm ändras inte" '! grep -aq "RESIZE Woof: plats2 1600" "$MOCK_LOG"'
check "platsens hemmapp är densamma som förut" 'grep -aq "lobbies/create.*woof-plats3\"" "$MOCK_LOG"'
check "samma användare på två platser nekas" 'curl -s -u "$AUTH" -X POST -d "[{\"name\":\"a\",\"user\":\"plats1\"},{\"name\":\"b\",\"user\":\"plats1\"}]" "http://127.0.0.1:$PORT/api/seats" | grep -q "två platser"'
check "plats utan användare nekas" 'curl -s -u "$AUTH" -X POST -d "[{\"name\":\"a\",\"user\":\"okand\"}]" "http://127.0.0.1:$PORT/api/seats" | grep -q "välj en användare"'

mkdir -p "$T/wolf/woof-anna-o/Dokument" "$T/wolf/woof-plats1" "$T/utanfor"
echo hej > "$T/wolf/woof-anna-o/Dokument/brev"; echo kvar > "$T/utanfor/fil"; ln -s "$T/utanfor" "$T/wolf/woof-anna-o/lank"
post /api/user/size '{"id":"anna-o"}'
sleep 1
check "hemmappens storlek visas" '[[ "$(user_field Anna size)" -gt 0 ]]'
post /api/user/delete '{"id":"anna-o","name":"fel"}'
check "borttagning kräver namnet" '[[ "$(user_field Anna id)" == anna-o ]]'
check "användare på en plats kan inte tas bort" 'curl -s -u "$AUTH" -X POST -d "{\"id\":\"plats1\",\"name\":\"plats1\"}" "http://127.0.0.1:$PORT/api/user/delete" | grep -q "används på plats1"'
post /api/user/delete '{"id":"anna-o","name":"Anna"}'
sleep 3
check "användaren och filerna är borta" '[[ "$(user_field Anna id)" == None && -z "$(find "$T/wolf" -maxdepth 1 -name "*anna-o*")" ]]'
check "andras filer och länkade mappar rörs inte" '[[ -d "$T/wolf/woof-plats1" && -s "$T/utanfor/fil" ]]'
login_ask 777 '{"op":"login","user":"plats2","code":"1"}' >/dev/null
for _ in 1 2 3 4; do login_ask 777 '{"op":"login","user":"plats2","code":"1"}' >/dev/null; done
check "fem fel ger väntetid, även med rätt kod" '[[ "$(login_ask 777 "{\"op\":\"login\",\"user\":\"plats2\",\"code\":\"1234\"}")" == *"För många försök"* ]]'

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

echo "== Minne"
check "arbetsminnet visas" 'state | python3 -c "import json,sys; m=json.load(sys.stdin)[\"memory\"]; assert m[0][\"name\"]==\"Arbetsminne\" and 0 < m[0][\"used_mb\"] < m[0][\"total_mb\"]"'

echo "== Riktiga tidsstämplar i Moonlight"
stamps() { grep -c "rtpmoonlightpay_video real_timestamps=true" "$T/wolf/cfg/config.toml"; }
restarts() { state | python3 -c "import json,sys; print(sum('tidsstämplar' in m and 'startar om Wolf' in m for m in json.load(sys.stdin)['messages']))"; }
until_ok() { for _ in $(seq 40); do eval "$1" && return; sleep 0.5; done; return 1; }
check "av från början" '[[ "$(stamps)" == 0 && "$(restarts)" == 0 ]]'
post /api/wolf/timestamps '{"on":true}'
check "på: skrivs i Wolfs konfiguration och Wolf startas om" 'until_ok "[[ \$(stamps) == 1 && \$(restarts) == 1 ]]"'
touch "$FAKE_PODMAN_DIR/gammal-wolf"
post /api/user/save '{"id":"","name":"Tid","app":"Skrivbord","login":"none"}'
check "en Wolf utan inställningen får den inte" 'until_ok "[[ \$(stamps) == 0 ]] && state | grep -q \"saknar riktiga tidsstämplar\""'
rm "$FAKE_PODMAN_DIR/gammal-wolf"
post /api/user/delete '{"id":"tid","name":"Tid"}'
post /api/wolf/timestamps '{"on":false}'
sleep 5
check "av igen" '[[ "$(stamps)" == 0 ]]'

echo "== Moonlight ändrar upplösningen"
resize_mode() { post /api/seats "$(state | python3 -c "import json,sys; s=[x['config'] for x in json.load(sys.stdin)['seats']]; [x.update(moonlight_resize=sys.argv[2]) for x in s if x['name']==sys.argv[1]]; print(json.dumps(s))" "$1" "$2")"; }
sizes() { grep -a "^RESIZE Woof: $1 " "$MOCK_LOG" | sed 's/.* //' | xargs; }
creates="$(grep -ac LOBBY-CREATE "$MOCK_LOG")"
curl -s --unix-socket "$T/wolf.sock" http://localhost/mock/moonlight >/dev/null
ml_seat="$(lobbies | python3 -c "import json,sys; print(json.load(sys.stdin)['lobbies'][0]['name'].removeprefix('Woof: '))")"
own="$(state | python3 -c "import json,sys; m=[s['mode'] for s in json.load(sys.stdin)['seats'] if s['config']['name']==sys.argv[1]][0]; print(f\"{m['width']}x{m['height']}@{m['refresh']}\")" "$ml_seat")"
sleep 6
check "platsen har skärm och behåller sin storlek" '[[ -n "$own" && "$(sizes "$ml_seat")" != *1600x900* ]]'
resize_mode "$ml_seat" always
sleep 7
check "alltid: skrivbordet får klientens storlek" '[[ "$(sizes "$ml_seat")" == *"1600x900@60" ]]'
post /api/seat/kick "{\"name\":\"$ml_seat\"}"
sleep 7
check "skärmens storlek kommer tillbaka när klienten går" '[[ "$(sizes "$ml_seat")" == *"1600x900@60 $own" ]]'
check "valet startar inte om skrivbordet" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == "$creates" ]]'
resize_mode plats3 never
sleep 7
check "aldrig: platsens egen storlek gäller" '[[ "$(sizes plats3)" == "1600x900@60 "* ]]'
resize_mode plats3 no_screen; resize_mode "$ml_seat" no_screen
sleep 2

echo "== Ny plats medan Wolf kör"
seats_json() { state | python3 -c "import json,sys; print(json.dumps([s['config'] for s in json.load(sys.stdin)['seats']] + json.loads(sys.argv[1])))" "$1"; }
three="$(seats_json '[]')"
post /api/user/save '{"id":"","name":"Fyran","app":"Skrivbord","login":"none"}'
lobbies_before="$(grep -ac LOBBY-CREATE "$MOCK_LOG")"
post /api/seats "$(seats_json '[{"name":"plats4","user":"fyran","output":"HDMI-A-9","local":false}]')"
sleep 5
check "den nya platsen startar" '[[ "$(seat_field plats4 running)" == True ]]'
check "bara ett nytt skrivbord, de andra rörs inte" '[[ "$(grep -ac LOBBY-CREATE "$MOCK_LOG")" == $((lobbies_before + 1)) ]]'
check "Wolf startas inte om" '! state | grep -q "klienter i Wolfs konfiguration, startar om Wolf" && grep -aq "clients/add.*woof-seat-plats4" "$MOCK_LOG"'
curl -s --unix-socket "$T/wolf.sock" http://localhost/mock/gammal >/dev/null
post /api/seats "$(printf '%s' "$three" | sed 's/^\[/[{"name":"plats5","user":"fyran","output":"HDMI-A-9","local":false}, /')"
sleep 9
check "en Wolf utan anropet startas om i stället" 'state | grep -q "klienter i Wolfs konfiguration, startar om Wolf" && grep -q woof-seat-plats5 "$T/wolf/cfg/config.toml"'
post /api/seats "$three"
sleep 3
post /api/user/delete '{"id":"fyran","name":"Fyran"}'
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
check "VRR är av från början" '! grep -a "LOBBY-CREATE" "$MOCK_LOG" | grep -q variable_refresh_rate && ! grep -q "adaptive_sync on" "$FAKE_SWAY_LOG"'
stop_seatd

echo "== VRR"
write_config 0 0 0
sed -i 's/^refresh = 0$/refresh = 0\nvrr = true/' "$T/seats.toml"
run_seatd
sleep 6
check "plats1 startas om med VRR" 'grep -a "LOBBY-CREATE" "$MOCK_LOG" | tail -n1 | grep -q "\"variable_refresh_rate\": true"'
check "skärmen följer bildernas takt" 'grep -q "output HDMI-A-1 adaptive_sync on" "$FAKE_SWAY_LOG"'
stop_seatd

echo "== Skrivbord från en äldre version med PIN stängs med sin gamla kod"
python3 - "$T" <<'PY'
import json, socket, sys
t = sys.argv[1]; f = t + "/state/lobbies.json"; st = json.load(open(f))
body = json.dumps({"name": "Woof: plats2", "runner": {}, "pin": [1, 2, 3, 4], "video_settings": {}})
s = socket.socket(socket.AF_UNIX); s.connect(t + "/wolf.sock")
s.sendall(f"POST /api/v1/lobbies/create HTTP/1.1\r\nContent-Length: {len(body)}\r\n\r\n{body}".encode())
lid = json.loads(s.makefile().read().split("\n\n", 1)[-1].split("\r\n\r\n")[-1])["lobby_id"]
key = json.loads(st["plats2"][1]); key["pin"] = "1234"; st["plats2"] = [lid, json.dumps(key)]
json.dump(st, open(f, "w")); open(t + "/gammal", "w").write(lid)
PY
run_seatd
sleep 11
check "plats2:s gamla skrivbord stängdes" 'grep -aq "LOBBY-STOP $(cat "$T/gammal")" "$MOCK_LOG"'
check "valet i Moonlight är kvar" '[[ "$(titles)" == "Logga in" ]]'
stop_seatd

echo
if [[ $fails -eq 0 ]]; then
    echo "Alla kontroller gick igenom."
else
    echo "$fails kontroll(er) misslyckades. Logg från woof-seatd:"
    tail -n 40 "$T/seatd.log"
    exit 1
fi
