#!/bin/sh
# Builds dist/samba-manager_<version>_amd64.deb from an already built release
# binary (run `make build` first). Needs only dpkg-deb.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
files="$root/deploy/files"
bin="$root/backend/target/release/samba-manager"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/backend/Cargo.toml" | head -n1)
arch=$(dpkg --print-architecture)

[ -x "$bin" ] || { echo "missing $bin: run 'make build' first" >&2; exit 1; }

# Lowest glibc the binary works with, from its versioned symbols.
glibc=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -n1)

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
pkg="$stage/samba-manager"

install -Dm0755 "$bin" "$pkg/usr/bin/samba-manager"
install -Dm0644 "$files/samba-manager.service" "$pkg/usr/lib/systemd/system/samba-manager.service"
install -Dm0644 "$files/smbd-ratelimit.conf" "$pkg/usr/lib/systemd/system/smbd.service.d/samba-manager.conf"
install -Dm0644 "$files/rsyslog.conf" "$pkg/etc/rsyslog.d/40-samba-manager.conf"
install -Dm0644 "$files/logrotate.conf" "$pkg/etc/logrotate.d/samba-manager"
install -Dm0644 "$files/smb-audit.conf" "$pkg/etc/samba/samba-manager-audit.conf"
install -Dm0644 "$files/config.example.toml" "$pkg/usr/share/samba-manager/config.example.toml"
install -Dm0644 "$root/README.md" "$pkg/usr/share/doc/samba-manager/README.md"
install -Dm0644 "$root/docs/OPERATIONS.md" "$pkg/usr/share/doc/samba-manager/OPERATIONS.md"

mkdir -p "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: samba-manager
Version: $version
Architecture: $arch
Maintainer: samba-manager maintainers <root@localhost>
Depends: libc6 (>= $glibc), libgcc-s1, rsyslog, logrotate
Recommends: samba
Section: admin
Priority: optional
Installed-Size: $(du -sk "$pkg" | cut -f1)
Description: Web viewer for Samba full_audit logs
 Follows the Samba audit log written by rsyslog, stores every event in
 SQLite and shows them in a web UI with filters, search and live updates.
CONTROL

cat > "$pkg/DEBIAN/conffiles" <<CONFFILES
/etc/rsyslog.d/40-samba-manager.conf
/etc/logrotate.d/samba-manager
/etc/samba/samba-manager-audit.conf
CONFFILES

cat > "$pkg/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
    systemctl daemon-reload || true
    if systemctl is-active --quiet rsyslog; then systemctl restart rsyslog; fi
    if systemctl is-active --quiet smbd; then systemctl restart smbd; fi
    if [ -f /etc/samba-manager/config.toml ]; then
        systemctl enable samba-manager >/dev/null 2>&1 || true
        systemctl restart samba-manager || true
    else
        echo "samba-manager: no /etc/samba-manager/config.toml yet; run deploy/install.sh or see /usr/share/samba-manager/config.example.toml"
    fi
fi
POSTINST

cat > "$pkg/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ "$1" = remove ]; then
    systemctl disable --now samba-manager >/dev/null 2>&1 || true
fi
PRERM

cat > "$pkg/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
systemctl daemon-reload >/dev/null 2>&1 || true
if [ "$1" = purge ]; then
    rm -rf /etc/samba-manager /var/lib/private/samba-manager /var/lib/samba-manager
fi
POSTRM
chmod 0755 "$pkg/DEBIAN/postinst" "$pkg/DEBIAN/prerm" "$pkg/DEBIAN/postrm"

mkdir -p "$root/dist"
out="$root/dist/samba-manager_${version}_${arch}.deb"
dpkg-deb --root-owner-group --build "$pkg" "$out" >/dev/null
echo "$out"
