#!/bin/sh
# Volatile, host-side IPv4 setup for the default imp-tcp macOS profile.
# Keep PF's main ruleset, other anchors and existing enable references intact.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
umask 077
anchor=com.apple/imp-tcp
source_ip=192.0.2.2

fail() { echo "$*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] || fail "This setup requires macOS."
[ "$(id -u)" -eq 0 ] || fail "Run with sudo."
state=/private/var/run/imp-tcp-network-$(sysctl -n kern.bootsessionuuid)

route_interface() {
    dev=$(route -n get -inet "$1" | awk '/interface:/ {print $2; exit}')
    case "$dev" in
        ""|*[!a-zA-Z0-9]*|lo*) fail "No usable egress interface for $1" ;;
    esac
    ifconfig "$dev" | grep -q 'inet ' || fail "No IPv4 address on $dev"
    printf '%s\n' "$dev"
}

nat_rule() {
    printf 'nat on %s inet proto tcp from %s/32 to any -> (%s)\n' "$1" "$source_ip" "$1"
}

show_status() {
    sysctl net.inet.ip.forwarding
    if [ -f "$state/active" ]; then
        pfctl -a "$anchor" -sn
    else
        echo "imp-tcp NAT is not managed by this script."
    fi
}

restore() {
    if [ -f "$state/forwarding-changed" ]; then
        sysctl -w net.inet.ip.forwarding=0 || return 1
        rm "$state/forwarding-changed"
    fi
    if [ -f "$state/loaded" ]; then
        pfctl -a "$anchor" -F nat || return 1
        rm "$state/loaded"
    fi
    if [ -f "$state/token" ]; then
        pfctl -X "$(cat "$state/token")" || return 1
        rm "$state/token"
    fi
    rm -f "$state/active" "$state/rules" "$state/ref"
    rmdir "$state"
}

case "${1:-}" in
    status) show_status ;;
    down)
        [ -d "$state" ] || { echo "Already down."; exit 0; }
        restore
        ;;
    up)
        if [ -f "$state/active" ]; then
            show_status
            exit 0
        fi
        # Check the live ruleset. Do not reload /etc/pf.conf.
        pfctl -sn | grep -Fq 'nat-anchor "com.apple/*"' || fail "Missing macOS NAT anchor."
        anchors=$(pfctl -a com.apple -s Anchors)
        if printf '%s\n' "$anchors" | grep -Eq '(^|[[:space:]/])imp-tcp([[:space:]]|$)'; then
            # macOS can retain an empty anchor after its last rule is removed.
            existing=$(pfctl -a "$anchor" -sn)
            [ -z "$existing" ] || fail "The imp-tcp NAT anchor is already in use."
        fi
        primary=$(route_interface default)
        # A VPN can route DNS answers differently from the default route.
        web=$(route_interface example.com)
        previous=$(sysctl -n net.inet.ip.forwarding)
        mkdir "$state" || fail "Setup already in progress or stale state in $state."
        trap 'restore' EXIT
        trap 'exit 1' HUP INT TERM
        nat_rule "$primary" > "$state/rules"
        if [ "$web" != "$primary" ]; then
            nat_rule "$web" >> "$state/rules"
        fi
        pfctl -n -N -a "$anchor" -f "$state/rules"
        pfctl -N -a "$anchor" -f "$state/rules"
        touch "$state/loaded"
        pfctl -E > "$state/ref" 2>&1 || { cat "$state/ref" >&2; exit 1; }
        token=$(awk '/Token *:/ {print $NF}' "$state/ref")
        case "$token" in
            ""|*[!0-9]*) cat "$state/ref" >&2; fail "Cannot read PF reference token." ;;
        esac
        printf '%s\n' "$token" > "$state/token"
        if [ "$previous" = 0 ]; then
            touch "$state/forwarding-changed"
            sysctl -w net.inet.ip.forwarding=1
        fi
        touch "$state/active"
        show_status
        trap - EXIT HUP INT TERM
        ;;
    *) fail "Usage: $0 up|status|down" ;;
esac
