#!/bin/bash
# Lägger till språkstöd i en Fedora-baserad Games on Whales-avbildning.
# Fedoras containeravbildningar tar bort översättningar för att spara plats
# (%_install_langs), så paketen installeras om med översättningarna kvar.
# Argument: extra paket att installera.
set -euxo pipefail

LANGS="sv_SE:sv:en_US:en_GB:en:nb_NO:nb:da_DK:da:fi_FI:fi:de_DE:de"

rm -f /etc/rpm/macros.image-language-conf
echo "%_install_langs ${LANGS}" > /etc/rpm/macros.woof-languages
sed -i '/^tsflags=nodocs/d' /etc/dnf/dnf.conf || true

dnf install -y \
    glibc-langpack-sv glibc-langpack-en glibc-langpack-nb glibc-langpack-da \
    glibc-langpack-fi glibc-langpack-de \
    "$@"

# Installera om det som syns i gränssnittet, så att översättningarna kommer med.
mapfile -t pkgs < <(rpm -qa --qf '%{NAME}\n' | grep -E \
    '^(xfce|xfwm|xfdesktop|xfconf|libxfce|garcon|exo|thunar|Thunar|tumbler|mousepad|ristretto|gtk3|gtk4|glib2|gtk2|desktop-file-utils|flatpak|xdg-desktop-portal|NetworkManager|pavucontrol|xarchiver|catfish|parole)' \
    | sort -u)
if [[ ${#pkgs[@]} -gt 0 ]]; then
    dnf reinstall -y "${pkgs[@]}" || echo "VARNING: alla paket kunde inte installeras om"
fi
dnf clean all
