#!/bin/sh
# Overlan server management for a Linux VPS (systemd).
#
#   overlan-server.sh install --name NAME [--port 443] [--ip PUBLIC_IP] [--restore state.json]
#                                         [--announced]
#                                         (run it again without --name to update the binary)
#   overlan-server.sh status                # also tells how many diagnostic reports are kept
#   overlan-server.sh owner-code            # new owner code (only before the owner joined)
#   overlan-server.sh set-address [--ip IP] [--port P [--announced]]
#   overlan-server.sh backup FILE           # copy of the network state (keep it secret)
#   overlan-server.sh update                # install the latest public release
#   overlan-server.sh uninstall [--purge]
#
# Extra flags of `overlan-server run` (diagnostic report limits, see
# docs/OPERATIONS.md) go on one `OVERLAN_ARGS=` line in /etc/default/overlan-server;
# updates keep it.
#
# Run as root, from the directory that contains the `overlan-server` binary
# (for `install`). Commands that change the stored state stop the server
# briefly: the running server owns the state and would overwrite edits.

set -eu

BIN=/usr/local/bin/overlan-server
USER_NAME=overlan-server
DATA=/var/lib/overlan-server
STATE="$DATA/state.json"
# Not in DATA: root prepares it, and must not follow what the server's user
# could have put there.
RESTORING="$DATA.restore"
DEFAULTS=/etc/default/overlan-server
UNIT=/etc/systemd/system/overlan-server.service
SELF_DIR=$(cd "$(dirname "$0")" && pwd)

die() { echo "error: $*" >&2; exit 1; }
need_root() { [ "$(id -u)" -eq 0 ] || die "run as root"; }
as_user() { runuser -u "$USER_NAME" -- "$@"; }

detect_ip() {
    ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1
}

is_private() {
    case "$1" in
        10.*|192.168.*|172.1[6-9].*|172.2[0-9].*|172.3[0-1].*|100.6[4-9].*|100.[7-9][0-9].*|100.1[01][0-9].*|100.12[0-7].*) return 0 ;;
        *) return 1 ;;
    esac
}

current_port() {
    if [ -f "$DEFAULTS" ]; then
        sed -n 's/^OVERLAN_LISTEN=.*:\([0-9]*\)$/\1/p' "$DEFAULTS"
    fi
}

# Writes the unit's settings file: the port, and the extra flags of
# `overlan-server run` (`OVERLAN_ARGS`, e.g. `--report-quota-mib 50`) that
# the operator put there, which an update must not lose.
write_defaults() {
    args=$(sed -n 's/^OVERLAN_ARGS=//p' "$DEFAULTS" 2>/dev/null || true)
    {
        printf 'OVERLAN_LISTEN=0.0.0.0:%s\n' "$1"
        [ -z "$args" ] || printf 'OVERLAN_ARGS=%s\n' "$args"
    } > "$DEFAULTS.new" && mv -f "$DEFAULTS.new" "$DEFAULTS"
}

# ufw keeps one rule for a port: adding one again would put our comment on a
# rule of the administrator's, which uninstalling would then delete.
allow_port() {
    ufw show added 2>/dev/null | grep -Eq "^ufw allow $1( |\$)" ||
        ufw allow "$1" comment "$2" >/dev/null
}

# The main port (UDP and TCP), plus the next port up on UDP: the NAT check
# probe, which tells clients behind strict NATs how to reach each other.
open_firewall() {
    probe=$(($1 + 1))
    if command -v ufw >/dev/null 2>&1 && ufw status | grep -q "Status: active"; then
        allow_port "$1/udp" "Overlan"
        allow_port "$1/tcp" "Overlan"
        allow_port "$probe/udp" "Overlan NAT check"
        echo "firewall: opened $1/udp, $1/tcp and $probe/udp in ufw"
    else
        echo "firewall: ufw is not active; make sure UDP and TCP port $1 and UDP port $probe are reachable (also in the provider's panel)"
    fi
}

