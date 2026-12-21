#!/bin/sh
# Install xdg-desktop-portal-void. Needs nothing but a shell, coreutils and a
# release build already present in target/release.
#
#   PREFIX=/usr  ./install.sh            system-wide (needs root)
#   PREFIX=$HOME/.local ./install.sh     per-user, no root
#
# DESTDIR is honoured for packaging.
set -eu

PREFIX="${PREFIX:-/usr}"
BINDIR="${BINDIR:-$PREFIX/bin}"
LIBEXECDIR="${LIBEXECDIR:-$PREFIX/libexec}"
DATADIR="${DATADIR:-$PREFIX/share}"
DESTDIR="${DESTDIR:-}"

cd "$(dirname "$0")"

if [ ! -x target/release/xdg-desktop-portal-void ]; then
	echo "install.sh: run 'cargo build --release' first" >&2
	exit 1
fi

# The D-Bus activation file has to name the absolute path we install to.
sed "s|@libexecdir@|$LIBEXECDIR|g" \
	data/org.freedesktop.impl.portal.desktop.void.service.in \
	> data/org.freedesktop.impl.portal.desktop.void.service

install -Dm755 target/release/xdg-desktop-portal-void \
	"$DESTDIR$LIBEXECDIR/xdg-desktop-portal-void"
install -Dm755 target/release/xdpv-open \
	"$DESTDIR$BINDIR/xdpv-open"
install -Dm644 data/void.portal \
	"$DESTDIR$DATADIR/xdg-desktop-portal/portals/void.portal"
install -Dm644 data/org.freedesktop.impl.portal.desktop.void.service \
	"$DESTDIR$DATADIR/dbus-1/services/org.freedesktop.impl.portal.desktop.void.service"
install -Dm644 data/xdpv-open.desktop \
	"$DESTDIR$DATADIR/applications/xdpv-open.desktop"
install -Dm644 data/config.sample \
	"$DESTDIR$DATADIR/xdg-desktop-portal-void/config.sample"
install -Dm755 setup-user.sh \
	"$DESTDIR$DATADIR/xdg-desktop-portal-void/setup-user.sh"

# GIO will not see the new handler until the mimeinfo cache is rebuilt.
if command -v update-desktop-database >/dev/null 2>&1; then
	update-desktop-database "$DESTDIR$DATADIR/applications" || true
else
	echo "install.sh: update-desktop-database not found;" \
	     "install desktop-file-utils or link handlers via mimeapps.list" >&2
fi

echo "installed to $DESTDIR$PREFIX"
echo "Now run, as your normal user:  $DATADIR/xdg-desktop-portal-void/setup-user.sh"
