#!/bin/bash
# Podman döljer delar av /proc och skrivskyddar /proc/sys. Flatpaks sandlåda (bwrap) får då inte
# montera ett eget /proc och kan inte begränsa sina namnrymder. Det räcker att ett helt /proc
# finns någonstans i containern (bara root når det) och att /proc/sys/user går att skriva.
mkdir -p -m 700 /run/woof-proc
mount -t proc proc /run/woof-proc && mount --bind /run/woof-proc/sys/user /proc/sys/user \
    || echo "[woof] Flatpak-program kan inte startas: /proc kunde inte förberedas"
