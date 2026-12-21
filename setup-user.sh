#!/bin/sh
# Per-user setup and health check for xdg-desktop-portal-void.
#
# Run once after installing, as your normal user (never root). Safe to re-run:
# it never overwrites a config you already have unless you pass --force.
#
#   setup-user.sh              write missing config, then report status
#   setup-user.sh --check      report status only, change nothing
#   setup-user.sh --force      overwrite existing config (keeps a .bak)
set -eu

CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
PORTAL_CONF="$CONFIG_HOME/xdg-desktop-portal/portals.conf"
OUR_CONF="$CONFIG_HOME/xdg-desktop-portal-void/config"
FORCE=0
CHECK_ONLY=0

for arg in "$@"; do
	case "$arg" in
		--force) FORCE=1 ;;
		--check) CHECK_ONLY=1 ;;
		-h|--help) sed -n '2,10p' "$0" | sed 's/^# \?//'; exit 0 ;;
		*) echo "setup-user.sh: unknown argument: $arg" >&2; exit 2 ;;
	esac
done

if [ "$(id -u)" = 0 ]; then
	echo "setup-user.sh: run this as your normal user, not root." >&2
	exit 1
fi

WARNINGS=0
ok()   { printf '  ok    %s\n' "$*"; }
warn() { printf '  WARN  %s\n' "$*"; WARNINGS=$((WARNINGS + 1)); }

write_file() {
	# write_file <path> <<EOF ... EOF
	target="$1"
	if [ -e "$target" ] && [ "$FORCE" = 0 ]; then
		echo "  keep  $target (already exists; --force to replace)"
		cat > /dev/null
		return
	fi
	[ -e "$target" ] && cp "$target" "$target.bak"
	mkdir -p "$(dirname "$target")"
	cat > "$target"
	echo "  wrote $target"
}

find_sample() {
	for d in /usr/share/xdg-desktop-portal-void /usr/local/share/xdg-desktop-portal-void \
	         "$(dirname "$0")/data"; do
		[ -f "$d/config.sample" ] && { echo "$d/config.sample"; return; }
	done
}

if [ "$CHECK_ONLY" = 0 ]; then
	echo "Configuration:"

	# Routing. Without this xdg-desktop-portal falls back to the deprecated
	# UseIn= key in void.portal, which works but warns on every startup.
	write_file "$PORTAL_CONF" <<'EOF'
[preferred]
default=void

# xdg-desktop-portal-void does not implement ScreenCast. Install
# xdg-desktop-portal-wlr and uncomment this if you need screen sharing.
#org.freedesktop.impl.portal.ScreenCast=wlr
EOF

	# Seed from the shipped sample so every option is documented in place.
	SAMPLE="$(find_sample)"
	if [ -n "${SAMPLE:-}" ]; then
		write_file "$OUR_CONF" < "$SAMPLE"
	else
		warn "config.sample not found; skipping $OUR_CONF"
	fi
	echo
fi

echo "Status:"

[ -x /usr/libexec/xdg-desktop-portal-void ] || [ -x /usr/local/libexec/xdg-desktop-portal-void ] \
	&& ok "daemon installed" || warn "daemon not found in libexec -- run install.sh"

ls /usr/share/xdg-desktop-portal/portals/void.portal >/dev/null 2>&1 \
	&& ok "void.portal registered" \
	|| warn "/usr/share/xdg-desktop-portal/portals/void.portal missing -- xdg-desktop-portal only reads /usr/share, so a PREFIX=~/.local install will not be seen"

command -v xdg-desktop-portal >/dev/null 2>&1 || [ -x /usr/libexec/xdg-desktop-portal ] \
	&& ok "xdg-desktop-portal present" || warn "xdg-desktop-portal is not installed"

for tool in grim slurp; do
	command -v "$tool" >/dev/null 2>&1 && ok "$tool" \
		|| warn "$tool not installed -- screenshots need it"
done

# Whatever the config actually names, not what we assume it names.
for tool in foot yazi; do
	command -v "$tool" >/dev/null 2>&1 && ok "$tool" \
		|| warn "$tool not installed -- the file chooser defaults to it (see [filechooser])"
done

# A rule is any non-comment, non-blank line inside the [openuri] section.
openuri_rules() {
	[ -f "$OUR_CONF" ] || return 1
	sed -n '/^[[:space:]]*\[openuri\]/,/^[[:space:]]*\[[^o]/p' "$OUR_CONF" \
		| grep -vE '^[[:space:]]*(#|;|\[|$)' \
		| grep -qE '='
}

if openuri_rules; then
	ok "[openuri] has at least one rule"
else
	warn "no [openuri] rule set -- links will not open. Add one to $OUR_CONF, e.g.:
          [openuri]
          https = firefox %u"
fi

echo
if [ "$WARNINGS" = 0 ]; then
	echo "All good."
else
	echo "$WARNINGS item(s) need attention."
fi

cat <<'EOF'

Note: if your session starts the D-Bus session bus before the compositor (for
example `dbus-run-session sway`), the bus has no WAYLAND_DISPLAY or SWAYSOCK,
and everything it activates later starts blind. This daemon finds those
sockets itself, but other services will not. Add to your compositor config:

    exec dbus-update-activation-environment WAYLAND_DISPLAY SWAYSOCK XDG_CURRENT_DESKTOP
EOF
