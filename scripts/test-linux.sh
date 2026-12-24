#!/usr/bin/env bash
# Run the tests of what runs on Linux, those that need a session's message bus
# too: on a bus of their own and in folders of their own, so that the desktop
# you are at sees nothing of them.
#
#   scripts/test-linux.sh             over a made-up KWin, GNOME and Hyprland;
#                                     any Linux will do
#   scripts/test-linux.sh --kwin      and over the KWin that is installed, run
#                                     beside your desktop, without a screen
#   scripts/test-linux.sh --gnome     the same over the GNOME Shell
#   scripts/test-linux.sh --hyprland  the same over Hyprland
#
# Needs dbus-run-session. For --kwin also KWin 6.5.4 or later, the first to have
# virtual displays without a screen; for --gnome also GNOME 50 or later; and a
# session with PipeWire for either. For --hyprland also Hyprland 0.53 or later,
# and that KWin, as Hyprland needs a screen or a window.

set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# Whether version $2 is $1 or later.
since() {
    [ "$(printf '%s\n' "$1" "$2" | sort -V | head -n 1)" = "$1" ]
}

needs_kwin() {
    local version
    version="$(kwin_wayland --version | tr -cd '0-9.')"
    if ! since 6.5.4 "$version"; then
        echo "KWin $version has no virtual displays without a screen; 6.5.4 has" >&2
        exit 1
    fi
}

case "${1:-}" in
"") ;;
--kwin) needs_kwin ;;
--hyprland)
    needs_kwin
    version="$(Hyprland --version | awk 'NR == 1 { print $2 }')"
    if ! since 0.53 "$version"; then
        echo "Hyprland $version is older than vdd knows; 0.53 is not" >&2
        exit 1
    fi
    ;;
--gnome)
    version="$(gnome-shell --version | tr -cd '0-9.')"
    if ! since 50 "$version"; then
        echo "GNOME $version makes no virtual displays for vdd; 50 does" >&2
        exit 1
    fi
    ;;
*)
    echo "usage: scripts/test-linux.sh [--kwin | --gnome | --hyprland]" >&2
    exit 2
    ;;
esac

# Short, as the path of a socket is to have 107 letters at most, and Hyprland puts
# its own below a name of 62.
own="$(mktemp -d /tmp/vdd.XXXX)"
trap 'rm -rf "$own"' EXIT

# A bus that starts nothing by itself: no portal or other service of a desktop.
cat > "$own/bus.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=$own</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF

# Built outside: Cargo's own folders are the usual ones.
cargo test --locked -p vdd-core -p vdd-session -p vdd-kwin -p vdd-mutter -p vdd-hyprland -p vdd-pipewire -p vdd-desktop -p vdd -p parsec-display

# Run a command in a session of its own, whose folders are below $own/NAME.
session() {
    local at="$own/$1"
    shift
    mkdir -p "$at"/{run,config,data,state,cache}
    chmod 700 "$at/run"
    env -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS \
        CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
        XDG_RUNTIME_DIR="$at/run" XDG_CONFIG_HOME="$at/config" \
        XDG_DATA_HOME="$at/data" XDG_STATE_HOME="$at/state" XDG_CACHE_HOME="$at/cache" \
        VDD_TEST_SESSION=1 dbus-run-session --config-file="$own/bus.conf" -- "$@"
}

session fake cargo test --locked -p vdd-session -p vdd-desktop --lib -- --ignored --test-threads=1
[ -n "${1:-}" ] || exit 0

if [ "$1" = --hyprland ]; then
    # It takes its window for a monitor, and is to ask for no other screen.
    export LIBSEAT_BACKEND=seatd HYPRLAND_NO_SD_VARS=1 HYPRLAND_NO_CRASHREPORTER=1
    # shellcheck disable=SC2016
    session hypr bash -c '
        kwin_wayland --virtual --no-lockscreen --no-global-shortcuts --no-kactivities \
            --socket outer > "$XDG_RUNTIME_DIR/kwin.log" 2>&1 &
        kwin=$!
        trap "kill $kwin; wait $kwin" EXIT
        for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/outer" ] && break; sleep 0.1; done
        WAYLAND_DISPLAY=outer Hyprland > "$XDG_RUNTIME_DIR/hyprland.log" 2>&1 &
        hyprland=$!
        trap "kill -9 $hyprland; wait $hyprland 2> /dev/null; kill $kwin; wait $kwin" EXIT
        for _ in $(seq 100); do
            hyprctl -i 0 monitors 2> /dev/null | grep -q WAYLAND && break
            sleep 0.1
        done
        HYPRLAND_INSTANCE_SIGNATURE="$(basename "$XDG_RUNTIME_DIR"/hypr/*/)"
        export HYPRLAND_INSTANCE_SIGNATURE
        cargo test --locked -p vdd-hyprland --test hyprland -- --ignored --nocapture
    '
    exit 0
fi

name="${1#--}"
mkdir -p "$own/$name/run"
ln -s "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/pipewire-0" "$own/$name/run/pipewire-0"

if [ "$name" = kwin ]; then
    # Up to Plasma 6.7 these stand in for the .desktop file KWin wants.
    export KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 KWIN_SCREENSHOT_NO_PERMISSION_CHECKS=1
    # shellcheck disable=SC2016
    session kwin bash -c '
        kwin_wayland --virtual --no-lockscreen --no-global-shortcuts --no-kactivities \
            --socket wayland-0 > "$XDG_RUNTIME_DIR/kwin.log" 2>&1 &
        kwin=$!
        # It still writes some files as it ends.
        trap "kill $kwin; wait $kwin" EXIT
        for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/wayland-0" ] && break; sleep 0.1; done
        cargo test --locked -p vdd-kwin --test kwin -- --ignored
    '
else
    # Its settings are nobody's, and end with it.
    export GSETTINGS_BACKEND=memory
    # shellcheck disable=SC2016
    session gnome bash -c '
        gnome-shell --headless --wayland --no-x11 --wayland-display wayland-0 \
            --virtual-monitor 2560x1440 > "$XDG_RUNTIME_DIR/shell.log" 2>&1 &
        shell=$!
        trap "kill $shell; wait $shell" EXIT
        # The last of its names to be there.
        for _ in $(seq 100); do
            gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell \
                --method org.freedesktop.DBus.Properties.Get org.gnome.Shell ShellVersion \
                > /dev/null 2>&1 && break
            sleep 0.1
        done
        cargo test --locked -p vdd-mutter --test mutter -- --ignored
    '
fi
