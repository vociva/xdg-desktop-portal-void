#!/bin/sh
set -eu
PREFIX="${PREFIX:-/usr}"
BINDIR="${BINDIR:-$PREFIX/bin}"
LIBEXECDIR="${LIBEXECDIR:-$PREFIX/libexec}"
DATADIR="${DATADIR:-$PREFIX/share}"
DESTDIR="${DESTDIR:-}"

rm -f "$DESTDIR$LIBEXECDIR/xdg-desktop-portal-void" \
      "$DESTDIR$BINDIR/xdpv-open" \
      "$DESTDIR$DATADIR/xdg-desktop-portal/portals/void.portal" \
      "$DESTDIR$DATADIR/dbus-1/services/org.freedesktop.impl.portal.desktop.void.service" \
      "$DESTDIR$DATADIR/applications/xdpv-open.desktop"
rm -rf "$DESTDIR$DATADIR/xdg-desktop-portal-void"
echo "removed from $DESTDIR$PREFIX"
