#!/usr/bin/env bash
# Installerar Woof-avbildningen på en extern disk med `bootc install to-disk`.
# Fungerar från valfri Linux-dator (Bazzite, Fedora, Ubuntu, Arch ...) med Podman.
# Disken formateras med btrfs (komprimering + dedup av identiska data).
#
# Skriptet visar vilken disk systemet är startat från och vilka diskar som finns,
# låter dig välja, och vägrar skriva till systemdisken eller till monterade diskar.
#
# Användning:
#   sudo ./install-to-ssd.sh            # meny: välj disk i en lista
#   sudo ./install-to-ssd.sh /dev/sdX   # hoppa över menyn (samma kontroller görs)
#
# Miljövariabler:
#   IMAGE=ghcr.io/...:tag   avbildningen som ska installeras
#   ALLOW_NON_USB=1         tillåt även diskar som inte är anslutna via USB

set -euo pipefail

IMAGE="${IMAGE:-ghcr.io/karlandreasa/woof:latest}"

die() { echo "FEL: $*" >&2; exit 1; }

[[ $EUID -eq 0 ]] || die "Kör skriptet med sudo."

# --- Förutsättningar ---------------------------------------------------------

for cmd in lsblk findmnt swapon readlink; do
  command -v "$cmd" >/dev/null || die "Kommandot '$cmd' saknas (ingår normalt i util-linux)."
done

if ! command -v podman >/dev/null; then
  # bootc kopierar sig själv från Podmans lagring, så Docker räcker inte.
  hint="installera Podman med systemets pakethanterare"
  if   command -v dnf     >/dev/null; then hint="sudo dnf install podman"
  elif command -v apt-get >/dev/null; then hint="sudo apt-get install podman"
  elif command -v pacman  >/dev/null; then hint="sudo pacman -S podman"
  elif command -v zypper  >/dev/null; then hint="sudo zypper install podman"
  elif [[ -e /run/ostree-booted ]];   then hint="Podman borde redan finnas på ett ostree/bootc-system"
  fi
  die "Podman saknas. Docker fungerar inte för bootc-installationen. Åtgärd: $hint"
fi

# Äldre util-linux (före 2.37) har bara MOUNTPOINT, inte MOUNTPOINTS.
if lsblk -o MOUNTPOINTS >/dev/null 2>&1; then MP_COL=MOUNTPOINTS; else MP_COL=MOUNTPOINT; fi

# --- Ta reda på vilka diskar det körande systemet använder ------------------

