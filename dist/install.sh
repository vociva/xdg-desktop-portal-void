#!/bin/bash
# Install a released build of xdg-desktop-portal-void.
#
# This script ships both as a standalone release asset and inside each release
# tarball, and works either way:
#
#   * Run from inside an unpacked tarball, it installs the binaries next to it.
#   * Run on its own, it works out this machine's architecture, downloads the
#     matching tarball from GitHub, checks it against SHA256SUMS, and installs
#     that.
#
# Typical use on a fresh machine:
#
#   xbps-fetch -o install.sh \
#     https://github.com/vociva/xdg-desktop-portal-void/releases/latest/download/install.sh
#   sudo bash install.sh
#
# Options:
#   --prefix DIR     install under DIR (default /usr)
#   --version TAG    install a specific release, e.g. v2026.12.21 (default: latest)
#   --keep           keep the downloaded tarball instead of deleting it
#   -n, --dry-run    say what would happen, change nothing
#   -h, --help       this text
#
# DESTDIR is honoured for packaging.
set -euo pipefail

REPO="${XDPV_REPO:-vociva/xdg-desktop-portal-void}"
PREFIX="${PREFIX:-/usr}"
DESTDIR="${DESTDIR:-}"
VERSION="latest"
KEEP=0
DRY_RUN=0

say()  { printf '%s\n' "$*"; }
warn() { printf '%s\n' "$*" >&2; }
die()  { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
run()  { if [ "$DRY_RUN" = 1 ]; then printf '  would: %s\n' "$*"; else "$@"; fi; }

usage() {
	if [ -f "${BASH_SOURCE[0]:-}" ]; then
		sed -n '2,25p' "${BASH_SOURCE[0]}" | sed 's/^# \?//'
	else
		say "Install a released build of xdg-desktop-portal-void."
		say "  --prefix DIR   install under DIR (default /usr)"
		say "  --version TAG  install a specific release (default: latest)"
		say "  --keep         keep the downloaded tarball"
		say "  -n, --dry-run  say what would happen, change nothing"
	fi
}

while [ $# -gt 0 ]; do
	case "$1" in
		--prefix)  [ $# -ge 2 ] || die "--prefix needs a directory"; PREFIX="$2"; shift 2 ;;
		--prefix=*) PREFIX="${1#*=}"; shift ;;
		--version) [ $# -ge 2 ] || die "--version needs a tag"; VERSION="$2"; shift 2 ;;
		--version=*) VERSION="${1#*=}"; shift ;;
		--keep)    KEEP=1; shift ;;
		-n|--dry-run) DRY_RUN=1; shift ;;
		-h|--help) usage; exit 0 ;;
		*) die "unknown argument: $1 (try --help)" ;;
	esac
done

BINDIR="${BINDIR:-$PREFIX/bin}"
LIBEXECDIR="${LIBEXECDIR:-$PREFIX/libexec}"
DATADIR="${DATADIR:-$PREFIX/share}"

# --- which build do we need? ------------------------------------------------

[ "$(uname -s)" = "Linux" ] || die "this portal is Linux-only (found $(uname -s))"

case "$(uname -m)" in
	x86_64|amd64)   ARCH=x86_64 ;;
	aarch64|arm64)  ARCH=aarch64 ;;
	*) die "no release build for $(uname -m); we ship x86_64 and aarch64 only.
       Build from source instead:  cargo build --release && ./install.sh" ;;
esac

TARBALL="xdg-desktop-portal-void-$ARCH-linux-musl.tar.gz"

# --- find the files ---------------------------------------------------------
#
# Running from an unpacked tarball, everything is already here. Piped from
# curl, $0 is not a real path, so guard the lookup.

SRC=""
if [ -f "${BASH_SOURCE[0]:-}" ]; then
	here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
	[ -x "$here/bin/xdg-desktop-portal-void" ] && SRC="$here"
fi

TMPDIR_OURS=""
cleanup() {
	if [ -n "$TMPDIR_OURS" ] && [ "$KEEP" = 0 ]; then rm -rf "$TMPDIR_OURS"; fi
}
trap cleanup EXIT

