#!/bin/bash
set -e

source /opt/gow/bash-lib/utils.sh

function launcher() {
  export XDG_DATA_DIRS=/var/lib/flatpak/exports/share:$HOME/.local/share/flatpak/exports/share:/usr/local/share/:/usr/share/
  flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo || true
  xdg-user-dirs-update || true

  sudo /opt/gow/startdbus

  export DESKTOP_SESSION=plasma XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland KDE_SESSION_VERSION=6 KDE_FULL_SESSION=true
  # Wolfs miljö pekar program på X11. Här är KWin värd för både Wayland- och X11-program.
  unset DISPLAY GDK_BACKEND QT_QPA_PLATFORM GTK_THEME
  # KWin kan inte skapa sin egen socket bredvid Wolfs, så KDE får en egen mapp. Ljudet ligger kvar.
  export PIPEWIRE_RUNTIME_DIR="$XDG_RUNTIME_DIR" WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
  export XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR/kde"
  mkdir -p -m 700 "$XDG_RUNTIME_DIR"
  gow_log "[woof] startar KDE i Wolfs Wayland ($WAYLAND_DISPLAY)"
  exec dbus-run-session -- startplasma-wayland
}
