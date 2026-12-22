#!/bin/sh
# Tests overlan-server.sh in a temporary folder: every path the script writes
# to is moved there, and systemctl, the server binary and the other system
# commands are stubs. Nothing on this machine is touched.
#
#   sh overlan-server.test.sh          # TEST_SHELL=bash runs the script in another shell

set -u
HERE=$(cd "$(dirname "$0")" && pwd)
SHELL_UNDER_TEST=${TEST_SHELL:-sh}
ROOT=$(mktemp -d)
trap 'rm -rf "$ROOT"' EXIT
failures=0

fail() { echo "FAIL: $CASE: $*"; failures=$((failures + 1)); }
stub() { cat > "$T/stubs/$1"; chmod 0755 "$T/stubs/$1"; }

# A fake server binary. It says which build it is; `cannot-run` fails at once
# (a glibc that is too new), `cannot-start` is one systemd cannot keep up.
fake_server() {
    cat > "$1" <<STUB
#!/bin/sh
build=$2
STUB
    cat >> "$1" <<'STUB'
[ "$build" != cannot-run ] || exit 1
[ "$1" != --version ] || { echo "overlan-server $build"; exit 0; }
command=$1; shift
dir=""; endpoint=""
while [ $# -gt 0 ]; do
    case "$1" in
        --data-dir) dir=$2 ;;
        --endpoint) endpoint=$2 ;;
    esac
    shift 2
done
state="$dir/state.json"
case "$command" in
    init) echo "network members=0 endpoint=$endpoint" > "$state"; echo '{"bootstrap_code":"OVL1-NEW","network":"n"}'; exit 0 ;;
esac
grep -q '^network ' "$state" || { echo "state file is corrupt" >&2; exit 1; }
members=$(sed -n 's/.*members=\([0-9]*\).*/\1/p' "$state")
case "$command" in
    status) echo "{\"endpoints\":[],\"members\":$members,\"network\":\"n\"}" ;;
    bootstrap)
        [ "$members" -eq 0 ] || { echo "the network already has an owner" >&2; exit 1; }
        echo '{"bootstrap_code":"OVL1-AGAIN"}' ;;
    set-endpoints)
        echo "$endpoint" | grep -Eq '^[0-9.]+:[0-9]+$' || { echo "invalid endpoint" >&2; exit 2; }
        sed "s/endpoint=.*/endpoint=$endpoint/" "$state" > "$state.tmp" && mv "$state.tmp" "$state" ;;
esac
STUB
    chmod 0755 "$1"
}

# A VPS running build `old` on port 443, with $2 members.
vps() {
    CASE=$1
    T="$ROOT/$(echo "$CASE" | tr ' ' '-')"
    mkdir -p "$T/stubs" "$T/release" "$T/bin" "$T/data" "$T/conf"
    export T
    sed -e "s|^BIN=.*|BIN=$T/bin/overlan-server|" -e "s|^DATA=.*|DATA=$T/data|" \
        -e "s|^DEFAULTS=.*|DEFAULTS=$T/conf/defaults|" -e "s|^UNIT=.*|UNIT=$T/conf/unit|" \
        "$HERE/overlan-server.sh" > "$T/release/overlan-server.sh"
    if grep -v '^#' "$T/release/overlan-server.sh" | grep -E '/usr/local|/var/lib|/etc/'; then
        echo "the script would touch the real system"; exit 1
    fi
    echo "unit new" > "$T/release/overlan-server.service"
    fake_server "$T/release/overlan-server" new

    stub systemctl <<'STUB'
#!/bin/sh
echo "$*" >> "$T/systemctl.log"
start() { rm -f "$T/active"; grep -q '^build=cannot-start' "$T/bin/overlan-server" || cp "$T/conf/defaults" "$T/active"; }
case "$1" in
    is-active) [ -f "$T/active" ] ;;
    stop) rm -f "$T/active" ;;
    start|enable) start ;;
esac
STUB
    stub runuser <<'STUB'