# Den fysiska disk som en källa (partition, LUKS, LVM, btrfs-subvolym ...) ligger på.
top_disk() {
  local src="${1%%\[*}"   # /dev/nvme0n1p3[/root] -> /dev/nvme0n1p3
  [[ "$src" == /dev/* && -b "$src" ]] || return 0
  lsblk -nrpso NAME,TYPE "$src" | awk '$2=="disk"{print $1}'
}

SYSTEM_DISKS=()
# /sysroot finns på ostree/bootc-system (Bazzite, Silverblue), övriga på vanliga distar.
for m in / /sysroot /boot /boot/efi /efi /var /var/home /home /usr; do
  src="$(findmnt -no SOURCE "$m" 2>/dev/null || true)"
  [[ -n "$src" ]] && mapfile -t -O "${#SYSTEM_DISKS[@]}" SYSTEM_DISKS < <(top_disk "$src")
done
while read -r sw; do
  [[ -n "$sw" ]] && mapfile -t -O "${#SYSTEM_DISKS[@]}" SYSTEM_DISKS < <(top_disk "$sw")
done < <(swapon --show=NAME --noheadings 2>/dev/null || true)

is_system_disk() {
  local d
  for d in "${SYSTEM_DISKS[@]}"; do
    [[ "$(readlink -f "$d")" == "$1" ]] && return 0
  done
  return 1
}

# Skriver ut varför en disk inte får väljas, eller ingenting om den går bra.
why_blocked() {
  local dev="$1" tran
  if is_system_disk "$dev"; then echo "STARTAD HÄRIFRÅN"; return; fi
  if [[ -n "$(lsblk -nrpo "NAME,$MP_COL" "$dev" | awk 'NF>1')" ]]; then echo "monterad"; return; fi
  tran="$(lsblk -dno TRAN "$dev" | tr -d ' ')"
  if [[ "$tran" != "usb" && "${ALLOW_NON_USB:-0}" != "1" ]]; then echo "inte USB"; return; fi
}

# --- Välj disk ---------------------------------------------------------------

if [[ $# -ge 1 ]]; then
  DEV="$(readlink -f "$1")"
  [[ -b "$DEV" ]] || die "$1 är ingen blockenhet."
  [[ "$(lsblk -dno TYPE "$DEV")" == "disk" ]] || die "$DEV är inte en hel disk. Ange t.ex. /dev/sda, inte /dev/sda1."
else
  mapfile -t ALL_DISKS < <(lsblk -dnpo NAME,TYPE | awk '$2=="disk" && $1 !~ /\/dev\/(zram|loop)/{print $1}')
  [[ ${#ALL_DISKS[@]} -gt 0 ]] || die "Hittade inga diskar."

  echo "Systemet är startat från: ${SYSTEM_DISKS[*]:-okänt (live-system?)}"
  echo
  printf '%-4s %-14s %8s  %-6s %-28s %s\n' "Nr" "Disk" "Storlek" "Anslutn" "Modell" "Status"
  CHOICES=()
  for dev in "${ALL_DISKS[@]}"; do
    size="$(lsblk -dno SIZE "$dev" | tr -d ' ')"
    tran="$(lsblk -dno TRAN "$dev" | tr -d ' ')"
    model="$(lsblk -dno MODEL "$dev" | sed 's/ *$//')"
    reason="$(why_blocked "$dev")"
    if [[ -z "$reason" ]]; then
      CHOICES+=("$dev")
      nr="${#CHOICES[@]}"
      status="kan väljas"
    else
      nr="-"
      status="$reason"
    fi
    printf '%-4s %-14s %8s  %-6s %-28.28s %s\n' "$nr" "$dev" "$size" "${tran:--}" "${model:--}" "$status"
  done
  echo

  if [[ ${#CHOICES[@]} -eq 0 ]]; then
    echo "Ingen disk kan väljas. Är SSD:n inkopplad och avmonterad?"
    echo "(Avmontera i filhanteraren eller med 'sudo umount /dev/sdX1'.)"
    exit 1
  fi

  read -r -p "Välj nummer (1-${#CHOICES[@]}), eller Enter för att avbryta: " pick
  [[ -n "$pick" ]] || { echo "Avbrutet."; exit 0; }
  [[ "$pick" =~ ^[0-9]+$ ]] && (( pick >= 1 && pick <= ${#CHOICES[@]} )) || die "Ogiltigt val."
  DEV="${CHOICES[$((pick - 1))]}"
fi

# --- Kontrollera valet igen (gäller även när disken angavs som argument) ----

reason="$(why_blocked "$DEV")"
case "$reason" in
  "")                 ;;
  "STARTAD HÄRIFRÅN") die "$DEV är disken som systemet körs från. Avbryter." ;;
  "monterad")         die "Något på $DEV är monterat. Avmontera först." ;;
  "inte USB")         die "$DEV är inte ansluten via USB. Sätt ALLOW_NON_USB=1 om det verkligen är rätt disk." ;;
esac

# Stabilt namn, så att disken inte kan byta namn mellan kontroll och installation.
BYID="$(find /dev/disk/by-id/ -lname "*/$(basename "$DEV")" ! -name '*-part*' 2>/dev/null | sort | head -n1)"
TARGET="${BYID:-$DEV}"
SERIAL="$(lsblk -dno SERIAL "$DEV" | tr -d ' ')"

echo
echo "Disken som kommer att RADERAS:"
lsblk -o NAME,SIZE,MODEL,SERIAL,TRAN,FSTYPE,LABEL "$DEV"
echo
echo "  Enhet:        $DEV"
echo "  Stabilt namn: $TARGET"
echo "  Avbildning:   $IMAGE"
echo

if [[ -n "$SERIAL" ]]; then
  read -r -p "Skriv diskens serienummer ($SERIAL) för att fortsätta: " answer
  [[ "$answer" == "$SERIAL" ]] || die "Fel serienummer. Avbryter, inget har ändrats."
else
  want="RADERA $(basename "$DEV")"
  read -r -p "Disken saknar serienummer. Skriv '$want' för att fortsätta: " answer
  [[ "$answer" == "$want" ]] || die "Fel svar. Avbryter, inget har ändrats."
fi

# label-flaggan behövs på SELinux-system (Fedora/Bazzite) och ignoreras annars.
podman run --rm --privileged --pid=host \
  -v /dev:/dev -v /var/lib/containers:/var/lib/containers \
  --security-opt label=type:unconfined_t \
  "$IMAGE" \
  bootc install to-disk --wipe --filesystem btrfs --karg rootflags=compress=zstd:1 "$TARGET"

echo
echo "Klart. Starta datorn från SSD:n via startmenyn (ofta F12, F8 eller Esc)."
