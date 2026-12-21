# xdg-desktop-portal-void

A small xdg-desktop-portal backend for Void Linux on wlroots compositors,
replacing `xdg-desktop-portal-wlr` and `xdg-desktop-portal-termfilechooser`
with one Rust daemon and adding the piece neither of them provides: working
link opening.

Interfaces served on `org.freedesktop.impl.portal.desktop.void`:

| Interface | Version | Backed by |
|---|---|---|
| `org.freedesktop.impl.portal.Screenshot` | 3 | `grim` + `slurp`, window geometry from `swaymsg` |
| `org.freedesktop.impl.portal.FileChooser` | 3 | `yazi` in a `foot` window |
| `org.freedesktop.impl.portal.AppChooser` | 2 | the `[openuri]` config section |
| `org.freedesktop.impl.portal.Access` | 1 | policy in the `[access]` config section |
| `org.freedesktop.impl.portal.Print` | 1 | `lp` / `lpstat`, queue picked with rofi |

Not implemented: ScreenCast. Keep `xdg-desktop-portal-wlr` installed and pin
`org.freedesktop.impl.portal.ScreenCast=wlr` in `portals.conf` if you need it.

## Why Access is here

You did not ask for a permission-dialog backend and it serves nothing directly.
It is here because **xdg-desktop-portal refuses to expose
`org.freedesktop.portal.Screenshot` unless some backend provides Access.** With
no Access impl on the system it logs

    the screenshot portal requires an access impl

and silently omits the portal. That is why screenshots do not work on a stock
sway + `xdg-desktop-portal-wlr` install: the impl is there, the portal is not.
The policy defaults to `allow`; see `[access]` in `config.sample` to change it.

## Printing

`PreparePrint` chooses a queue and copy count, hands back a token, and
remembers the settings for `token_ttl_secs`. A later `Print` carrying that
token prints without asking again; a `Print` without one (or with an expired
one) prompts itself, as the spec requires.

Settings are translated to `lp -o` options where CUPS can express them --
copies, orientation, duplex, colour, quality, media, page ranges, page set,
collate, reverse, number-up, output bin, resolution. Anything else rides along
in the settings dict untouched so the application still sees it.

Note that GTK serialises `page-ranges` zero-based while CUPS `page-ranges` is
one-based, so the values are shifted on the way through. `"0-3"` prints pages
one to four.

`output-uri` is honoured, so "Print to File" writes the document out instead of
hitting a queue. The bytes are whatever the application rendered; no format
conversion happens, and a request for a non-PDF `output-file-format` is logged
rather than silently mislabelled.

Set `default_printer` to skip the picker entirely -- the right behaviour for a
machine with a single label printer.

## Why link opening needs two pieces

There is no `org.freedesktop.impl.portal.OpenURI` interface to implement.
xdg-desktop-portal serves `org.freedesktop.portal.OpenURI` itself through GIO
and only delegates to `AppChooser` when it has no default handler. So:

* `xdpv-open` is a tiny binary that maps a URI to a command using `[openuri]`,
  plus a `.desktop` entry claiming the scheme handlers so GIO has something to
  launch. It also works as a standalone `xdg-open` replacement.
* the AppChooser backend answers with `xdpv-open` when a rule matches.

Once xdg-desktop-portal has recorded the choice (it writes to its permission
store on first use) it stops asking and launches `xdpv-open` directly.

A rule naming the scheme or content type wins outright. Otherwise a real
application that xdg-desktop-portal found is preferred over the catch-all, and
the `default` rule is the last resort.

## Installing a release

Every push to `master` publishes a date-versioned release with static x86_64 and
aarch64 binaries, so a fresh machine needs no toolchain at all:

    xbps-fetch -o install.sh \
      https://github.com/vociva/xdg-desktop-portal-void/releases/latest/download/install.sh
    sudo bash install.sh

Then, as your normal user:

    /usr/share/xdg-desktop-portal-void/setup-user.sh

`xbps-fetch` is part of xbps, so it is already there on a fresh install -- no
need for curl. (It has no stdout mode, hence two steps rather than a pipe into
a shell, which also means you can read the script before running it as root.)

`install.sh` works out the architecture, downloads the matching tarball, checks
it against `SHA256SUMS` and installs it. It takes `--prefix DIR`,
`--version vYYYY.MM.DD` to pin a release, and `-n` to see what it would do. The
same script ships inside each tarball, so you can download and unpack by hand
and run the `install.sh` in there instead -- it installs the binaries next to
it rather than fetching anything.