#!/bin/sh
shift 3
exec "$@"
STUB
    stub id <<'STUB'
#!/bin/sh
echo 0
STUB
    # Changing owners needs root: drop those options, do the rest.
    stub install <<'STUB'
#!/bin/sh
n=$#
while [ "$n" -gt 0 ]; do
    a=$1; shift; n=$((n - 1))
    case "$a" in
        -o|-g) shift; n=$((n - 1)) ;;
        *) set -- "$@" "$a" ;;
    esac
done
exec /usr/bin/install "$@"
STUB
    # Answers `show added` with the rules of $T/ufw, and logs the rest.
    stub ufw <<STUB
#!/bin/sh
case "\$*" in
    "show added") cat "$T/ufw" 2>/dev/null ;;
    status) echo "Status: active" ;;
    *) echo "\$*" >> "$T/ufw.log" ;;
esac
STUB
    for name in useradd userdel sleep; do printf '#!/bin/sh\nexit 0\n' | stub "$name"; done
    printf '#!/bin/sh\necho "1.1.1.1 via 9.9.9.1 dev e src 203.0.113.5 uid 0"\n' | stub ip

    [ "$2" != none ] || return 0
    fake_server "$T/bin/overlan-server" old
    echo "unit old" > "$T/conf/unit"
    printf 'OVERLAN_LISTEN=0.0.0.0:443\nOVERLAN_ARGS=--no-reports\n' > "$T/conf/defaults"
    echo "network members=$2 endpoint=203.0.113.5:443" > "$T/data/state.json"
    cp "$T/conf/defaults" "$T/active"
    mkdir "$T/before"
    cp "$T/bin/overlan-server" "$T/conf/unit" "$T/conf/defaults" "$T/data/state.json" "$T/before/"
}

run() {
    PATH="$T/stubs:/usr/bin:/bin" "$SHELL_UNDER_TEST" "$T/release/overlan-server.sh" "$@" > "$T/out" 2>&1
    rc=$?
}

succeeds() { [ "$rc" -eq 0 ] || fail "exit status $rc: $(cat "$T/out")"; }
refuses() { [ "$rc" -ne 0 ] || fail "exit status 0"; }
running() { [ -f "$T/active" ] || fail "the server was left stopped"; }
never_stopped() { ! grep -q '^stop' "$T/systemctl.log" 2>/dev/null || fail "the server was stopped"; }
says() { grep -q -e "$1" "$T/out" || fail "does not say '$1': $(cat "$T/out")"; }
unchanged() {
    running
    for pair in bin/overlan-server conf/unit conf/defaults data/state.json; do
        cmp -s "$T/$pair" "$T/before/${pair##*/}" || fail "$pair changed"
    done
    cmp -s "$T/active" "$T/before/defaults" || fail "running with other settings"
}

# ---- owner-code

vps "owner code once the owner joined" 3
run owner-code
refuses; unchanged; says "already has an owner"

vps "owner code before the owner joined" 0
run owner-code
succeeds; running; says "^OVL1-AGAIN$"

# ---- set-address

vps "set-address with a host name" 3
run set-address --ip my.host.name
refuses; unchanged

vps "set-address with a bad port" 0
run set-address --ip 198.51.100.7 --port abc
refuses; unchanged

vps "set-address with a new ip" 3
run set-address --ip 198.51.100.7
succeeds; running
grep -q "endpoint=198.51.100.7:443" "$T/data/state.json" || fail "invites keep the old address"

vps "set-address moving the port of a live network" 3
run set-address --ip 203.0.113.5 --port 8443
refuses; unchanged; never_stopped; says "--announced"

vps "set-address moving an announced port" 3
run set-address --ip 203.0.113.5 --port 8443 --announced
succeeds; running
grep -q ":8443$" "$T/active" || fail "not listening on the new port"
grep -q -e "--no-reports" "$T/active" || fail "lost OVERLAN_ARGS"
grep -q "endpoint=203.0.113.5:8443" "$T/data/state.json" || fail "invites keep the old port"