# Members only try the address they know, and the notice of a new one reaches
# them through this server: moving the port before that leaves them all out.
check_port_change() {
    old_port=$(current_port)
    if [ "$ANNOUNCED" -eq 1 ] || [ -z "$old_port" ] || [ "$old_port" = "$PORT" ]; then
        return 0
    fi
    members=$(as_user "$BIN" status --data-dir "$DATA" | sed -n 's/.*"members": *\([0-9]*\).*/\1/p')
    [ "$members" != 0 ] || return 0
    die "members still connect to port $old_port and would lose the server. First announce the address with port $PORT from the owner's app (Owner tools, Server address), then run this again with --announced"
}

parse_address_args() {
    PORT=""
    IP=""
    ANNOUNCED=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --port) PORT=$2; shift 2 ;;
            --ip) IP=$2; shift 2 ;;
            --announced) ANNOUNCED=1; shift ;;
            *) die "unknown option: $1" ;;
        esac
    done
}

# Runs when `install` ends, however it ends. When it failed after stopping the
# server, the old files (kept as `.old`) and the old server come back.
finish_install() {
    rc=$?
    set +e
    trap - EXIT HUP INT TERM
    if [ "$STAGE" = swap ] && [ -f "$BIN.old" ]; then
        systemctl stop overlan-server
        for file in "$BIN" "$DEFAULTS" "$UNIT"; do
            [ ! -f "$file.old" ] || mv -f "$file.old" "$file"
        done
        [ "$STATE_REPLACED" -eq 0 ] || mv -f "$STATE.old" "$STATE"
        systemctl daemon-reload
        if [ "$WAS_ACTIVE" -eq 0 ] || systemctl start overlan-server; then
            echo "the previous server was put back" >&2
        else
            echo "the previous server's files were put back, but it did not start; see: journalctl -u overlan-server" >&2
        fi
    fi
    rm -rf "$BIN.new" "$BIN.old" "$DEFAULTS.old" "$UNIT.old" "$RESTORING"
    exit "$rc"
}

