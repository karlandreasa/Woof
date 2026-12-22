#!/bin/bash
# Körs en gång när avbildningen byggs (se Containerfile).
set -ouex pipefail

# Våra filer till /
cp -avf "/ctx/system_files"/. /

### Paket
dnf5 install -y \
    sway \
    foot \
    jq \
    pulseaudio-utils \
    kbd \
    bees \
    btrfs-progs \
    ethtool \
    qemu-guest-agent \
    gstreamer1 \
    gstreamer1-plugins-base \
    gstreamer1-plugins-good \
    gstreamer1-plugins-bad-free

### Wolf: udev-regler för virtuella handkontroller/mus/tangentbord, och
### Dockerfile för Nvidias drivrutinsvolym (byggs på datorn vid första start).
curl -fsSL https://raw.githubusercontent.com/games-on-whales/wolf/stable/85-wolf.rules \
    -o /usr/lib/udev/rules.d/85-wolf.rules
mkdir -p /usr/share/woof
curl -fsSL https://raw.githubusercontent.com/games-on-whales/gow/master/images/nvidia-driver/Dockerfile \
    -o /usr/share/woof/nvidia-driver.Dockerfile
# Fullständigt namn, så att Podman inte frågar vilket register som avses.
sed -i 's|^FROM ubuntu:|FROM docker.io/library/ubuntu:|' /usr/share/woof/nvidia-driver.Dockerfile

### Ingen GNOME-inloggning: woof-sway loggar in värdanvändaren direkt i Sway på tty1.
systemctl disable gdm.service || true
rm -f /etc/systemd/system/display-manager.service
systemctl enable woof-sway.service
systemctl set-default graphical.target

### Värdnamn: "woof" om inget annat valts (hostnamectl set-hostname går före).
sed -i 's/^DEFAULT_HOSTNAME=.*/DEFAULT_HOSTNAME="woof"/' /usr/lib/os-release
grep -q '^DEFAULT_HOSTNAME="woof"' /usr/lib/os-release

### Tjänster
systemctl enable podman.socket
systemctl enable woof-prepare.service
systemctl enable woof-seatd.service
systemctl enable woof-network.service
systemctl enable netavark-dhcp-proxy.socket || true
systemctl enable qemu-guest-agent.service || true
# Wolf-tjänsten genereras av Quadlet från /etc/containers/systemd/wolf.container
# och startas via [Install] i den filen.

### Uppdateringar sköts av Woof (nattligt, bara när ingen använder datorn),
### så basavbildningens egna automatiska uppdateringar stängs av.
for t in uupd.timer rpm-ostreed-automatic.timer bootc-fetch-apply-updates.timer \
         podman-auto-update.timer flatpak-system-update.timer; do
    systemctl disable "$t" 2>/dev/null || true
done

### Brandvägg: Moonlight-portarna
firewall-offline-cmd --add-service=woof

### Nvidia (open-drivrutinen) från Universal Blue
IMAGE_NAME=silverblue /tmp/akmods-rpms/ublue-os/nvidia-install.sh

KERNEL_VERSION="$(rpm -q --queryformat='%{VERSION}-%{RELEASE}.%{ARCH}' kernel-core)"
export DRACUT_NO_XATTR=1
dracut --no-hostonly --kver "$KERNEL_VERSION" --reproducible --add ostree \
    -f "/usr/lib/modules/$KERNEL_VERSION/initramfs.img"
chmod 0600 "/usr/lib/modules/$KERNEL_VERSION/initramfs.img"