The binaries are statically linked against musl, so one build runs on both
glibc and musl Void with no glibc version skew. `-V` reports the release it came
from; the version in `Cargo.toml` is deliberately left alone, since releases are
dated rather than semver.

## Building and installing

Needs only `cargo`:

    cargo build --release
    sudo ./install.sh                     # PREFIX=/usr
    PREFIX=$HOME/.local ./install.sh      # per-user, no root

`make` is optional and just wraps `install.sh`.

**The `.portal` file must be under `/usr/share`.** xdg-desktop-portal reads
only `/usr/share/xdg-desktop-portal/portals` (plus `$XDG_DESKTOP_PORTAL_DIR`);
it does not search `XDG_DATA_HOME`. A `PREFIX=$HOME/.local` install is
therefore only useful for testing with `XDG_DESKTOP_PORTAL_DIR` set.

For a real machine, use the packaging template in `contrib/template`:

    cp -r contrib/template $VOID_PACKAGES/srcpkgs/xdg-desktop-portal-void/
    cd $VOID_PACKAGES && ./xbps-src pkg xdg-desktop-portal-void
    sudo xbps-install -R hostdir/binpkgs xdg-desktop-portal-void

It depends on `grim slurp yazi foot`, so one install pulls
everything needed. `desktop-file-utils` is optional -- see below.

## Configuration

Copy `config.sample` to `~/.config/xdg-desktop-portal-void/config`. Every key
has a working default except `[openuri]`, which starts empty — **set a browser
there or links will not open.**

Commands are whitespace-split into an argv vector and executed directly. There
is no shell, so paths cannot inject anything; the flip side is that a literal
path inside a template cannot contain spaces. Substituted values (`%out%`,
`%path%`, `%u`) are byte-exact and may contain anything, including bytes that
are not valid UTF-8.

## Routing

`~/.config/xdg-desktop-portal/sway-portals.conf`:

    [preferred]
    default=*
    org.freedesktop.impl.portal.Screenshot=void
    org.freedesktop.impl.portal.FileChooser=void
    org.freedesktop.impl.portal.AppChooser=void
    org.freedesktop.impl.portal.Access=void
    org.freedesktop.impl.portal.ScreenCast=wlr

Then `pkill xdg-desktop-portal` to reload.

## Differences from the backends this replaces

* `SaveFiles` is implemented. termfilechooser omits it, so "save all
  attachments" flows fail outright.
* URIs are percent-encoded. termfilechooser concatenates `"file://"` onto the
  raw path, so any name with a space, `#`, `?` or `%` produces a broken URI.
* Pickers are spawned as argv vectors. termfilechooser interpolates paths into
  a string passed to `system(3)`.
* Each request gets its own handoff file instead of a fixed
  `/tmp/termfilechooser.portal` that concurrent requests race over, and
  screenshots get unique names instead of a fixed `/tmp/out.png`.
* `Request.Close()` actually aborts the work and kills the child process.
* Cancelling returns response `1`, not a D-Bus error. The C backends return
  `-1`, making xdg-desktop-portal log a failure for an ordinary outcome.
* Screenshot interface v3: `AvailableTargets` and the `target` option, with
  Window and ActiveWindow resolved from sway's tree. wlr is stuck on v1.
* Capabilities are advertised honestly — `AvailableTargets` only claims Area
  and Window when `slurp` and `swaymsg` are actually present.

## Testing notes

`Print` takes a file descriptor, which neither `busctl` nor `gdbus` can send.
Use the bundled client:

    cargo run --release --example print-client -- file.pdf n-copies=2
    cargo run --release --example print-client -- --bad-token file.pdf



Use `busctl`, not `gdbus`, when a call involves byte arrays. **`gdbus`
corrupts every `b'...'` bytestring in an array except the last** — verified
against `dbus-monitor`, which sees the same garbage on the wire. This affects
the `files` option of `SaveFiles` and will make a correct backend look broken.

    busctl --user call org.freedesktop.impl.portal.desktop.void \
      /org/freedesktop/portal/desktop \
      org.freedesktop.impl.portal.FileChooser SaveFiles osssa{sv} \
      /req t "" Save 1 files v aay 1 5 a 46 116 120 116

To exercise the whole stack without disturbing a running session, start a
private bus with only this backend visible:

    dbus-run-session -- sh -c '
      export XDG_DESKTOP_PORTAL_DIR=$HOME/.local/share/xdg-desktop-portal/portals
      xdg-desktop-portal-void -l DEBUG &
      /usr/libexec/xdg-desktop-portal -v &
      sleep 3; ...'