cmd_install() {
    need_root
    NAME=""
    PORT=""
    IP=""
    RESTORE=""
    ANNOUNCED=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --name) NAME=$2; shift 2 ;;
            --port) PORT=$2; shift 2 ;;
            --ip) IP=$2; shift 2 ;;
            --restore) RESTORE=$2; shift 2 ;;
            --announced) ANNOUNCED=1; shift ;;
            *) die "unknown option: $1" ;;
        esac
    done
    [ -x "$SELF_DIR/overlan-server" ] || die "put the overlan-server binary next to this script"
    # An update keeps the current port unless another one is given.
    [ -n "$PORT" ] || PORT=$(current_port)
    [ -n "$PORT" ] || PORT=443
    if [ -z "$RESTORE" ] && [ ! -f "$STATE" ] && [ -z "$NAME" ]; then
        die "--name is required for a new network"
    fi
    # The address only goes into a new or restored network's invites; an
    # update keeps the stored one (set-address changes it). Cloud VMs behind
    # 1:1 NAT (Oracle, AWS) only see their private address.
    if [ -n "$RESTORE" ] || [ ! -f "$STATE" ]; then
        [ -n "$IP" ] || IP=$(detect_ip)
        [ -n "$IP" ] || die "could not detect the public IP; pass --ip"
        if is_private "$IP"; then
            echo "warning: $IP is a private address; pass --ip with the public IP if the VPS is behind NAT" >&2
        fi
    fi

    [ -z "$RESTORE" ] || [ -f "$RESTORE" ] || die "no such file: $RESTORE"
    if [ -z "$RESTORE" ] && [ -f "$STATE" ]; then
        check_port_change
    fi

    # Everything that can be prepared or checked happens while the old server
    # still runs; after the stop, files only change places.
    STAGE=prepare
    WAS_ACTIVE=0
    STATE_REPLACED=0
    trap finish_install EXIT
    trap 'exit 1' HUP INT TERM
    rm -f "$BIN.old" "$DEFAULTS.old" "$UNIT.old"
    install -m 0755 "$SELF_DIR/overlan-server" "$BIN.new"
    "$BIN.new" --version >/dev/null || die "this overlan-server binary does not run on this machine"
    id "$USER_NAME" >/dev/null 2>&1 || useradd --system --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "$USER_NAME"
    install -d -o "$USER_NAME" -g "$USER_NAME" -m 0700 "$DATA"
    if [ -n "$RESTORE" ]; then
        install -d -o "$USER_NAME" -g "$USER_NAME" -m 0700 "$RESTORING"
        install -o "$USER_NAME" -g "$USER_NAME" -m 0600 "$RESTORE" "$RESTORING/state.json"
        as_user "$BIN.new" set-endpoints --data-dir "$RESTORING" --endpoint "$IP:$PORT" >/dev/null ||
            die "cannot restore $RESTORE"
    fi
    for file in "$BIN" "$DEFAULTS" "$UNIT"; do
        [ ! -f "$file" ] || cp -p "$file" "$file.old"
    done

    if systemctl is-active --quiet overlan-server 2>/dev/null; then
        WAS_ACTIVE=1
    fi
    STAGE=swap
    [ "$WAS_ACTIVE" -eq 0 ] || systemctl stop overlan-server
    mv -f "$BIN.new" "$BIN"
    write_defaults "$PORT"
    install -m 0644 "$SELF_DIR/overlan-server.service" "$UNIT"

    if [ -n "$RESTORE" ]; then
        if [ -f "$STATE" ]; then
            mv -f "$STATE" "$STATE.old"
            STATE_REPLACED=1
            echo "the network it replaces is kept in $STATE.old"
        fi
        mv -f "$RESTORING/state.json" "$STATE"
        echo "restored the network; new invites point to $IP:$PORT"
    elif [ -f "$STATE" ]; then
        echo "a network already exists; keeping it (binary and service updated)"
    else
        as_user "$BIN" init --data-dir "$DATA" --name "$NAME" --endpoint "$IP:$PORT" > "$DATA/init.json"
        chmod 0600 "$DATA/init.json"
    fi

    systemctl daemon-reload
    systemctl enable --now overlan-server >/dev/null
    # A firewall that refuses is no reason to go back to the old server.
    open_firewall "$PORT" || echo "warning: could not open port $PORT in the firewall" >&2
    sleep 1
    systemctl is-active --quiet overlan-server || die "the server did not start; see: journalctl -u overlan-server"
    STAGE=done

    if [ -f "$DATA/init.json" ]; then
        echo
        echo "Owner code (paste it in the Overlan app, \"I'm creating this network\"):"
        sed -n 's/.*"bootstrap_code": *"\([^"]*\)".*/\1/p' "$DATA/init.json"
        rm -f "$DATA/init.json"
    fi
}

cmd_status() {
    need_root
    systemctl --no-pager --lines=0 status overlan-server || true
    as_user "$BIN" status --data-dir "$DATA"
    reports_dir="$DATA/reports"
    if [ -d "$reports_dir" ]; then
        echo "reports: $(find "$reports_dir" -name '*.json.gz' | wc -l) kept, $(du -sh "$reports_dir" | cut -f1) in $reports_dir"
    fi
}

# Runs a command with the server stopped. The server comes back whether or not
# the command worked; the command's failure is the result.
with_server_stopped() {
    was_active=0
    if systemctl is-active --quiet overlan-server; then
        was_active=1
        systemctl stop overlan-server
    fi
    rc=0
    "$@" || rc=$?
    if [ "$was_active" -eq 1 ]; then
        systemctl start overlan-server || die "the server did not start; see: journalctl -u overlan-server"
    fi
    return "$rc"
}

cmd_owner_code() {
    need_root
    # Not piped straight into sed: that would hide a refusal.
    answer=$(with_server_stopped as_user "$BIN" bootstrap --data-dir "$DATA")
    printf '%s\n' "$answer" | sed -n 's/.*"bootstrap_code": *"\([^"]*\)".*/\1/p'
}

# The settings change only once the server accepted the address.
apply_address() {
    as_user "$BIN" set-endpoints --data-dir "$DATA" --endpoint "$IP:$PORT" && write_defaults "$PORT"
}

