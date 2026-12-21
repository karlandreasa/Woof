#!/bin/bash
# Woof: nätverk för skrivborden. Körs vid varje start (datorn kan ha ett annat nätverkskort
# än förra gången, eftersom disken flyttas mellan datorer).
#
#  Kabel: Podman-nätverket "woof-lan" (macvlan på nätverkskortet, adress via DHCP från din
#         router). Varje skrivbord får egen MAC och IP i det lokala nätverket. Eftersom
#         macvlan inte låter värden prata med sina egna containrar får värden ett eget
#         macvlan-gränssnitt ("woof-shim") som används för trafik till det lokala nätverket.
#  Wifi:  wifi godtar inte flera MAC-adresser via en anslutning, så skrivborden delar
#         värdens adress via Podmans vanliga NAT-nätverk.
set -euo pipefail

ENV_FILE=/run/woof/network.env
mkdir -p /run/woof
log() { echo "woof-network: $*"; }
write_mode() { echo "WOOF_NETWORK=$1" > "$ENV_FILE"; log "läge: $1"; }

# Vänta (högst 60 s) på en standardväg ut.
dev=""
for _ in $(seq 1 30); do
    dev="$(ip -o route show default 2>/dev/null | awk '{for (i=1;i<NF;i++) if ($i=="dev") print $(i+1)}' | grep -v '^woof-shim$' | head -n1 || true)"
    [[ -n "$dev" ]] && break
    sleep 2
done

if [[ -z "$dev" ]]; then
    log "inget nätverk, skrivborden får NAT"
    write_mode podman
    exit 0
fi

if [[ -d "/sys/class/net/$dev/wireless" || -L "/sys/class/net/$dev/phy80211" ]]; then
    log "$dev är trådlöst, skrivborden får NAT"
    write_mode podman
    exit 0
fi

log "trådbundet nätverk via $dev"

# Wake-on-LAN (magiskt paket) på nätverkskortet, så att datorn kan väckas ur viloläge.
wol_mac="$(cat "/sys/class/net/$dev/address" 2>/dev/null || true)"
conn="$(nmcli -g GENERAL.CONNECTION device show "$dev" 2>/dev/null || true)"
if [[ -n "$conn" && "$conn" != "woof-shim" ]]; then
    nmcli connection modify "$conn" 802-3-ethernet.wake-on-lan magic >/dev/null 2>&1 || true
fi
ethtool -s "$dev" wol g >/dev/null 2>&1 || true

# Podman-nätverket: skapa om det om nätverkskortet är ett annat än förra gången.
# Podman 5 sparar nätverkskortet i .NetworkInterface; äldre versioner i .Options.parent.
current_parent="$(podman network inspect woof-lan --format '{{.NetworkInterface}}' 2>/dev/null || true)"
if [[ -z "$current_parent" ]] && podman network exists woof-lan 2>/dev/null; then
    current_parent="$(podman network inspect woof-lan --format '{{index .Options "parent"}}' 2>/dev/null || true)"
fi
if [[ "$current_parent" != "$dev" ]]; then
    if [[ -n "$current_parent" ]]; then
        log "nätverkskortet har bytts ($current_parent -> $dev), skapar om woof-lan"
        podman network rm -f woof-lan >/dev/null 2>&1 || true
    fi
    podman network create -d macvlan -o parent="$dev" --ipam-driver dhcp woof-lan >/dev/null
fi

# Värdens eget macvlan-gränssnitt, så att värden når skrivborden.
if grep -qx woof-shim <<< "$(nmcli -t -f NAME connection show)"; then
    shim_parent="$(nmcli -g macvlan.parent connection show woof-shim 2>/dev/null || true)"
    if [[ "$shim_parent" != "$dev" ]]; then
        nmcli connection modify woof-shim macvlan.parent "$dev"
    fi
else
    nmcli connection add type macvlan con-name woof-shim ifname woof-shim \
        macvlan.parent "$dev" macvlan.mode bridge \
        ipv4.method auto ipv4.route-metric 50 ipv6.method auto ipv6.route-metric 50 \
        connection.autoconnect yes >/dev/null
fi
nmcli connection up woof-shim >/dev/null 2>&1 || log "VARNING: kunde inte aktivera woof-shim"

write_mode woof-lan
[[ -n "$wol_mac" ]] && echo "WOOF_WOL_MAC=$wol_mac" >> "$ENV_FILE"