vps "set-address moving the port of an empty network" 0
run set-address --ip 203.0.113.5 --port 8443
succeeds; running
grep -q ":8443$" "$T/active" || fail "not listening on the new port"

# ---- install and update

vps "first install" none
run install --name "Friday LAN"
succeeds; running; says "^OVL1-NEW$"

vps "update" 3
run install
succeeds; running
grep -q "^build=new" "$T/bin/overlan-server" || fail "the binary was not updated"
grep -q "unit new" "$T/conf/unit" || fail "the unit was not updated"
cmp -s "$T/conf/defaults" "$T/before/defaults" || fail "settings changed"
cmp -s "$T/data/state.json" "$T/before/state.json" || fail "the network changed"
[ -z "$(find "$T" -name '*.new' -o -name '*.old')" ] || fail "left $(find "$T" -name '*.new' -o -name '*.old')"

vps "update to a binary that cannot run here" 3
fake_server "$T/release/overlan-server" cannot-run
run install
refuses; unchanged; never_stopped

vps "update to a server that does not start" 3
fake_server "$T/release/overlan-server" cannot-start
run install
refuses; unchanged

vps "install moving the port of a live network" 3
run install --port 8443
refuses; unchanged; never_stopped; says "--announced"

# ---- restore

vps "restore from a missing file" 3
run install --restore "$T/typo.json"
refuses; unchanged; never_stopped; says "no such file"

vps "restore from a corrupt file" 3
echo '{"trunc' > "$T/backup.json"
run install --restore "$T/backup.json"
refuses; unchanged; never_stopped

vps "restore when the server does not start" 3
echo "network members=9 endpoint=192.0.2.1:443" > "$T/backup.json"
fake_server "$T/release/overlan-server" cannot-start
run install --restore "$T/backup.json"
refuses; unchanged

vps "restore" 3
echo "network members=9 endpoint=192.0.2.1:443" > "$T/backup.json"
run install --restore "$T/backup.json"
succeeds; running
grep -q "members=9 endpoint=203.0.113.5:443" "$T/data/state.json" || fail "not restored"
cmp -s "$T/data/state.json.old" "$T/before/state.json" || fail "the replaced network was not kept"
[ ! -e "$T/data.restore" ] || fail "left $T/data.restore"

vps "restore on a new vps" none
echo "network members=9 endpoint=192.0.2.1:443" > "$T/backup.json"
run install --restore "$T/backup.json" --port 8443
succeeds; running
grep -q "members=9 endpoint=203.0.113.5:8443" "$T/data/state.json" || fail "not restored"

# ---- the firewall

vps "install leaves the rules that are there alone" none
cat > "$T/ufw" <<'RULES'
Added user rules (see 'ufw status' for running firewall):
ufw allow 443/tcp comment 'my website'
ufw allow 4444/udp
RULES
run install --name LAN
succeeds
printf '%s\n' "allow 443/udp comment Overlan" "allow 444/udp comment Overlan NAT check" > "$T/want"
cmp -s "$T/want" "$T/ufw.log" || fail "added: $(cat "$T/ufw.log" 2>/dev/null)"

# ---- uninstall

vps "uninstall closes the ports it opened" 3
cat > "$T/ufw" <<'RULES'
Added user rules (see 'ufw status' for running firewall):
ufw allow 22/tcp
ufw allow 443/tcp comment 'my website'
ufw allow 8443/udp comment 'Overlan'
ufw allow 8443/tcp comment 'Overlan'
ufw allow 8444/udp comment 'Overlan NAT check'
RULES
run uninstall
succeeds
printf '%s\n' "--force delete allow 8443/udp" "--force delete allow 8443/tcp" "--force delete allow 8444/udp" > "$T/want"
cmp -s "$T/want" "$T/ufw.log" || fail "deleted: $(cat "$T/ufw.log" 2>/dev/null)"
[ -f "$T/data/state.json" ] || fail "the network is gone"

[ "$failures" -eq 0 ] || { echo "$failures checks failed"; exit 1; }
echo "all checks passed"
