# shellcheck shell=bash
# Egen ljudserver i skrivbordet (läses in av /opt/gow/startup.sh).
#
# Wolf har en gemensam ljudserver för alla skrivbord. Volymkontrollen i panelen styr serverns
# standardutgång, som kan höra till en annan plats. Här får skrivbordet en egen PipeWire med en
# enda utgång, som skickar ljudet vidare till platsens utgång i Wolf. Misslyckas något används
# Wolfs ljudserver direkt, som förut.
woof_ljud() {
    local server="${PULSE_SERVER:-}" sink="${PULSE_SINK:-}" egen="$XDG_RUNTIME_DIR/pulse/native"
    [[ -n "$server" && -n "$sink" ]] || return 1
    [[ "$server" == /* ]] && server="unix:$server"
    local rent=(env -u PULSE_SERVER -u PULSE_SINK -u PULSE_SOURCE)

    "${rent[@]}" pipewire >/dev/null 2>&1 &
    "${rent[@]}" wireplumber >/dev/null 2>&1 &
    "${rent[@]}" pipewire-pulse >/dev/null 2>&1 &
    for _ in {1..50}; do
        "${rent[@]}" PULSE_SERVER="unix:$egen" timeout 2 pactl info >/dev/null 2>&1 && break
        sleep 0.1
    done
    "${rent[@]}" PULSE_SERVER="unix:$egen" timeout 5 pactl load-module module-tunnel-sink \
        "server=$server" "sink=$sink" sink_name=woof_skrivbord latency_msec=20 \
        'sink_properties="device.description=\"Skrivbordets ljud\""' >/dev/null || return 1
    # Går först när wireplumber är igång, vilket kan ta någon sekund när datorn har mycket att göra.
    local vald=1
    for _ in {1..50}; do
        "${rent[@]}" PULSE_SERVER="unix:$egen" timeout 2 pactl set-default-sink woof_skrivbord 2>/dev/null && vald=0 && break
        sleep 0.1
    done
    ((vald == 0)) || return 1

    # Mikrofonen: läser det woof-seatd skickar (se seatd/src/mic.rs), annars tyst. Utan den vore
    # skrivbordets eget ljud förvald mikrofon.
    if [[ -d /run/woof-ljud ]]; then
        "${rent[@]}" PULSE_SERVER="unix:$egen" timeout 5 pactl load-module module-pipe-source \
            file=/run/woof-ljud/mikrofon source_name=woof_mikrofon format=s16le rate=48000 channels=1 \
            'source_properties="device.description=\"Mikrofon\""' >/dev/null \
            && "${rent[@]}" PULSE_SERVER="unix:$egen" timeout 5 pactl set-default-source woof_mikrofon \
            || gow_log "[woof] mikrofonen kunde inte läggas upp"
    fi

    unset PULSE_SINK PULSE_SOURCE
    export PULSE_SERVER="unix:$egen"
}
if woof_ljud; then
    gow_log "[woof] egen ljudserver i skrivbordet"
else
    gow_log "[woof] egen ljudserver kunde inte startas, använder Wolfs"
fi
