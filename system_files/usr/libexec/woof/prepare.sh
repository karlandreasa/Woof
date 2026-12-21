#!/bin/bash
# Körs vid varje start, före Wolf. Anpassar Wolf till just den här datorns grafikkort,
# så att samma disk fungerar på olika datorer.
set -euo pipefail

ENV_FILE=/run/woof/wolf.env
DEVICES_FILE=/run/woof/wolf-devices.env
STATE=/var/lib/woof
mkdir -p /run/woof /run/wolf "$STATE/wolf"
chmod 1777 /run/woof

log() { echo "woof-prepare: $*"; }

# --- Komprimering: zstd på systemdisken om den är btrfs ------------------------
# Gäller hela filsystemet (alla undervolymer) och bara det som skrivs efter detta.
# ISO-installationen sätter det inte själv; installationsskriptet gör det redan via kärnan.
if [[ "$(findmnt -no FSTYPE /var 2>/dev/null)" == btrfs ]]; then
    opts="$(findmnt -no OPTIONS /var)"
    if [[ "$opts" == *compress* ]]; then
        log "systemdisken är redan komprimerad ($(grep -o 'compress[^,]*' <<<"$opts"))"
    elif mount -o remount,compress=zstd:1 /var; then
        log "slog på zstd-komprimering för systemdisken"
    else
        log "VARNING: kunde inte slå på zstd-komprimering"
    fi
fi

# --- Render node: Nvidia om det finns, annars första grafikkortet ------------
render_node=""
fallback=""
for n in /sys/class/drm/renderD*; do
    [[ -e "$n" ]] || continue
    drv="$(basename "$(readlink -f "$n/device/driver")")"
    dev="/dev/dri/$(basename "$n")"
    log "hittade $dev ($drv)"
    [[ -z "$fallback" ]] && fallback="$dev"
    if [[ "$drv" == "nvidia" && -z "$render_node" ]]; then
        render_node="$dev"
    fi
done
render_node="${render_node:-$fallback}"

{
    echo "# Genererad av woof-prepare $(date -Is)"
    [[ -n "$render_node" ]] && echo "WOLF_RENDER_NODE=$render_node"
} > "$ENV_FILE"

if [[ -z "$render_node" ]]; then
    log "VARNING: inget grafikkort hittades. Wolf kommer att använda mjukvarukodning."
fi

# --- Nvidia: drivrutinsvolymen måste matcha den laddade drivrutinen -----------
if [[ -r /sys/module/nvidia/version ]]; then
    ver="$(cat /sys/module/nvidia/version)"
    log "Nvidia-drivrutin $ver"

    # Se till att alla /dev/nvidia*-enheter finns (behövs innan Wolf startar).
    nvidia-smi -L >/dev/null 2>&1 || true
    nvidia-modprobe -u -c 0 >/dev/null 2>&1 || true

    if [[ "$(cat "$STATE/nvidia-driver-vol.version" 2>/dev/null)" == "$ver" ]] \
        && podman volume exists nvidia-driver-vol; then
        log "drivrutinsvolymen är aktuell"
    else
        log "bygger drivrutinsvolym för $ver (tar några minuter första gången)"
        podman volume rm -f nvidia-driver-vol >/dev/null 2>&1 || true
        podman build -t "localhost/woof/nvidia-driver:$ver" \
            -f /usr/share/woof/nvidia-driver.Dockerfile \
            --build-arg "NV_VERSION=$ver" /usr/share/woof
        cid="$(podman create --mount source=nvidia-driver-vol,destination=/usr/nvidia \
            "localhost/woof/nvidia-driver:$ver" sh)"
        # Med Podman fylls volymen först när containern startas.
        podman start --attach "$cid" >/dev/null || true
        podman rm -f "$cid" >/dev/null 2>&1 || true
        echo "$ver" > "$STATE/nvidia-driver-vol.version"
        log "drivrutinsvolymen klar"
    fi
    echo "NVIDIA_DRIVER_VOLUME_NAME=nvidia-driver-vol" >> "$ENV_FILE"
fi

# --- Enheter till Wolf-containern ---------------------------------------------
# Läses av wolf.service (EnvironmentFile, $WOOF_WOLF_DEVICES i podman run). Görs här och
# inte med AddDevice=-/dev/nvidia... i Quadlet-filen, eftersom Quadlet avgör det när
# tjänsten genereras, innan Nvidia-enheterna finns, och då tar bort dem.
devices=()
for d in /dev/nvidiactl /dev/nvidia[0-9]* /dev/nvidia-modeset /dev/nvidia-uvm \
    /dev/nvidia-uvm-tools /dev/nvidia-caps/nvidia-cap*; do
    [[ -c "$d" ]] && devices+=("--device" "$d")
done
echo "WOOF_WOLF_DEVICES=\"${devices[*]}\"" > "$DEVICES_FILE"
if [[ ${#devices[@]} -gt 0 ]]; then
    log "enheter till Wolf: ${devices[*]}"
fi

# Tangentbordslayout för skrivbord som körs direkt på Wolfs compositor (t.ex. XFCE).
/usr/bin/woof-seatd wolf-env >> "$ENV_FILE" 2>/dev/null || echo "XKB_DEFAULT_LAYOUT=se" >> "$ENV_FILE"

log "klar: $(tr '\n' ' ' < "$ENV_FILE")"
