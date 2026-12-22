#!/bin/bash
export GDK_BACKEND=wayland GSK_RENDERER=cairo
exec dbus-run-session -- python3 -I /run/woof-login/woof-login.py