if [ -z "$SRC" ]; then
	# Fetch mode.
	# xbps-fetch first: it ships with xbps, so it is always there on a fresh
	# Void install, where curl may well not be. It follows redirects, which is
	# what the /releases/latest/download/ URLs rely on.
	if command -v xbps-fetch >/dev/null 2>&1; then
		fetch() { xbps-fetch -o "$2" "$1"; }
	elif command -v curl >/dev/null 2>&1; then
		fetch() { curl -fsSL -o "$2" -- "$1"; }
	elif command -v wget >/dev/null 2>&1; then
		fetch() { wget -qO "$2" -- "$1"; }
	else
		die "need xbps-fetch, curl or wget to download a release"
	fi

	if [ "$VERSION" = "latest" ]; then
		base="https://github.com/$REPO/releases/latest/download"
	else
		base="https://github.com/$REPO/releases/download/$VERSION"
	fi

	TMPDIR_OURS="$(mktemp -d)"
	say "Downloading $TARBALL ($VERSION)"
	fetch "$base/$TARBALL" "$TMPDIR_OURS/$TARBALL" \
		|| die "could not download $base/$TARBALL"

	# Verify before unpacking anything.
	if fetch "$base/SHA256SUMS" "$TMPDIR_OURS/SHA256SUMS" 2>/dev/null; then
		if command -v sha256sum >/dev/null 2>&1; then
			want="$(awk -v f="$TARBALL" '$2 == f || $2 == "*"f {print $1}' "$TMPDIR_OURS/SHA256SUMS")"
			[ -n "$want" ] || die "SHA256SUMS has no entry for $TARBALL"
			got="$(sha256sum "$TMPDIR_OURS/$TARBALL" | cut -d' ' -f1)"
			[ "$want" = "$got" ] || die "checksum mismatch for $TARBALL
       expected $want
       got      $got"
			say "Checksum OK"
		else
			warn "install.sh: sha256sum not found, skipping checksum verification"
		fi
	else
		warn "install.sh: no SHA256SUMS in this release, skipping verification"
	fi

	mkdir -p "$TMPDIR_OURS/unpacked"
	tar -xzmf "$TMPDIR_OURS/$TARBALL" -C "$TMPDIR_OURS/unpacked"
	# The tarball holds a single top-level directory.
	SRC="$(find "$TMPDIR_OURS/unpacked" -mindepth 1 -maxdepth 1 -type d | head -n1)"
	[ -x "$SRC/bin/xdg-desktop-portal-void" ] \
		|| die "unexpected tarball layout: no bin/xdg-desktop-portal-void"
	[ "$KEEP" = 1 ] && say "Kept download in $TMPDIR_OURS"
else
	say "Installing from $SRC"
fi

# --- sanity checks before we touch the system -------------------------------

if ! "$SRC/bin/xdg-desktop-portal-void" -V >/dev/null 2>&1; then
	die "the $ARCH binary will not run on this machine.
       Check that you downloaded the right architecture, or build from source."
fi
FOUND_VERSION="$("$SRC/bin/xdg-desktop-portal-void" -V | awk '{print $2}')"

# install -D creates missing directories, so test the nearest ancestor that
# actually exists rather than the leaf we are about to create.
writable_target() {
	d="$1"
	while [ ! -e "$d" ] && [ "$d" != "/" ] && [ -n "$d" ]; do d="$(dirname -- "$d")"; done
	[ -w "$d" ]
}

if [ "$DRY_RUN" = 0 ] && ! writable_target "$DESTDIR$LIBEXECDIR"; then
	die "cannot write under $DESTDIR$PREFIX -- re-run with sudo, or pass
       --prefix \$HOME/.local for a per-user install
       (note: xdg-desktop-portal only reads .portal files from /usr/share,
        so a per-user prefix needs XDG_DESKTOP_PORTAL_DIR set)"
fi

# --- install ----------------------------------------------------------------

say "Installing xdg-desktop-portal-void $FOUND_VERSION ($ARCH) to $DESTDIR$PREFIX"

# The D-Bus activation file has to name the absolute path we install to.
service="$SRC/org.freedesktop.impl.portal.desktop.void.service"
if [ "$DRY_RUN" = 0 ]; then
	sed "s|@libexecdir@|$LIBEXECDIR|g" \
		"$SRC/data/org.freedesktop.impl.portal.desktop.void.service.in" > "$service"
fi

run install -Dm755 "$SRC/bin/xdg-desktop-portal-void" "$DESTDIR$LIBEXECDIR/xdg-desktop-portal-void"
run install -Dm755 "$SRC/bin/xdpv-open"                "$DESTDIR$BINDIR/xdpv-open"
run install -Dm644 "$SRC/data/void.portal"             "$DESTDIR$DATADIR/xdg-desktop-portal/portals/void.portal"
run install -Dm644 "$service"                          "$DESTDIR$DATADIR/dbus-1/services/org.freedesktop.impl.portal.desktop.void.service"
run install -Dm644 "$SRC/data/xdpv-open.desktop"       "$DESTDIR$DATADIR/applications/xdpv-open.desktop"
run install -Dm644 "$SRC/data/config.sample"           "$DESTDIR$DATADIR/xdg-desktop-portal-void/config.sample"
run install -Dm755 "$SRC/setup-user.sh"                "$DESTDIR$DATADIR/xdg-desktop-portal-void/setup-user.sh"

# GIO will not see the new handler until the mimeinfo cache is rebuilt.
if command -v update-desktop-database >/dev/null 2>&1; then
	run update-desktop-database "$DESTDIR$DATADIR/applications" || true
else
	warn "install.sh: update-desktop-database not found;" \
	     "install desktop-file-utils or link handlers via mimeapps.list"
fi

[ "$DRY_RUN" = 1 ] && exit 0

say ""
say "Installed xdg-desktop-portal-void $FOUND_VERSION."
say ""
say "Next, as your normal user (not root):"
say "    $DATADIR/xdg-desktop-portal-void/setup-user.sh"
say ""
say "If a portal daemon is already running, restart it to pick this up:"
say "    pkill -x xdg-desktop-por"
say ""
say "(That name is cut to 15 characters because Linux truncates comm; it"
say " matches both xdg-desktop-portal and this backend, which is what you"
say " want. Both are D-Bus activated, so they restart on the next request.)"
