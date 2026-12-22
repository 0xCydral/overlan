#!/bin/sh
# Overlan for Linux desktops (systemd).
#
#   sudo sh overlan/overlan.sh install # from the extracted release tarball
#   sudo overlan-linux update          # install the latest public release
#   sudo overlan-linux uninstall [--purge]
#   overlan-linux status
#
# `install` copies the app and the background service to /usr/local, adds the
# systemd unit and a menu entry, and starts the service. The service keeps
# the network membership in /var/lib/overlan; `--purge` deletes it.

set -eu

PREFIX=/usr/local
BIN="$PREFIX/bin"
SELF="$BIN/overlan-linux"
DESKTOP="$PREFIX/share/applications/overlan.desktop"
ICON="$PREFIX/share/icons/hicolor/256x256/apps/overlan.png"
UNIT=/etc/systemd/system/overlan.service
DATA=/var/lib/overlan
RELEASES=https://github.com/Jchnc/overlan-releases/releases/latest/download
TARBALL=overlan-linux-x86_64.tar.gz
SELF_DIR=$(cd "$(dirname "$0")" && pwd)

die() { echo "error: $*" >&2; exit 1; }
need_root() { [ "$(id -u)" -eq 0 ] || die "run it with sudo"; }

check_system() {
    [ "$(uname -m)" = "x86_64" ] || die "only 64-bit x86 PCs are supported"
    [ -d /run/systemd/system ] || die "this system does not run systemd"
    [ -e /dev/net/tun ] || modprobe tun 2>/dev/null || true
    [ -e /dev/net/tun ] || die "the TUN driver is not available (/dev/net/tun)"
    command -v ip >/dev/null 2>&1 || die "the 'ip' command is missing (package iproute2)"
    mkdir -p "$BIN" 2>/dev/null || true
    if ! touch "$BIN/.overlan-write-test" 2>/dev/null; then
        die "$BIN is read-only (an immutable system?); make it writable first"
    fi
    rm -f "$BIN/.overlan-write-test"
}

cmd_install() {
    need_root
    for file in overlan overlan-service overlan.service overlan.desktop overlan.sh; do
        [ -f "$SELF_DIR/$file" ] || die "$file is missing: run this from the folder of the release files"
    done
    check_system

    if systemctl is-active --quiet overlan 2>/dev/null; then
        systemctl stop overlan
    fi
    install -m 0755 "$SELF_DIR/overlan" "$BIN/overlan"
    install -m 0755 "$SELF_DIR/overlan-service" "$BIN/overlan-service"
    if [ -f "$SELF_DIR/overlan-play" ]; then
        install -m 0755 "$SELF_DIR/overlan-play" "$BIN/overlan-play"
    fi
    install -m 0755 "$SELF_DIR/overlan.sh" "$SELF"
    install -m 0644 "$SELF_DIR/overlan.service" "$UNIT"
    install -D -m 0644 "$SELF_DIR/overlan.desktop" "$DESKTOP"
    if [ -f "$SELF_DIR/overlan.png" ]; then
        install -D -m 0644 "$SELF_DIR/overlan.png" "$ICON"
        if command -v gtk-update-icon-cache >/dev/null 2>&1; then
            gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
        fi
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true
    fi
    # Files copied from a download keep its SELinux label (Fedora, Bazzite).
    if command -v restorecon >/dev/null 2>&1; then
        restorecon "$BIN/overlan" "$BIN/overlan-service" "$BIN/overlan-play" "$SELF" "$UNIT" 2>/dev/null || true
    fi

    systemctl daemon-reload
    systemctl enable --now overlan >/dev/null 2>&1
    i=0
    while [ ! -S /run/overlan/service.sock ] && [ $i -lt 20 ]; do
        sleep 0.5
        i=$((i + 1))
    done
    systemctl is-active --quiet overlan || die "the service did not start; see: journalctl -u overlan"
    echo "Overlan $("$BIN/overlan-service" --version 2>/dev/null | sed 's/^[^0-9]*//') is installed."
    echo "Open it from the applications menu, or run: overlan"
}

cmd_update() {
    need_root
    command -v curl >/dev/null 2>&1 || die "curl is required"
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    curl -fsSL -o "$work/$TARBALL" "$RELEASES/$TARBALL"
    curl -fsSL -o "$work/$TARBALL.sha256" "$RELEASES/$TARBALL.sha256"
    (cd "$work" && sha256sum -c "$TARBALL.sha256" >/dev/null) || die "checksum mismatch: not installing"
    mkdir "$work/files"
    tar -xzf "$work/$TARBALL" -C "$work/files"
    [ -f "$work/files/overlan/overlan.sh" ] || die "the release does not contain the installer"
    sh "$work/files/overlan/overlan.sh" install
    echo "Close and reopen the Overlan app to use the new version."
}

# The service opens the overlay in ufw, once for every network it joined. A rule
# with a comment is not one of its own.
remove_ufw_rules() {
    command -v ufw >/dev/null 2>&1 || return 0
    ufw show added 2>/dev/null | grep -E '^ufw (allow|deny) in on Overlan from ' | grep -v ' comment ' |
        while read -r _ rule; do
            # shellcheck disable=SC2086 # one argument for each word
            ufw --force delete $rule >/dev/null </dev/null ||
                echo "firewall: could not delete this ufw rule: $rule" >&2
        done
}

cmd_uninstall() {
    need_root
    systemctl disable --now overlan 2>/dev/null || true
    remove_ufw_rules || true
    rm -f "$UNIT" "$DESKTOP" "$ICON" "$BIN/overlan" "$BIN/overlan-service" "$BIN/overlan-play"
    systemctl daemon-reload
    if [ "${1:-}" = "--purge" ]; then
        rm -rf "$DATA"
        echo "Overlan and its network data are removed."
    else
        echo "Overlan is removed; the network membership is kept in $DATA (installing again rejoins it)."
    fi
    rm -f "$SELF"
}

cmd_status() {
    systemctl --no-pager --lines=0 status overlan || true
    if [ -x "$BIN/overlan-service" ]; then
        "$BIN/overlan-service" ctl status
    fi
}

command=${1:-}
[ -n "$command" ] || { sed -n '2,11p' "$0"; exit 1; }
shift
case "$command" in
    install) cmd_install ;;
    update) cmd_update ;;
    uninstall) cmd_uninstall "$@" ;;
    status) cmd_status ;;
    *) die "unknown command: $command" ;;
esac
