#!/bin/sh
# Installs or upgrades samba-manager on Debian 13 (trixie). Run as root:
#
#   ./install.sh samba-manager_<version>_amd64.deb
#
# Safe to run again: it keeps an existing config and database.
set -eu

deb=${1:-}
[ "$(id -u)" -eq 0 ] || { echo "run as root (su -)" >&2; exit 1; }
[ -n "$deb" ] && [ -f "$deb" ] || { echo "usage: $0 path/to/samba-manager_<version>_amd64.deb" >&2; exit 1; }
case "$deb" in /*) ;; *) deb="$(pwd)/$deb" ;; esac
. /etc/os-release
[ "${ID:-}" = debian ] || echo "warning: tested on Debian 13 only, this is ${PRETTY_NAME:-unknown}" >&2

step() { printf '\n==> %s\n' "$*"; }

step "Installing packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
# Keep local edits to our config files on upgrade, without prompting.
apt-get install -y -qq -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
    samba rsyslog logrotate curl "$deb" >/dev/null

step "Auditing every Samba share"
smb=/etc/samba/smb.conf
include="include = /etc/samba/samba-manager-audit.conf"
if ! grep -qF "$include" "$smb"; then
    cp -a "$smb" "$smb.bak-samba-manager"
    # Insert right after the [global] header so it applies to all shares.
    sed -i "0,/^\[global\]/s##[global]\n   $include#" "$smb"
fi
testparm -s "$smb" >/dev/null 2>&1 || { echo "testparm rejects $smb (backup: $smb.bak-samba-manager)" >&2; exit 1; }
for share in $(testparm -s 2>/dev/null | sed -n 's/^\[\(.*\)\]$/\1/p'); do
    vfs=$(testparm -s --section-name="$share" --parameter-name="vfs objects" 2>/dev/null || true)
    case "$vfs" in *full_audit*) ;; *) [ "$share" = global ] || echo "warning: share [$share] sets vfs objects without full_audit: not audited" >&2 ;; esac
done

step "Preparing the audit log"
install -d -o root -g adm -m 0750 /var/log/samba
[ -f /var/log/samba/audit.log ] || install -o root -g adm -m 0640 /dev/null /var/log/samba/audit.log
rsyslogd -N1 >/dev/null 2>&1 || { echo "rsyslog config is invalid: rsyslogd -N1" >&2; exit 1; }
systemctl daemon-reload
systemctl restart rsyslog
systemctl restart smbd

step "Configuring samba-manager"
password=""
if [ ! -f /etc/samba-manager/config.toml ]; then
    install -d -m 0700 /etc/samba-manager
    password=$(head -c 18 /dev/urandom | base64 | tr '+/' '-_')
    hash=$(printf '%s\n' "$password" | samba-manager hash-password)
    umask 077
    sed "s|^password_hash = \"\"|password_hash = '$hash'|" /usr/share/samba-manager/config.example.toml \
        > /etc/samba-manager/config.toml
    umask 022
fi
chmod 0600 /etc/samba-manager/config.toml
samba-manager --config /etc/samba-manager/config.toml check-config

step "Starting samba-manager"
systemctl enable samba-manager >/dev/null 2>&1
systemctl restart samba-manager
port=$(sed -n 's/^listen = ".*:\([0-9]*\)"/\1/p' /etc/samba-manager/config.toml)
port=${port:-8080}
ready=""
for _ in $(seq 1 30); do
    if curl -fsS "http://127.0.0.1:$port/readyz" >/dev/null 2>&1; then ready=yes; break; fi
    sleep 1
done
if [ -z "$ready" ]; then
    echo "samba-manager is not ready; see: journalctl -u samba-manager" >&2
    curl -sS "http://127.0.0.1:$port/readyz" >&2 || true
    exit 1
fi

step "Done"
echo "URL:      http://$(hostname -I | cut -d' ' -f1):$port"
echo "Username: $(sed -n "s/^username = \"\(.*\)\"/\1/p" /etc/samba-manager/config.toml)"
if [ -n "$password" ]; then
    echo "Password: $password"
    echo "(shown once; to change it see /usr/share/doc/samba-manager/OPERATIONS.md)"
else
    echo "Password: unchanged (existing /etc/samba-manager/config.toml kept)"
fi