cmd_set_address() {
    need_root
    parse_address_args "$@"
    [ -n "$PORT" ] || PORT=$(current_port)
    [ -n "$PORT" ] || PORT=443
    if [ -z "$IP" ]; then
        IP=$(detect_ip)
        [ -n "$IP" ] || die "could not detect the public IP; pass --ip"
        # Invites with a private address would reach no one outside the VPS.
        if is_private "$IP"; then
            die "this VPS only sees its private address $IP; pass --ip with the public IP"
        fi
    fi
    check_port_change
    with_server_stopped apply_address
    open_firewall "$PORT"
}

# The latest server release, published with every Overlan release.
RELEASES=https://github.com/Jchnc/overlan-releases/releases/latest/download

# The release built for this machine: installing another architecture's
# binary would leave the server unable to start.
release_tarball() {
    case "$(uname -m)" in
        x86_64|amd64) echo overlan-server-linux-x86_64.tar.gz ;;
        aarch64|arm64) echo overlan-server-linux-aarch64.tar.gz ;;
        *) die "no server release for $(uname -m); build overlan-server from source" ;;
    esac
}

cmd_update() {
    need_root
    command -v curl >/dev/null 2>&1 || die "curl is required"
    TARBALL=$(release_tarball)
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    curl -fsSL -o "$work/$TARBALL" "$RELEASES/$TARBALL"
    curl -fsSL -o "$work/$TARBALL.sha256" "$RELEASES/$TARBALL.sha256"
    (cd "$work" && sha256sum -c "$TARBALL.sha256" >/dev/null) || die "checksum mismatch: not installing"
    tar -xzf "$work/$TARBALL" -C "$work"
    found=$(find "$work" -name overlan-server.sh -not -path "$work/$TARBALL*" | head -n 1)
    [ -n "$found" ] || die "the release does not contain the installer"
    # Run the new installer from the new files (it keeps the network and port).
    sh "$found" install
    # Keep this copy of the release files current for the next run.
    cp "$(dirname "$found")"/overlan-server "$(dirname "$found")"/overlan-server.sh         "$(dirname "$found")"/overlan-server.service "$SELF_DIR"/
    echo "now running: $("$BIN" --version)"
}

cmd_backup() {
    need_root
    [ $# -eq 1 ] || die "usage: backup FILE"
    umask 077
    cp "$STATE" "$1"
    echo "saved $1 (it contains the server's private key: keep it secret)"
}

# Only the rules open_firewall added: they carry its comments.
close_firewall() {
    command -v ufw >/dev/null 2>&1 || return 0
    ufw show added 2>/dev/null |
        grep -E "^ufw allow [0-9]+/(udp|tcp) comment 'Overlan( NAT check)?'\$" |
        while read -r _ allow port _; do
            ufw --force delete "$allow" "$port" >/dev/null </dev/null ||
                echo "firewall: could not delete this ufw rule: $allow $port" >&2
        done
}

cmd_uninstall() {
    need_root
    systemctl disable --now overlan-server 2>/dev/null || true
    close_firewall || true
    rm -f "$UNIT" "$DEFAULTS" "$BIN"
    systemctl daemon-reload
    if [ "${1:-}" = "--purge" ]; then
        rm -rf "$DATA"
        userdel "$USER_NAME" 2>/dev/null || true
        echo "removed the server and its data"
    else
        echo "removed the server; the network state is kept in $DATA"
    fi
}

command=${1:-}
[ -n "$command" ] || { sed -n "2,19p" "$0"; exit 1; }
shift
case "$command" in
    install) cmd_install "$@" ;;
    status) cmd_status ;;
    owner-code) cmd_owner_code ;;
    set-address) cmd_set_address "$@" ;;
    backup) cmd_backup "$@" ;;
    update) cmd_update ;;
    uninstall) cmd_uninstall "$@" ;;
    *) die "unknown command: $command" ;;
esac; exit  # same line: `update` replaces this file while sh still reads it
