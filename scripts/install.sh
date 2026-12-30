#!/usr/bin/env bash
#
# Install the hypr-osd elements as user-level applications (no root required).
#
# Installs, per element:
#   - binary -> ~/.local/bin/<element>
#   - config -> ~/.config/hypr-osd/<element>.conf (a commented template, only
#               written when the file does not exist yet)
#
# The desktop's palette (~/.config/hypr-osd/theme.css) is installed the same way:
# it is the single source of truth for every colour in this theme, and every
# element reads it at start-up.
#
# An element that is already running is stopped and started again at the end:
# every element reads its binary, its config and the palette exactly once, at
# start-up, so a re-install that left a running process alone would leave the
# session on the old code and the old settings until the next login.
#
# On Hyprland it also wires up the compositor side (Wayland cannot be driven from
# inside an app):
#   - ~/.config/hypr/osd.lua            the bar, autostart, keys, layer rule
#   - a `require("osd")` line in ~/.config/hypr/hyprland.lua
#   - waybar is taken out of the autostart (see --keep-waybar), because the bar
#     in this repository replaces it
#   - swaync is taken out of the autostart (see --keep-swaync), because
#     `hypr-osd-notify` owns org.freedesktop.Notifications now - only one
#     process can, and the collection draws its own preview and centre
#   - the launcher takes over SUPER + SPACE from linux-launchpad, whose
#     `require("launchpad")` line is commented out (see --keep-launchpad); the
#     applications panel is the old launcher's *main window*, and is opened by
#     the button at the bar's left end
#   - ~/.config/hypr/hyprlock.conf      the lock screen, generated from
#                                       theme.css and hypr-osd/lock.conf when
#                                       hyprlock is there
#   - ~/.config/hypr/hypridle.conf      idle timers, when hypridle is there
#
# Usage:
#   ./scripts/install.sh                    # build + install (+ Hyprland setup)
#   ./scripts/install.sh --no-hyprland      # skip the Hyprland integration
#   ./scripts/install.sh --take-over-keys   # comment out the old wpctl keybinds
#   ./scripts/install.sh --keep-waybar      # leave the old bar running alongside
#   ./scripts/install.sh --keep-launchpad   # leave the old SUPER + SPACE binding
#   ./scripts/install.sh --keep-swaync      # leave swaync owning notifications
#
set -euo pipefail

cd "$(dirname "$0")/.."

# The elements this script installs. Add an element here (and to osd.lua) when
# the collection grows. Order is only the order they are reported in.
ELEMENTS=(hypr-osd-bar hypr-osd-island hypr-osd-notify hypr-osd-stats hypr-osd-bluetooth hypr-osd-volume hypr-osd-media hypr-osd-session hypr-osd-switcher hypr-osd-overview hypr-osd-launcher hypr-osd-apps hypr-osd-settings hypr-osd-energy)

# The pids of `$1` if it is running, nothing otherwise. Every element is a
# long-lived process (the bar and the card daemons sit in the background for the
# whole session), so "is it up?" is a question about the process table.
#
# `-f` because `pgrep -x` only matches the 15 characters the kernel keeps of a
# process name, and half of the elements are longer than that (`hypr-osd-bar` is
# the shortest at 12; `hypr-osd-switcher` is 17). The pattern matches both the
# absolute path the autostart uses and the bare name a hand-started element has,
# and it cannot match a longer name by accident because of the closing anchor.
# pgrep never reports itself, so the pattern in this function's own command line
# is harmless.
element_pids() {
  pgrep -f "(^|[/ ])$1( |$)" 2>/dev/null || true
}

SKIP_HYPRLAND=0
TAKE_OVER_KEYS=0
KEEP_WAYBAR=0
KEEP_LAUNCHPAD=0
KEEP_SWAYNC=0
for arg in "$@"; do
  case "$arg" in
    --no-hyprland) SKIP_HYPRLAND=1 ;;
    --take-over-keys) TAKE_OVER_KEYS=1 ;;
    --keep-waybar) KEEP_WAYBAR=1 ;;
    --keep-launchpad) KEEP_LAUNCHPAD=1 ;;
    --keep-swaync) KEEP_SWAYNC=1 ;;
    # Print the comment block at the top (everything above the first line of code)
    # rather than a fixed line range, which would go stale the moment a comment
    # is added - as it just did.
    -h|--help) awk 'NR > 1 && /^set -euo pipefail$/ { exit } NR > 1' "$0"; exit 0 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
HYPR_DIR="$CONFIG_HOME/hypr"
OSD_CONFIG_DIR="$CONFIG_HOME/hypr-osd"

# ---------------------------------------------------------------------------
# Preflight: fail with the exact fix instead of a cryptic pkg-config error
# ---------------------------------------------------------------------------
missing=()
command -v cargo >/dev/null || missing+=("cargo (Rust toolchain)")
if command -v pkg-config >/dev/null; then
  pkg-config --exists gtk4 || missing+=("pkg-config: gtk4")
  pkg-config --exists gtk4-layer-shell-0 || pkg-config --exists gtk4-layer-shell \
    || missing+=("pkg-config: gtk4-layer-shell-0")
else
  missing+=("pkg-config")
fi

if [ "${#missing[@]}" -gt 0 ]; then
  {
    echo "ERROR: missing build dependencies:"
    printf '  - %s\n' "${missing[@]}"
    echo
    echo "On CachyOS/Arch:"
    echo "  sudo pacman -S --needed base-devel pkgconf gtk4 gtk4-layer-shell"
    echo "  sudo pacman -S --needed rust        # if the toolchain is missing"
  } >&2
  exit 1
fi

command -v wpctl >/dev/null || {
  echo "WARNING: wpctl not found - the volume card and the bar's volume pill read" >&2
  echo "         and write the sink through it, so install PipeWire/WirePlumber." >&2
}

# The bar reads the system directly, and reports what it cannot read by leaving a
# pill out. These are the tools whose absence costs a pill or two, not the whole
# bar - so they are reported, never required.
for tool in iw playerctl swaync-client busctl hyprctl powerprofilesctl; do
  command -v "$tool" >/dev/null || {
    case "$tool" in
      iw) echo "WARNING: iw not found - the bar's network pill stays hidden." >&2 ;;
      playerctl) echo "WARNING: playerctl not found - no media pill, and the media card" >&2
                 echo "         has nothing to watch." >&2 ;;
      swaync-client) echo "WARNING: swaync-client not found - the island popup's notification" >&2
                     echo "         tile stays empty." >&2 ;;
      busctl) echo "WARNING: busctl not found - the island cannot read what the" >&2
              echo "         notifications say (it needs systemd 257 or later for" >&2
              echo "         `busctl monitor --json=`), so the tile shows the count" >&2
              echo "         and the buttons only." >&2 ;;
      hyprctl) echo "WARNING: hyprctl not found - the bar cannot see workspaces or windows." >&2 ;;
      powerprofilesctl) echo "WARNING: powerprofilesctl not found - the energy daemon has no" >&2
                        echo "         power profile to watch, so it leaves the effects alone." >&2 ;;
    esac
  }
done

# ---------------------------------------------------------------------------
# Build and install the binaries
# ---------------------------------------------------------------------------
echo "== Building release =="
# Every element is a normal binary; there is no bundling step and no dev server.
cargo build --release

mkdir -p "$BIN_DIR"
for element in "${ELEMENTS[@]}"; do
  binary="target/release/$element"
  if [ ! -x "$binary" ]; then
    echo "ERROR: $binary was not built" >&2
    exit 1
  fi
  install -m755 "$binary" "$BIN_DIR/$element"
  echo "   -> $BIN_DIR/$element"
done

# Not an element: the lock screen's generator. The lock screen is hyprlock, not us,
# but its palette and its numbers are *generated* from the theme and from
# `~/.config/hypr-osd/lock.conf` (see `hypr_osd_core::lock`), so the thing that
# writes them has to be installed like anything else - the installer needs it
# below, and it is worth running by hand after retinting theme.css.
generator=target/release/hypr-osd-lock-vars
if [ ! -x "$generator" ]; then
  echo "ERROR: $generator was not built" >&2
  exit 1
fi
install -m755 "$generator" "$BIN_DIR/hypr-osd-lock-vars"
echo "   -> $BIN_DIR/hypr-osd-lock-vars"

# ---------------------------------------------------------------------------
# Configuration templates
# ---------------------------------------------------------------------------
echo "== Configuration =="
mkdir -p "$OSD_CONFIG_DIR"

# The palette first: every element reads it at start-up, and it is the one file
# that decides what the whole desktop looks like. It is installed like the
# element configs - only when missing - so an edit here survives a re-install.
if [ ! -f "$OSD_CONFIG_DIR/theme.css" ]; then
  install -m644 configs/theme.css "$OSD_CONFIG_DIR/theme.css"
  echo "   -> $OSD_CONFIG_DIR/theme.css (new)"
else
  echo "   -> $OSD_CONFIG_DIR/theme.css (left alone)"
fi

# The lock screen's knobs. Not an element's config: hyprlock draws the lock screen
# and is not ours, but the settings window's Lock screen page edits this file and
# `hypr-osd-lock-vars` generates ~/.config/hypr/hyprlock.conf from it (and the
# palette).
if [ ! -f "$OSD_CONFIG_DIR/lock.conf" ]; then
  cat > "$OSD_CONFIG_DIR/lock.conf" <<'EOF'
# hypr-osd lock screen - settings for ~/.config/hypr/hyprlock.conf
# (hyprland_lvmgui).
#
# hyprlock is the locker, not one of this collection's binaries - but the lock
# screen wears this desktop's palette, so its whole config is generated: this
# file and ~/.config/hypr-osd/theme.css become
# ~/.config/hypr/hyprlock.conf. Nothing has to be restarted for a change to take
# effect, because hyprlock reads its config at every lock.
#
#     ~/.local/bin/hypr-osd-lock-vars     # write it now
#
# Every key has a built-in default (the value written below); delete a line to
# fall back to it, or edit it here - the Lock screen page in the settings window
# is the same file, with every option hyprlock has.

# The picture behind the lock screen. Empty follows the wallpaper hyprpaper draws
# (read out of ~/.config/hypr/hyprpaper.conf), so the desktop and the lock screen
# cannot disagree; `screenshot` re-takes the live desktop at every lock instead.
wallpaper =

# The picture's blur, dim and grain. 1 is essentially untouched, 8-16 is frosted
# glass; keep blur_passes at 1 or more, because 0 skips the rest of the pipeline.
blur_passes = 1
blur_size = 1
brightness = 0.7
contrast = 1.02
vibrancy = 0.1
vibrancy_darkness = 0.1
noise = 0.004

# The sheet of dark glass behind the clock and the field, in pixels.
panel_width = 800
panel_height = 670

# No pointer on the lock screen (there is nothing there to point at); an empty
# Enter is not a wrong password, so it cannot spend one of PAM's attempts; draw
# the glass before the picture is ready; and how long a wrong password stays red.
hide_cursor = true
ignore_empty_input = true
immediate_render = true
fail_timeout = 2000
EOF
  echo "   -> $OSD_CONFIG_DIR/lock.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/lock.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/bar.conf" ]; then
  cat > "$OSD_CONFIG_DIR/bar.conf" <<'EOF'
# hypr-osd-bar - settings for the top bar (hyprland_lvmgui).
# Everything here has a built-in default (shown in the comments); delete a line
# to fall back to it. The bar reads this file once, at start-up:
#     pkill -f hypr-osd-bar && ~/.local/bin/hypr-osd-bar &
# (`-f`, because the element's name is longer than the 15 characters `pkill -x`
#  can match.)
#
# The palette is NOT here: it lives in ~/.config/hypr-osd/theme.css, which the
# bar reads at start-up and paints itself from.

# The bar's geometry, in pixels: its pills hang from the very top edge and reach
# the left and right screen edges (0 is what welds them to all three), and nothing
# is painted behind them.
height = 40
margin_top = 0
margin_x = 0

# Whether the bar reserves its strip with the compositor. On, tiled windows are
# laid out below it; off, they slide under it.
exclusive = true

# Which output the bar lives on, and *only* that one. Empty means a bar on every
# monitor, which is what a bar is for: one surface per screen, kept in step with
# the compositor's monitor list, so a screen plugged in later grows one and an
# unplugged one takes its bar away. Set a connector name (eDP-1, DP-2, ...) to
# keep the bar on a single screen.
output =

# What is *on* the bar. Every one of these is a switch on the settings window's
# Bar page (the gear in the system popup's header), and every one defaults to
# on - a part switched off is not built, not read and not drawn. They are the
# whole answer to "my bar has too much on it": a bar with only the clock and the
# status pill is four `false` lines, and nothing else has to be touched.
#
# The two handles go with their pills: hiding the player takes the island popup's
# trigger with it, and hiding the status pill takes the system popup's - so keep
# `show_status` on if the settings window is how you change all this.
show_apps = true          # the grid button that opens the applications panel
show_workspaces = true    # the row of workspace pills
show_title = true         # the focused window's application mark
show_clock = true         # the clock at the right end (time over the date)
show_media = true         # the player in the middle (and the island popup's handle)
show_notify = true        # the bell and unread count, up only while something waits
show_status = true        # link/sound/battery (and the system popup's handle)
show_tray = true          # the application indicators (off: the names are not claimed)
show_minimised = true     # the windows put away with SUPER + H
show_power = true         # the session button, between the status pill and the clock

# How many numbered workspaces the row keeps room for, so a workspace you have
# never visited is still clickable. Workspaces that exist beyond this number get
# a pill as well.
workspaces = 5

# The same for the player in the middle of the bar. It is the bar's centre child,
# so the cap is what keeps one long track from pushing the two ends apart.
media_width = 340

# The clock at the bar's right end, in strftime terms: the time on the top line
# and the date in small type under it. An empty `date_format` gives a one-line
# clock.
clock_format = %H:%M
date_format = %a, %b %d

# The battery to watch, and the mains supply that says whether it is charging.
# A battery that is not there is looked up by name prefix instead (so a renamed
# one is still found); a machine with no battery gets no battery pill.
battery = BAT1
adapter = ADP1

# The wireless interface to read, through `iw`. No such interface - or no `iw` -
# means no network pill.
network_interface = wlan0

# Tray icon size, in pixels.
tray_icon_size = 18

# The heartbeat, in milliseconds, and how often each source is read. The tick is
# the clock's resolution; the intervals are how often the slow parts of the
# status pill are refreshed.
tick_ms = 1000
volume_every_ms = 1000
network_every_ms = 5000
battery_every_ms = 30000

# How often Hyprland is re-read even with no event, and how often MPRIS is asked
# again. The Hyprland event socket and `playerctl --follow` are the real
# mechanisms; this is the safety net for one of them quietly dying.
resync_every_ms = 5000

# What the pills run. The installer substitutes absolute paths, so the bar does
# not depend on ~/.local/bin being on Hyprland's PATH.
#
# `volume_command` is the volume *element*: it owns the volume step, so a scroll
# on the status pill asks it rather than calling wpctl behind its back (and the
# card appears, which is the feedback a key press gets). If it cannot be run, the
# bar falls back to wpctl and the step is 5 %.
volume_command = __BIN_DIR__/hypr-osd-volume
session_command = __BIN_DIR__/hypr-osd-session
# The island is the notification centre too: a click on the badge (or on the
# preview) opens it on its `notify` page, and the clock's hover unfolds it.
island_command = __BIN_DIR__/hypr-osd-island
# The status pill's handle: it asks this element to open the system popup on
# hover, to toggle it on a click, and to switch the wireless radio on a right
# click.
stats_command = __BIN_DIR__/hypr-osd-stats
# The applications button at the bar's *left* end: the pointer arriving on it (or
# a click) asks this element to open the applications panel (the drawer of every
# installed application).
apps_command = __BIN_DIR__/hypr-osd-apps

# The notification preview: a notification arrives as the middle capsule
# *extending downwards* for a moment - a second row appears under the player, the
# badge and the clock, the notification fades in inside it, and both leave again.
# There is no separate popup window.
#
# `toast_ms` is how long it stays (0 turns the preview off; the badge still
# counts), `toast_fade_ms` is how long each of the two fades takes, and
# `toast_width` caps the two lines (they also never grow wider than the capsule
# they sit in, so the clock cannot be pushed aside).
toast_ms = 5000
toast_fade_ms = 220
toast_width = 280
EOF
  sed -i "s|__BIN_DIR__|$BIN_DIR|g" "$OSD_CONFIG_DIR/bar.conf"
  echo "   -> $OSD_CONFIG_DIR/bar.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/bar.conf (left alone)"
fi

# A bar.conf that was written before the applications panel existed has no
# `apps_command` in it, and the built-in default is the bare program name - which
# only works when ~/.local/bin happens to be on the bar's PATH, and a Hyprland
# started by the session manager usually does not have it. The template is never
# overwritten, so the one key the bar needs is appended here, once. Every other
# new key of this collection lives in the regenerated osd.lua or in a new
# element's own config file, which is why this repair is the only one.
if ! grep -qE '^[[:space:]]*apps_command' "$OSD_CONFIG_DIR/bar.conf"; then
  cat >> "$OSD_CONFIG_DIR/bar.conf" <<EOF

# The applications button at the bar's *left* end: the pointer arriving on it (or
# a click) asks this element to open the applications panel. (Added by the
# installer; the built-in default is the bare name, which needs ~/.local/bin on
# the bar's PATH.)
apps_command = $BIN_DIR/hypr-osd-apps
EOF
  echo "   -> $OSD_CONFIG_DIR/bar.conf (apps_command added)"
fi

if [ ! -f "$OSD_CONFIG_DIR/island.conf" ]; then
  cat > "$OSD_CONFIG_DIR/island.conf" <<'EOF'
# hypr-osd-island - settings for the desktop's homescreen: the panel that unfolds
# from the bar's middle. Read once at start-up:
#     pkill -f hypr-osd-island && ~/.local/bin/hypr-osd-island &

# Where the bar is, so the panel can hang below it - and so it knows which part
# of the screen counts as "the pointer is still on the player". These have to
# match ~/.config/hypr-osd/bar.conf: the bar tells the panel nothing, it works
# the geometry out from these numbers.
bar_height = 40
bar_margin_top = 0
bar_margin_x = 0

# The distance between the bar's bottom edge and the panel's top edge.
gap = 6

# The fallback hover strip in the bar's middle, for an `open` typed by hand.
# The bar normally measures the player pill and sends the rectangle with `open`,
# because the player is as wide as its track.
hot_width = 280

# The panel's three columns, in pixels: the rail of the island's own pages, then
# the quick tiles/player/notifications, then the calendar/system column. The
# panel's width follows from them.
rail_width = 58
left_width = 520
right_width = 250

# What the quick tiles read - the same names as bar.conf, so the bar's own pills
# and the homescreen cannot disagree about the link or the charge.
network_interface = wlan0
battery = BAT1
adapter = ADP1

# The cards the bottom row and the Wi-Fi tile hand over to. There is no
# media_command any more: the rail's Media button is a page of the island now,
# and `hypr-osd-media` is a watch-only daemon nothing has to launch.
stats_command = hypr-osd-stats
volume_command = hypr-osd-volume
bluetooth_command = hypr-osd-bluetooth
settings_command = hypr-osd-settings

# How long the pointer has to rest on the player before the panel opens, and how
# long it may be away - crossing the gap between the two, or leaving for good -
# before it closes. Both exist to keep a passing pointer from flickering it.
open_delay_ms = 120
close_delay_ms = 300

# How often the pointer is sampled, in milliseconds. Only while the panel
# matters: an island that is closed asks the compositor for nothing at all.
poll_ms = 50

# The clock's resolution, and how often what is playing is re-read while the
# panel is up (the progress bar needs this; `playerctl` only speaks when the
# metadata changes).
tick_ms = 1000
media_every_ms = 700

# How often the player tile re-reads the list of players it can offer a chip for
# (a row that only appears while more than one is running). Slower than the track
# on purpose: listing them forks `playerctl` a second time, and the list only
# changes when a player comes or goes.
players_every_ms = 3000

# How often the quick tiles (and the three meters) are read. Slower than the
# clock: each reading forks a tool, and none of them changes between two
# heartbeats often enough to be worth a process a second.
home_every_ms = 3000

# How often bluetooth is re-read. Much slower: `refresh` is a chain of four
# `bluetoothctl` calls, and the controller's state changes only when somebody
# presses its button.
bluetooth_every_ms = 6000

# How many notifications the notification tile lists, newest first, with the
# application's icon and what it said. The centre page (one click away) shows
# every notification the daemon holds; the tile is the glance. Zero lists none.
notification_rows = 3

# The clipboard tray - the rail's Clips page. `clipboard = true` starts a
# `wl-paste --type text --watch` follower for the session, which hands every new
# copy to this same binary (`hypr-osd-island clipboard-store`) to be appended to
# ~/.config/hypr-osd/clipboard/history.jsonl. `false` starts nothing at all and
# leaves the page empty: a machine where the clipboard must not be recorded is a
# machine somebody configured.
clipboard = true

# How many copies the history keeps, newest first. Pinned copies are extra - a
# pin is never trimmed and survives the page's Clear chip.
clipboard_limit = 40
EOF
  echo "   -> $OSD_CONFIG_DIR/island.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/island.conf (left alone)"
fi

# An island.conf written before the clipboard tray existed has no `clipboard`
# key in it - and an absent key means "the built-in default", which is `true`.
# The keys are appended anyway, so the file says what the machine does: the
# history is the one thing here a user may genuinely want to switch off, and it
# cannot be switched off by a setting nobody can see.
if ! grep -qE '^[[:space:]]*clipboard[[:space:]]*=' "$OSD_CONFIG_DIR/island.conf" 2>/dev/null; then
  cat >> "$OSD_CONFIG_DIR/island.conf" <<'EOF'

# The clipboard tray (the rail's Clips page) and how many copies it keeps.
# `false` starts no watcher and leaves the page empty. (Added by the installer.)
clipboard = true
clipboard_limit = 40
EOF
  echo "   -> island.conf: clipboard keys added"
fi

# The island used to run `swaync-client` for its notification buttons. The
# collection owns its notifications now, so the key is inert - commented out
# rather than deleted, so the old value is still readable in the file.
if grep -qE '^[[:space:]]*notifications_command' "$OSD_CONFIG_DIR/island.conf" 2>/dev/null; then
  sed -i -E '/^[[:space:]]*notifications_command/ s|^|# replaced by hypr-osd-notify: |' \
    "$OSD_CONFIG_DIR/island.conf"
  echo "   -> island.conf: notifications_command commented out (hypr-osd-notify replaced swaync)"
fi

if [ ! -f "$OSD_CONFIG_DIR/notify.conf" ]; then
  cat > "$OSD_CONFIG_DIR/notify.conf" <<'EOF'
# hypr-osd-notify - settings for the desktop's own notification daemon. This
# element owns org.freedesktop.Notifications on the session bus (swaync is taken
# out of the autostart, because only one process can own it), so every program
# that raises a notification ends up here: a row in the island's notification
# centre, a count on the bar's badge - and, on an ordinary arrival, the middle
# capsule of the bar extending for a moment to show it.
#
# The daemon itself draws *nothing*: it is a store and a switch. How long a
# notification is shown, and how it looks while it is, are the bar's business
# (toast_ms / toast_fade_ms / toast_width in bar.conf). Read once at start-up:
#     pkill -f hypr-osd-notify && ~/.local/bin/hypr-osd-notify &
#
# The verbs answer on the command line:
#     hypr-osd-notify status        # who owns the name, what is waiting
#     hypr-osd-notify dnd on|off    # do not disturb (no previews, list untouched)
#     hypr-osd-notify dismiss <id>  # one notification away
#     hypr-osd-notify clear         # all of them
#     hypr-osd-notify send <summary> [body]   # raise one of our own, for testing

# How many notifications the centre holds before the oldest is forgotten.
history_cap = 50

# Do not disturb: keep new notifications in the centre without the bar's
# preview. The long press on the badge and the centre's switch write this same
# key, so the two gestures and the settings window can never disagree. An absent
# line is "off".
#dnd = true
EOF
  echo "   -> $OSD_CONFIG_DIR/notify.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/notify.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/stats.conf" ]; then
  cat > "$OSD_CONFIG_DIR/stats.conf" <<'EOF'
# hypr-osd-stats - settings for the system popup, the card that unfolds from the
# bar's status pill. Read once at start-up:
#     pkill -f hypr-osd-stats && ~/.local/bin/hypr-osd-stats &

# Where the bar is, so the panel can hang below it and line its right edge up
# with the bar's. These have to match ~/.config/hypr-osd/bar.conf.
bar_height = 40
bar_margin_top = 0
bar_margin_x = 0

# The distance between the bar's bottom edge and the panel's top edge.
gap = 6

# How wide the fallback hover zone at the bar's right end is, in pixels. It is
# only used for an `open` that arrives without a rectangle - `hypr-osd-stats
# open` typed by hand: the bar measures its own status pill and sends that
# (`open <connector> <x> <y> <w> <h>`), so the zone is normally exactly the pill
# and never reaches the tray.
hot_width = 240

# The panel's two columns, in pixels: the machine's *load* on the left (the three
# gauges, then the two radios - the wireless link with the networks in reach, and
# bluetooth with the devices it knows), the machine's *controls* on the right,
# with the pending updates under them. The panel's width follows from them - and
# they are a floor, not a ceiling: a widget the theme will not let be narrower (a
# progress bar's trough, a slider's) wins over them, and `hypr-osd-stats status`
# prints the width the card actually came out at.
left_width = 260
right_width = 240

# How long the pointer has to rest on the pill before the panel opens, and how
# long it may be away - crossing the gap between the two, or leaving for good -
# before it closes.
open_delay_ms = 120
close_delay_ms = 300

# How often the pointer is sampled, in milliseconds. Only while the panel
# matters: a closed popup asks the compositor for nothing at all.
poll_ms = 50

# The readings that are file reads (CPU, memory, temperature, the update count)
# keep up with the heartbeat; the ones that cost a command (powerprofilesctl,
# rfkill, the backlight, the keyboard layout) are on the slower interval.
tick_ms = 1000
slow_every_ms = 5000

# The bluetooth device list, on the slowest clock of all: it costs one
# `bluetoothctl` per device, so it is re-read every few seconds *while the panel
# is open* and never at all while it is closed.
devices_every_ms = 10000

# How many device rows the list shows before it switches to a count, and how long
# the Scan button looks for devices. bluetoothctl exits by itself after that,
# which is what ends the scan.
max_devices = 5
scan_seconds = 12

# The networks in reach, on their own clock for the same reason: one `nmcli` for
# the list, one for the stored profiles and one per profile (the only way to learn
# what SSID a profile is for), so it is re-read every few seconds *while the panel
# is open* - and never while it is closed. `max_networks` is how many of them the
# tile lists before it switches to a count.
networks_every_ms = 15000
max_networks = 5

# The pending-update count, from the same cache the bar's pill uses. Stale after
# half an hour, at which point `checkupdates` runs again - in the background, in
# both programs. Leave `updates_command` empty to turn the updates tile off.
updates_every_ms = 1800000
updates_command = checkupdates

# The wireless interface the network tile reports on (and disconnects), and where
# the buttons that open something put it (btop, nmtui, pacman).
network_interface = wlan0
terminal_command = kitty

# What the gear at the right end of this panel's header runs: the settings
# window, which is a program of its own (hypr-osd-settings). The installer
# writes the absolute path, because ~/.local/bin is usually not on Hyprland's
# PATH; the bare name is the built-in default and works only when it is.
settings_command = __BIN_DIR__/hypr-osd-settings

# What the bluetooth tile's Manage chip runs: the collection's manager card
# (hypr-osd-bluetooth), the replacement for a terminal full of bluetoothctl.
bluetooth_command = __BIN_DIR__/hypr-osd-bluetooth
EOF
  sed -i "s|__BIN_DIR__|$BIN_DIR|g" "$OSD_CONFIG_DIR/stats.conf"
  echo "   -> $OSD_CONFIG_DIR/stats.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/stats.conf (left alone)"
fi

# A stats.conf that was written before the settings window existed has no
# `settings_command` in it, and the built-in default is the bare program name -
# which only works when ~/.local/bin happens to be on the popup's PATH. The
# template is never overwritten, so the one key the gear needs is appended here,
# once - the same repair `apps_command` gets above.
if ! grep -qE '^[[:space:]]*settings_command' "$OSD_CONFIG_DIR/stats.conf"; then
  cat >> "$OSD_CONFIG_DIR/stats.conf" <<EOF

# What the gear in the header runs: the settings window. (Added by the
# installer; the built-in default is the bare name, which needs ~/.local/bin on
# the popup's PATH.)
settings_command = $BIN_DIR/hypr-osd-settings
EOF
  echo "   -> $OSD_CONFIG_DIR/stats.conf (settings_command added)"
fi

# The same repair for the bluetooth tile's Manage chip, which is newer than the
# template and would otherwise fall back to the bare program name.
if ! grep -qE '^[[:space:]]*bluetooth_command' "$OSD_CONFIG_DIR/stats.conf"; then
  cat >> "$OSD_CONFIG_DIR/stats.conf" <<EOF

# What the bluetooth tile's Manage chip runs: the manager card. (Added by the
# installer; the built-in default is the bare name.)
bluetooth_command = $BIN_DIR/hypr-osd-bluetooth
EOF
  echo "   -> $OSD_CONFIG_DIR/stats.conf (bluetooth_command added)"
fi

# hypr-osd-bluetooth - the bluetooth manager, opened by the system popup's
# bluetooth tile. A card of its own because a list of devices needs room, a
# filter and a way to sit still while a pairing handshake takes half a minute.
if [ ! -f "$OSD_CONFIG_DIR/bluetooth.conf" ]; then
  cat > "$OSD_CONFIG_DIR/bluetooth.conf" <<'EOF'
# hypr-osd-bluetooth - settings for the bluetooth manager. Read once at start-up:
#     pkill -f hypr-osd-bluetooth && ~/.local/bin/hypr-osd-bluetooth &
#
# The card opens from the system popup's bluetooth tile (its Manage chip, which
# runs `bluetooth_command toggle`) and has no keybinding of its own. Everything
# below has a built-in default; delete a line to fall back to it.
#
#     hypr-osd-bluetooth status    # the controller, the devices, the state
#     hypr-osd-bluetooth show      # the card, without the popup
#     hypr-osd-bluetooth scan      # look for devices nearby and open the card
#     hypr-osd-bluetooth power off # the radio itself

# The card's width. Every row is capped to fit it - a long device name cannot
# widen the card.
width = 640

# The height of the scrolling device list, below the header and the filter. It
# does not change with the number of devices, so a scan adding one cannot make
# the card jump under the pointer.
list_height = 380

# How many devices details are read for (one `bluetoothctl info` each). Devices
# past the limit are still listed, from the cheap answer.
max_devices = 24

# How often the controller and its devices are re-read while the card is open.
# The list costs one bluetoothctl per device, so a closed card asks nothing at
# all.
devices_every_ms = 5000

# How long the Scan button looks for devices. bluetoothctl exits by itself after
# that, which is what ends the scan.
scan_seconds = 12

# Close the card after this long with no key press and no pointer movement
# (0 never closes it). This is the safety net for having walked away or locked
# the screen: a keyboard card behind a lock hears no Escape.
idle_close_ms = 120000
EOF
  echo "   -> $OSD_CONFIG_DIR/bluetooth.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/bluetooth.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/volume.conf" ]; then
  cat > "$OSD_CONFIG_DIR/volume.conf" <<'EOF'
# hypr-osd-volume - settings for the volume card (hyprland_lvmgui).
# Everything here has a built-in default (shown in the comments); delete a line
# to fall back to it. `hyprctl reload` is not needed - the daemon reads this file
# once, at start-up, so restart it to pick changes up:
#     pkill -x hypr-osd-volume && ~/.local/bin/hypr-osd-volume &

# Volume step per key press, in percent.
step_percent = 5

# The slider's ceiling, in percent of full scale. 100 means "no
# over-amplification"; raise it if you want the volume keys to go past 100 %.
max_percent = 100

# How long the card stays after the last change, in milliseconds.
duration_ms = 1400

# Whether `up` (and dragging the slider) also unmutes a muted sink. A volume key
# that changes nothing audible is the most common complaint about the stock
# keybindings, so this defaults to yes.
unmute_on_raise = true

# The card's width in pixels.
width = 340

# Distance from the bottom edge of the screen, as a fraction of the monitor's
# height: 0.12 is roughly a tenth of the way up.
bottom_margin = 0.12
EOF
  echo "   -> $OSD_CONFIG_DIR/volume.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/volume.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/media.conf" ]; then
  cat > "$OSD_CONFIG_DIR/media.conf" <<'EOF'
# hypr-osd-media - settings for the media card (hyprland_lvmgui).
# Everything here has a built-in default (shown in the comments); delete a line
# to fall back to it. Like the volume card, this file is read once at start-up:
#     pkill -x hypr-osd-media && ~/.local/bin/hypr-osd-media &

# How long the card stays after the last change, in milliseconds. Longer than
# the volume card's, because there is a title and an artist to read.
duration_ms = 4000

# Only show the card for something that is actually playing. With this off, the
# card also appears when a player loads a track while paused.
only_when_playing = true

# The card's width in pixels - cover, title, artist and the two skip buttons.
width = 400

# Distance from the bottom edge of the screen, as a fraction of the monitor's
# height.
bottom_margin = 0.12
EOF
  echo "   -> $OSD_CONFIG_DIR/media.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/media.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/session.conf" ]; then
  cat > "$OSD_CONFIG_DIR/session.conf" <<'EOF'
# hypr-osd-session - settings for the session card (hyprland_lvmgui).
# Read once at start-up:
#     pkill -f hypr-osd-session && ~/.local/bin/hypr-osd-session &
# (`-f`, because the element's name is longer than the 15 characters that
#  `pkill -x` can match.)

# How long the card stays, in milliseconds. It is a menu rather than a
# notification, so it stays longer than the other cards - and 0 keeps it up until
# an action is picked or the key is pressed again.
duration_ms = 8000

# Minimum card width in pixels. 0 lets the rows decide: they are the widest
# thing in the card, and a greyed-out "Lock" row is wider than an enabled one.
width = 0

# Distance from the bottom edge of the screen, as a fraction of the monitor's
# height.
bottom_margin = 0.12
EOF
  echo "   -> $OSD_CONFIG_DIR/session.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/session.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/switcher.conf" ]; then
  cat > "$OSD_CONFIG_DIR/switcher.conf" <<'EOF'
# hypr-osd-switcher - settings for the Alt-Tab window switcher (hyprland_lvmgui).
# Read once at start-up:
#     pkill -x hypr-osd-switcher && ~/.local/bin/hypr-osd-switcher &

# Tiles per row. The card's width follows from this and the tile width below, so
# it is the number to change for a wider or narrower grid.
columns = 5

# Width of one tile in pixels - and so how much of a window title fits in it.
tile_width = 132

# Application icon size in pixels.
icon_size = 72

# Commit the switch if no key arrives for this long, in case the Alt release was
# missed: a release that happens before the card owns the keyboard is a release
# nobody can see, and GTK cannot be asked whether a modifier is still held. 0
# turns the safety net off and leaves the decision to Escape, Enter and Tab.
idle_commit_ms = 5000
EOF
  echo "   -> $OSD_CONFIG_DIR/switcher.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/switcher.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/overview.conf" ]; then
  cat > "$OSD_CONFIG_DIR/overview.conf" <<'EOF'
# hypr-osd-overview - settings for the workspace overview (hyprland_lvmgui).
# Read once at start-up:
#     pkill -f hypr-osd-overview && ~/.local/bin/hypr-osd-overview &

# How large a tile may be, in pixels. The card solves for a tile size between the
# two: windows are drawn in their own shape, so a larger tile is also a wider
# one, and the size that fits all of them on the screen at once is the one that
# gets used. The maximum is what a single window gets; the minimum is what an
# over-full desktop is allowed to shrink to.
#
tile_min_height = 84
tile_max_height = 300

# Space between tiles, and between rows of them.
gap = 18

# Application icon size inside a tile that has no picture of its own.
icon_size = 64

# Whether to capture the windows at all. Off, the card is a workspace switcher
# drawn with application icons and titles - instant, and what to set if the
# captures are too slow or grim is not installed.
thumbnails = true

# Close the card after this long with no key press and no pointer movement over
# it, in milliseconds. The card takes the keyboard while it is up, and this is
# what makes that safe: a session lock takes the keyboard away from every other
# surface, so a card that was up when the screen locked hears nothing - not even
# the Escape that was meant for it. 0 never closes by itself.
idle_close_ms = 60000
EOF
  echo "   -> $OSD_CONFIG_DIR/overview.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/overview.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/launcher.conf" ]; then
  cat > "$OSD_CONFIG_DIR/launcher.conf" <<'EOF'
# hypr-osd-launcher - settings for the search card (SUPER + SPACE), the element
# that replaces the Tauri/Next.js launchpad. Read once at start-up:
#     pkill -f hypr-osd-launcher && ~/.local/bin/hypr-osd-launcher &
# (`-f`, because the element's name is longer than the 15 characters that
#  `pkill -x` can match.)

# The card's width in pixels. The rows inside it are full width and their text is
# ellipsised to fit, so this is the one number that decides how much of a file
# name is readable.
width = 640

# How many results the list holds. Applications and files share the slots. The
# card always reserves room for all of them - a mapped layer surface grows with
# its content but does not shrink with it, and a card that changed size under the
# pointer would be worse anyway - so this is also how tall the card is.
max_results = 7

# Application (and file-type) icon size in pixels.
icon_size = 22

# Whether files and folders are searched as well as applications. On, the card
# walks ~/Documents, ~/Downloads, ~/Desktop, ~/Pictures, ~/Music, ~/Videos,
# ~/Projects, ~/Templates and ~/Public - no index, no watcher, just a bounded
# walk on its own thread. Off, the card is an application launcher only, and no
# filesystem work happens at all.
files = true

# How long a keystroke waits before the file walk is started, in milliseconds.
# The application half answers the keystroke immediately, so this is only about
# not walking the disk once per character while you type.
debounce_ms = 120

# Close the card after this long with no key press and no pointer movement over
# it, in milliseconds. The card takes the keyboard while it is up (a layer surface
# cannot be typed into otherwise), and this is what keeps that safe: a session
# lock takes the keyboard from every other surface, so a card that was up when
# the screen locked hears nothing - not even the Escape meant for it. 0 never
# closes by itself.
idle_close_ms = 60000
EOF
  echo "   -> $OSD_CONFIG_DIR/launcher.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/launcher.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/apps.conf" ]; then
  cat > "$OSD_CONFIG_DIR/apps.conf" <<'EOF'
# hypr-osd-apps - settings for the applications panel: every application
# installed on the machine, in drawers, with the search field the launcher has.
# This is the old launchpad's *main window*, rebuilt as a card that unfolds from
# the button at the bar's left end (the Tauri/Next.js window it replaces is
# gone). Read once at start-up:
#     pkill -f hypr-osd-apps && ~/.local/bin/hypr-osd-apps &
# (`-f`, because the element's name is longer than the 15 characters that
#  `pkill -x` can match.)
#
# Without a card, the verbs answer on the command line - which is also how the
# panel is tested:
#     hypr-osd-apps status        # how many applications, which drawers, open?
#     hypr-osd-apps open          # what the bar's button runs (the pointer arrived)
#     hypr-osd-apps show          # the panel, pinned, without touching the bar
#     hypr-osd-apps drawer Pinned # open on a drawer by name (or by number)
#     hypr-osd-apps apps          # one line per application: drawer, id, name

# The panel's width in pixels, and how much of it the drawer list takes. The
# tile grid gets what is left (minus the gap between the two panes), so these
# two decide how many tiles fit in a row - the arrows and the grid both count
# them the same way. `hypr-osd-apps status` prints what it worked out.
width = 760
sidebar_width = 168

# The height of the tile pane - and therefore the height the panel settles at,
# whichever drawer you are on. Make it a whole number of tile rows
# (`rows * tile_height + (rows - 1) * tile_gap`, so 4 rows of the defaults below
# = 402), or the last row sits sliced in half at the pane's edge.
grid_height = 402

# One tile, in pixels, and the application icon inside it. The name under the
# icon gets two lines and is then ellipsised.
tile_width = 100
tile_height = 96
icon_size = 40

# Space between tiles in a row and between the rows above.
tile_gap = 6

# Where the bar is, so the panel can hang below it, line its left edge up with
# the bar's and measure its two hover zones. These have to match
# ~/.config/hypr-osd/bar.conf: the bar tells the panel nothing, it works the
# geometry out from these numbers.
bar_height = 40
bar_margin_top = 0
bar_margin_x = 0

# The distance between the bar's bottom edge and the panel's top edge.
gap = 6

# Hovering the bar's left-end button opens the panel, and moving the pointer off
# it (and off the panel) closes it again - the same gesture as the island under
# the clock and the system popup under the status pill. `hot_width` is the strip
# at the bar's left end treated as the button when `hypr-osd-apps open` is typed
# without the button's measured rectangle; the bar itself always sends it.
# `open_delay_ms` is how long the pointer rests before the panel appears, and
# `close_delay_ms` how long it may be away before it goes.
#
# Close the panel after `idle_close_ms` with no key press and no pointer movement
# over it. The panel takes the keyboard while it is up (a layer surface cannot be
# typed into otherwise), and this is what keeps that safe: a session lock takes
# the keyboard from every other surface, so a panel that was up when the screen
# locked hears nothing - not even the Escape meant for it. 0 never closes by
# itself.
hot_width = 60
open_delay_ms = 120
close_delay_ms = 300
poll_ms = 50
idle_close_ms = 60000

# Pinned applications are not here: they are a state file, not a setting -
# ~/.config/hypr-osd/apps-pinned, one application id per line, written by a
# right click on a tile. Delete the file to unpin everything.
EOF
  echo "   -> $OSD_CONFIG_DIR/apps.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/apps.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/settings.conf" ]; then
  cat > "$OSD_CONFIG_DIR/settings.conf" <<'EOF'
# hypr-osd-settings - settings for the settings window itself: every element's
# config in one card, opened by the gear at the right end of the system popup's
# header. Read once at start-up:
#     pkill -f hypr-osd-settings && ~/.local/bin/hypr-osd-settings &
#
#     hypr-osd-settings show          # the window, without the gear
#     hypr-osd-settings sections      # the pages, and what they are called
#     hypr-osd-settings keys bar      # what every key of the bar is set to
#     hypr-osd-settings status        # the pages, the files, open or closed
#
# What it writes: one line in ~/.config/hypr-osd/<element>.conf per change, in
# place, so the comments and the order of a file you have edited by hand survive.
#
# Its second tab is Hyprland itself - the compositor's own options, kept in
# ~/.config/hypr-osd/desktop.conf and read by this window as option paths
# (`general:gaps_out`). A change there is *not* a restart: the window regenerates
# ~/.config/hypr/hypr-osd-desktop.lua from that file and hands it to the running
# compositor, so it takes effect at once (see the comments in desktop.conf).

# The card's width and the height of the scrolling pane. The pane height is what
# the card settles at, whatever page is on it - a mapped layer surface grows with
# its content but does not shrink with it, so a page cannot be allowed to size the
# window.
width = 760
pane_height = 380

# The list of elements down the left side.
sidebar_width = 190

# Close the window after this long with no key press and no pointer movement over
# it, in milliseconds. The window takes the keyboard while it is up (the fields
# could not be typed into otherwise), and this is what keeps that safe: a session
# lock takes the keyboard from every other surface, so a window that was up when
# the screen locked hears nothing - not even the Escape meant for it. 0 never
# closes by itself.
idle_close_ms = 120000

# Where the elements' binaries live, for the per-page `Restart` button - a restart
# is `pkill` and the binary again, because every element reads its config once, at
# start-up. A session started by a display manager usually does not have
# ~/.local/bin on its PATH, which is why this is a path and not a program name.
# The System tab's two energy buttons ask `hypr-osd-energy` in this same
# directory; an `energy_command` key overrides where they look.
bin_dir = ~/.local/bin
EOF
  echo "   -> $OSD_CONFIG_DIR/settings.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/settings.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/energy.conf" ]; then
  cat > "$OSD_CONFIG_DIR/energy.conf" <<'EOF'
# hypr-osd-energy - the energy-saving policy: which power profile means "save
# energy", and which of the compositor's expensive effects are dropped while it is
# set. Enforced by the headless `hypr-osd-energy` daemon and edited from the
# settings window's **System** tab (the gear in the system popup's header).
#
# Read once at start-up, like every element's config:
#     pkill -f hypr-osd-energy && ~/.local/bin/hypr-osd-energy &
# (`-f`, because the element's name is longer than the 15 characters that
#  `pkill -x` can match.)
#
# Without a card, the verbs answer on the command line - which is also how it is
# tested without touching the desktop:
#     hypr-osd-energy status     # the profile, the policy, and every effect key
#     hypr-osd-energy apply      # drop the effects now and keep them off until
#                                #   `restore` (the profile no longer matters)
#     hypr-osd-energy restore    # put the remembered values back now
#     hypr-osd-energy refresh    # re-read this file and decide again
#
# Before the first effect is dropped, the values the *running compositor* has for
# those keys are read and remembered in $XDG_RUNTIME_DIR/hypr-osd-energy.state, so
# leaving the saving profile restores the machine's own config - including the
# parts of a hand-written hyprland.lua this collection knows nothing about.

# Whether the daemon acts at all. On, the effects below are dropped while the
# machine is in the trigger profile and put back when it is not; off, the daemon
# still answers its verbs but does nothing on its own.
enabled = true

# The power profile that counts as saving energy. Which profile the machine is
# actually in is set from the system popup's POWER switch (power-profiles-daemon).
profile = power-saver

# How often the profile is re-read, in milliseconds. A change here needs the
# daemon restarted (the settings window's System page has a Restart chip).
poll_ms = 4000

# Which effects to drop while energy is being saved. Each is on by default; turn
# one off to leave that effect alone. The value written while saving is Hyprland's
# own "off" for the option, and every option is also a row on the Decoration or
# Animations page of the settings window's Hyprland tab - where the value the
# machine goes back to is set.

# Animations: windows appear and move instantly instead of easing into place.
disable_animations = true
# The two dragging animations, which Hyprland keeps separate from the rest.
disable_resize_animation = true
disable_drag_animation = true
# Blur is the heaviest of the lot on an integrated chip.
disable_blur = true
# The drop shadow under windows.
disable_shadows = true
# Do not dim the windows that are not focused.
disable_dim_inactive = true
# One switch for both opacities: every window becomes fully opaque.
flatten_opacity = true
# Square the window corners off.
square_corners = true
EOF
  echo "   -> $OSD_CONFIG_DIR/energy.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/energy.conf (left alone)"
fi

if [ ! -f "$OSD_CONFIG_DIR/desktop.conf" ]; then
  cat > "$OSD_CONFIG_DIR/desktop.conf" <<'EOF'
# hypr-osd-settings, the Hyprland tab: the desktop this collection sits on, i.e.
# the compositor's own options, edited from the same window (the `Hypr OSD` tab
# is the elements, this one is Hyprland). A key here is an option *path*:
#
#     general:gaps_out = 20
#     decoration:rounding = 10
#     input:kb_layout = ch
#
# The value names the option the way `hyprctl getoption general:gaps_out` does, and
# the control the window draws is a switch, a spinner or a field according to the
# kind Hyprland reports for it.
#
# The keyboard rows are different in kind: a layout, a variant, a model and the
# options are *names*, and a name that is wrong is not refused by anything - the
# option is accepted, and the keyboard is then the thing that does not work. So
# those four are picked from this machine's own xkeyboard-config lists (the layout
# and the variants with their descriptions; the variants are the ones of the
# layout in force). `hypr-osd-settings choices input` prints what a page offers.
#
# The Display page is different again: its rows are the *connected outputs*, read
# from `hyprctl monitors` when the page is drawn, and a key there is a field
# qualified by the output -
#
#     monitor:eDP-1:mode = 2736x1824@59.96
#     monitor:eDP-1:scale = 2
#     monitor:DP-1:position = 1368x0
#
# - which the window turns into one `hl.monitor({...})` call per output. A monitor
# rule replaces *everything* known about that output, so a field the file does not
# set is filled from what the monitor is doing at the moment (or from Hyprland's
# default, for an output that is not plugged in). An output with no key at all is
# left completely alone.
#
# A change is *live*: the window rewrites this file, regenerates
# ~/.config/hypr/hypr-osd-desktop.lua from it (one `hl.config({...})` holding only
# the options you have set, then one `hl.monitor({...})` per configured output)
# and hands that file to the compositor with
#     hyprctl eval 'dofile("/home/USER/.config/hypr/hypr-osd-desktop.lua")'
# which is how this Hyprland takes a runtime change - `hyprctl keyword` is
# refused by its Lua parser. ~/.config/hypr/osd.lua loads that same generated file
# at login, so a setting here is part of the session's config and survives a
# reboot; your own hyprland.lua is never rewritten.
#
# A line *removed* (the ↺ in the window) means "leave this option alone": the
# value your own config sets is the one that is used from the next login, and
# nothing here overrides it in the meantime either.
#
# Every page and every key, with what each one is worth right now:
#     hypr-osd-settings sections            # the two tabs, and their pages
#     hypr-osd-settings keys general        # one page's options, set or default
#     hypr-osd-settings keys display        # every output, field by field
#     hypr-osd-settings status              # the files, and the last apply
#
# e.g.
# general:gaps_in = 5
# general:border_size = 2
# decoration:blur:enabled = true
# input:kb_layout = ch
# input:kb_variant = de
# monitor:eDP-1:scale = 2
EOF
  echo "   -> $OSD_CONFIG_DIR/desktop.conf (new)"
else
  echo "   -> $OSD_CONFIG_DIR/desktop.conf (left alone)"
fi

# ---------------------------------------------------------------------------
# The screen locker
# ---------------------------------------------------------------------------
# hyprlock and hypridle are separate programs, and neither is a build dependency
# of the elements: without a locker the session card's Lock row simply greys out
# (and says why), and without hypridle nothing locks by itself. So report what is
# there - the config templates are written by the Hyprland step below, and only
# for the programs that exist.
echo "== Screen locker =="
locker=$(command -v hyprlock || command -v swaylock || command -v gtklock || true)
if [ -n "$locker" ]; then
  echo "   -> $locker (the session card can lock)"
else
  {
    echo "   ! no screen locker found (hyprlock, swaylock or gtklock)."
    echo "     The session card's Lock row stays greyed out, and its Suspend row"
    echo "     will not lock the screen first. On CachyOS/Arch:"
    echo "       sudo pacman -S hyprlock"
    echo "     A locker installed later is picked up the next time the card is"
    echo "     shown - the daemon does not need a restart."
  } >&2
fi

if command -v hypridle >/dev/null; then
  echo "   -> hypridle (locks on idle and before sleep)"
else
  {
    echo "   ! hypridle is not installed, so nothing locks by itself and a"
    echo "     suspend does not lock the screen first (unless the session card is"
    echo "     what suspends). Install it with: sudo pacman -S hypridle"
  } >&2
fi

# ---------------------------------------------------------------------------
# The hardware power key
# ---------------------------------------------------------------------------
# systemd-logind handles the power key itself unless it is told not to, and it
# may consume the event before any compositor binding runs. Report the current
# setting rather than change it: it lives in /etc and needs root.
logind_power_key() {
  value=""
  for file in /usr/lib/systemd/logind.conf /usr/lib/systemd/logind.conf.d/*.conf \
              /run/systemd/logind.conf.d/*.conf /etc/systemd/logind.conf \
              /etc/systemd/logind.conf.d/*.conf; do
    [ -f "$file" ] || continue
    line=$(grep -hE '^[[:space:]]*HandlePowerKey[[:space:]]*=' "$file" 2>/dev/null | tail -1)
    [ -n "$line" ] && value=$(printf '%s' "${line#*=}" | tr -d '[:space:]')
  done
  printf '%s' "${value:-poweroff}"
}

power_key=$(logind_power_key)
if [ "$power_key" != "ignore" ]; then
  {
    echo
    echo "   ! systemd-logind acts on the power key itself (HandlePowerKey=$power_key),"
    echo "     so the power button will '$power_key' and may never reach Hyprland."
    echo "     To hand the key to the session card, as root:"
    echo "       printf '[Login]\\nHandlePowerKey=ignore\\n' | sudo tee /etc/systemd/logind.conf.d/10-power-key.conf"
    echo "       sudo systemctl restart systemd-logind    # or just reboot"
    echo "     (SUPER + SHIFT + L shows the card either way.)"
  } >&2
fi

# ---------------------------------------------------------------------------
# Hyprland integration
# ---------------------------------------------------------------------------
hypr_installed=0

if [ "$SKIP_HYPRLAND" -eq 1 ]; then
  echo "== Skipping Hyprland integration (--no-hyprland) =="
elif [ -d "$HYPR_DIR" ]; then
  echo "== Installing Hyprland integration =="
  if [ ! -f "$HYPR_DIR/hyprland.lua" ]; then
    # Pre-0.55 config (hyprland.conf / hyprlang): the Lua API does not exist
    # there, so print the equivalent lines instead of writing a file Hyprland
    # would never load.
    echo "   ! $HYPR_DIR/hyprland.lua not found - looks like a hyprlang" >&2
    echo "     (Hyprland <= 0.54) config. Add this to it manually:" >&2
    echo "       exec-once = $BIN_DIR/hypr-osd-volume" >&2
    echo "       bindl = , XF86AudioRaiseVolume, exec, $BIN_DIR/hypr-osd-volume up" >&2
    echo "       bindl = , XF86AudioLowerVolume, exec, $BIN_DIR/hypr-osd-volume down" >&2
    echo "       bindl = , XF86AudioMute, exec, $BIN_DIR/hypr-osd-volume toggle" >&2
    echo "       layerrule = ignorealpha 0.2, hypr-osd" >&2
  else
    sed -e "s|@BAR_OSD_BIN@|$BIN_DIR/hypr-osd-bar|g" \
      -e "s|@ISLAND_OSD_BIN@|$BIN_DIR/hypr-osd-island|g" \
      -e "s|@NOTIFY_OSD_BIN@|$BIN_DIR/hypr-osd-notify|g" \
      -e "s|@STATS_OSD_BIN@|$BIN_DIR/hypr-osd-stats|g" \
      -e "s|@BLUETOOTH_OSD_BIN@|$BIN_DIR/hypr-osd-bluetooth|g" \
      -e "s|@VOLUME_OSD_BIN@|$BIN_DIR/hypr-osd-volume|g" \
      -e "s|@MEDIA_OSD_BIN@|$BIN_DIR/hypr-osd-media|g" \
      -e "s|@SESSION_OSD_BIN@|$BIN_DIR/hypr-osd-session|g" \
      -e "s|@SWITCHER_OSD_BIN@|$BIN_DIR/hypr-osd-switcher|g" \
      -e "s|@OVERVIEW_OSD_BIN@|$BIN_DIR/hypr-osd-overview|g" \
      -e "s|@LAUNCHER_OSD_BIN@|$BIN_DIR/hypr-osd-launcher|g" \
      -e "s|@APPS_OSD_BIN@|$BIN_DIR/hypr-osd-apps|g" \
      -e "s|@SETTINGS_OSD_BIN@|$BIN_DIR/hypr-osd-settings|g" \
      -e "s|@ENERGY_OSD_BIN@|$BIN_DIR/hypr-osd-energy|g" \
      -e "s|@DESKTOP_OSD_LUA@|$HYPR_DIR/hypr-osd-desktop.lua|g" \
      scripts/hyprland/osd.lua > "$HYPR_DIR/osd.lua"
    echo "   -> $HYPR_DIR/osd.lua"

    if grep -q 'require("osd")' "$HYPR_DIR/hyprland.lua"; then
      echo "   -> require(\"osd\") already present in hyprland.lua"
    else
      cp -n "$HYPR_DIR/hyprland.lua" "$HYPR_DIR/hyprland.lua.bak" 2>/dev/null || true
      cat >> "$HYPR_DIR/hyprland.lua" <<'EOF'

-- hypr-osd: volume keys, autostart and the layer rule for the OSDs.
-- Installed by hyprland_lvmgui/scripts/install.sh; edit osd.lua instead.
require("osd")
EOF
      echo "   -> require(\"osd\") appended to hyprland.lua (backup: hyprland.lua.bak)"
    fi

    # -----------------------------------------------------------------------
    # The old bar
    # -----------------------------------------------------------------------
    # `hypr-osd-bar` replaces waybar on this desktop, and the two of them cannot
    # share the top of the screen: both reserve an exclusive zone there, both
    # draw a full-width surface, and the palette used to be read out of waybar's
    # own stylesheet. So the autostart line goes - along with the two GTK
    # processes that existed only to expand a waybar pill on hover.
    #
    # The lines are *commented out* rather than deleted, and the file is backed
    # up first: this is the user's own config, and an installer that rewrites it
    # with no way back is not one you run twice.
    if [ "$KEEP_WAYBAR" -eq 1 ]; then
      echo "   -> waybar left where it is (--keep-waybar)"
    elif grep -qE '^[[:space:]]*hl\.exec_cmd\("[^"]*waybar' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
      cp -n "$HYPR_DIR/hyprland.lua" "$HYPR_DIR/hyprland.lua.bak-waybar" 2>/dev/null || true
      sed -i -E '/^[[:space:]]*hl\.exec_cmd\("[^"]*waybar/ s|^|-- replaced by hypr-osd-bar: |' \
        "$HYPR_DIR/hyprland.lua"
      echo "   -> waybar autostart commented out (backup: hyprland.lua.bak-waybar)"
      # And stop it now, so the change is visible in this session rather than the
      # next one. The panels go with it: they watch the pointer for a pill that
      # no longer exists.
      pkill -x waybar 2>/dev/null || true
      pkill -f waybar/scripts/island_panel.py 2>/dev/null || true
      pkill -f waybar/scripts/stats_panel.py 2>/dev/null || true
      echo "   -> waybar and its two hover panels stopped"
    else
      echo "   -> no waybar autostart found in hyprland.lua"
    fi

    # -----------------------------------------------------------------------
    # The old launcher
    # -----------------------------------------------------------------------
    # `hypr-osd-launcher` takes over SUPER + SPACE, which the Tauri launcher
    # (linux-launchpad) had first. Both `require`s would bind the key, and one
    # press would open *two* search bars on top of each other - so the line is
    # commented out.
    #
    # Commented out rather than deleted, and the launcher itself is left alone:
    # this is the user's config, the app stays installed and its launchpad.lua is
    # untouched, so removing the comment is all it takes to go back.
    if [ "$KEEP_LAUNCHPAD" -eq 1 ]; then
      echo "   -> launchpad left where it is (--keep-launchpad)"
      {
        echo "   ! both launchpad.lua and osd.lua bind SUPER + SPACE now: one of"
        echo "     the two will win, and if both fire you get two search bars."
      } >&2
    elif grep -qE '^[[:space:]]*require\("launchpad"\)' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
      cp -n "$HYPR_DIR/hyprland.lua" "$HYPR_DIR/hyprland.lua.bak-launchpad" 2>/dev/null || true
      sed -i -E '/^[[:space:]]*require\("launchpad"\)/ s|^|-- replaced by hypr-osd-launcher: |' \
        "$HYPR_DIR/hyprland.lua"
      echo "   -> launchpad disabled (backup: hyprland.lua.bak-launchpad)"
      # And stop the daemon it left running, so the change is visible in this
      # session rather than the next one.
      pkill -f 'bin/launchpad --hidde[n]' 2>/dev/null || true
      echo "   -> the running launchpad daemon was stopped"
    else
      echo "   -> no require(\"launchpad\") found in hyprland.lua"
    fi

    # Launchpad's in-app "Launch on startup" toggle writes its *own* XDG autostart
    # entry, which a systemd session turns into a user unit - so the daemon can
    # come back at login even with the `require` gone. It is launchpad's own file,
    # so it is reported rather than edited.
    if [ -f "$CONFIG_HOME/autostart/launchpad.desktop" ]; then
      {
        echo "   ! $CONFIG_HOME/autostart/launchpad.desktop still starts the old"
        echo "     launcher at login (its in-app \"Launch on startup\" toggle wrote"
        echo "     it). To let the new one have the key to itself:"
        echo "       rm $CONFIG_HOME/autostart/launchpad.desktop"
      } >&2
    fi

    # -----------------------------------------------------------------------
    # The old notification daemon
    # -----------------------------------------------------------------------
    # Only one process can own org.freedesktop.Notifications, and
    # `hypr-osd-notify` is the collection's own: it is the store the bar's middle
    # badge, the bar's preview and the island's centre page all read. Left
    # running, swaync would keep the name and every notification would go to a
    # GUI that is no longer part of the desktop.
    #
    # Commented out rather than deleted (the package stays installed, so removing
    # the comment brings it back), and the systemd unit - if a session enabled it
    # - is stopped for this session and masked from the next one.
    if [ "$KEEP_SWAYNC" -eq 1 ]; then
      echo "   -> swaync left where it is (--keep-swaync)"
      {
        echo "   ! both swaync and hypr-osd-notify want org.freedesktop.Notifications:"
        echo "     one of them will get it, and the other's notifications never appear."
      } >&2
    else
      if grep -qE '^[[:space:]]*hl\.exec_cmd\("[^"]*swaync' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
        cp -n "$HYPR_DIR/hyprland.lua" "$HYPR_DIR/hyprland.lua.bak-swaync" 2>/dev/null || true
        sed -i -E '/^[[:space:]]*hl\.exec_cmd\("[^"]*swaync/ s|^|-- replaced by hypr-osd-notify: |' \
          "$HYPR_DIR/hyprland.lua"
        echo "   -> swaync autostart commented out (backup: hyprland.lua.bak-swaync)"
      else
        echo "   -> no swaync autostart found in hyprland.lua"
      fi
      # A unit a previous session enabled would start it again at the next login.
      if systemctl --user cat swaync.service >/dev/null 2>&1; then
        systemctl --user disable --now swaync.service >/dev/null 2>&1 || true
        echo "   -> swaync.service disabled (it was installed as a user unit)"
      fi
      pkill -x swaync 2>/dev/null || true
      pkill -f 'swaync-clien[t]' 2>/dev/null || true
      echo "   -> swaync and its client stopped"
      # Start ours now, so the session is not left for the rest of the day with
      # nothing owning the notification name. The autostart above does this at
      # the next login; this is the same command, once.
      if [ -x "$BIN_DIR/hypr-osd-notify" ]; then
        setsid "$BIN_DIR/hypr-osd-notify" >/dev/null 2>&1 &
        echo "   -> hypr-osd-notify started (it owns the notification name now)"
      fi
    fi

    # The bar and the island used to run `swaync-client` for the notification
    # buttons. That key is inert now - commented out rather than deleted, so the
    # old value is still readable in the file.
    for conf in "$OSD_CONFIG_DIR/bar.conf" "$OSD_CONFIG_DIR/island.conf"; do
      if grep -qE '^[[:space:]]*notifications_command' "$conf" 2>/dev/null; then
        sed -i -E '/^[[:space:]]*notifications_command/ s|^|# replaced by hypr-osd-notify: |' "$conf"
        echo "   -> $(basename "$conf"): notifications_command commented out"
      fi
    done

    # The desktop's background, its lock screen and the idle timers. All three
    # configs belong to their own programs and are only written when missing -
    # they are meant to be edited, and re-running the installer must not undo
    # that.
    if command -v hyprpaper >/dev/null; then
      if [ ! -f "$HYPR_DIR/hyprpaper.conf" ]; then
        install -m644 configs/hyprpaper.conf "$HYPR_DIR/hyprpaper.conf"
        echo "   -> $HYPR_DIR/hyprpaper.conf (new)"
      else
        echo "   -> $HYPR_DIR/hyprpaper.conf (left alone)"
      fi
    fi

    if command -v hyprlock >/dev/null; then
      # The lock screen is generated, not shipped: `hypr-osd-lock-vars` writes the
      # whole of `hyprlock.conf` from `~/.config/hypr-osd/lock.conf` and the
      # palette (hyprlock cannot read CSS). A hand-written file from before that
      # is backed up once, because the generated one replaces it - the settings
      # window's Lock screen page is the way in now.
      if [ -f "$HYPR_DIR/hyprlock.conf" ] \
        && ! head -n 1 "$HYPR_DIR/hyprlock.conf" | grep -q 'GENERATED FILE'; then
        cp "$HYPR_DIR/hyprlock.conf" "$HYPR_DIR/hyprlock.conf.bak-handwritten"
        echo "   -> $HYPR_DIR/hyprlock.conf backed up (hyprlock.conf.bak-handwritten)"
      fi

      if "$BIN_DIR/hypr-osd-lock-vars" >/dev/null; then
        echo "   -> $HYPR_DIR/hyprlock.conf (generated from the theme and lock.conf)"
      else
        echo "   ! the lock screen could not be written" >&2
      fi

      # A lock screen that does not parse is worse than none: hyprlock ignores
      # bad options instead of refusing to run, so a typo would be invisible
      # until it mattered. Point it at a display that does not exist - it reads
      # the config first and prints errors with line numbers, then fails to
      # connect, so it cannot lock the session it is being checked from.
      config_errors=$(WAYLAND_DISPLAY=hypr-osd-install-check \
        hyprlock --config "$HYPR_DIR/hyprlock.conf" -v 2>&1 \
        | grep -c "Config error" || true)
      if [ "${config_errors:-0}" -gt 0 ]; then
        echo "   ! hyprlock reported ${config_errors} config error(s). Check with:" >&2
        echo "       hyprlock --config $HYPR_DIR/hyprlock.conf -v" >&2
      fi
    fi

    if command -v hypridle >/dev/null; then
      if [ ! -f "$HYPR_DIR/hypridle.conf" ]; then
        install -m644 configs/hypridle.conf "$HYPR_DIR/hypridle.conf"
        echo "   -> $HYPR_DIR/hypridle.conf (new)"
      else
        echo "   -> $HYPR_DIR/hypridle.conf (left alone)"
      fi
    fi

    # The keys osd.lua adds - the session card's, the lock's and the tray's - have
    # to be free. Only report those: the volume keys are *deliberately* taken over
    # (below), while a key the user already bound would simply be replaced -
    # silently losing a binding is worth a warning.
    if grep -qE 'SHIFT \+ L"' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
      {
        echo "   ! hyprland.lua already binds SUPER + SHIFT + L (the session card's"
        echo "     key): one of the two will win. Change one of them."
      } >&2
    fi

    if grep -qE 'SUPER \+ L' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
      {
        echo "   ! hyprland.lua already binds SUPER + L (the lock key osd.lua"
        echo "     adds): one of the two will win. Change one of them."
      } >&2
    fi

    # The tray's two keys are the bar's: SUPER + H puts the focused window away
    # and SUPER + SHIFT + H brings the last one back. Same warning as above - a
    # binding that is silently replaced is worth a line on the way past.
    if grep -qE 'SUPER \+ (SHIFT \+ )?H' "$HYPR_DIR/hyprland.lua" 2>/dev/null; then
      {
        echo "   ! hyprland.lua already binds SUPER + H or SUPER + SHIFT + H (the"
        echo "     tray's put-away keys): one of the two will win. Change one."
      } >&2
    fi

    # The OSD owns the volume step, so these keys must not also run wpctl.
    # Without this, every press would move the volume twice.
    conflicts=$(grep -nE '^[[:space:]]*hl\.bind\("XF86Audio(RaiseVolume|LowerVolume|Mute)"' \
      "$HYPR_DIR/hyprland.lua" 2>/dev/null | grep 'DEFAULT_AUDIO_SINK' || true)
    if [ -n "$conflicts" ]; then
      if [ "$TAKE_OVER_KEYS" -eq 1 ]; then
        cp -n "$HYPR_DIR/hyprland.lua" "$HYPR_DIR/hyprland.lua.bak-osd" 2>/dev/null || true
        sed -i -E \
          '/^[[:space:]]*hl\.bind\("XF86Audio(RaiseVolume|LowerVolume|Mute)".*DEFAULT_AUDIO_SINK/ s/^/-- taken over by osd.lua: /' \
          "$HYPR_DIR/hyprland.lua"
        echo "   -> old volume keybinds commented out (backup: hyprland.lua.bak-osd)"
      else
        {
          echo "   ! hyprland.lua still binds the volume keys with wpctl:"
          printf '       %s\n' "$conflicts"
          echo "     osd.lua now owns them, and wpctl would step the volume a"
          echo "     second time per press. Remove those lines, or re-run with:"
          echo "       ./scripts/install.sh --take-over-keys"
        } >&2
      fi
    fi

    if [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] && command -v hyprctl >/dev/null; then
      echo "   -> hyprctl reload"
      hyprctl reload >/dev/null || true
    fi
    hypr_installed=1
  fi
else
  echo "== No ~/.config/hypr - skipping Hyprland integration =="
fi

# ---------------------------------------------------------------------------
# Restart the elements that were already running
# ---------------------------------------------------------------------------
# The binaries have just been replaced and the config files repaired, and every
# element reads all three of those - binary, config, palette - exactly once, at
# start-up. So a re-install that left the running processes alone would leave
# the session on the old code and the old settings until the next login, which
# is the "I installed it but nothing changed" state this step exists to avoid.
#
# Only the elements that are up are started again: this is a re-install, not a
# session start, and bringing up a card the user never had is not its business.
echo "== Restarting the running elements =="
running=()
for element in "${ELEMENTS[@]}"; do
  if [ -n "$(element_pids "$element")" ]; then
    running+=("$element")
  fi
done

if [ "${#running[@]}" -eq 0 ]; then
  echo "   -> nothing was running"
elif [ -z "${WAYLAND_DISPLAY:-}" ] || [ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]; then
  # A GTK layer surface draws on the compositor it was started against, and this
  # script is often run from a TTY as well. Killing the bar there would leave
  # nothing in its place, so the running elements are left alone - and said so.
  {
    echo "   ! no Hyprland session in this shell (WAYLAND_DISPLAY or"
    echo "     HYPRLAND_INSTANCE_SIGNATURE is unset), so nothing was restarted:"
    printf '       %s\n' "${running[@]}"
    echo "     They keep the old binary until they are restarted from the session"
    echo "     (or until the next login)."
  } >&2
else
  # Stop them first, then start them: a new element must not come up while the
  # process it replaces is still on its way out.
  for element in "${running[@]}"; do
    pids=$(element_pids "$element")
    kill $pids 2>/dev/null || true

    # Wait for it to actually leave before starting the new one: an element is
    # single-instance over D-Bus, so an invocation that arrives while the old
    # process still owns the name is *forwarded to it* and exits - which would
    # leave the session on the old binary with no new one.
    for _ in $(seq 1 50); do
      if [ -z "$(element_pids "$element")" ]; then
        break
      fi
      sleep 0.1
    done

    # A process that ignored TERM would otherwise keep the old binary for the
    # rest of the session. SIGKILL cannot be ignored.
    pids=$(element_pids "$element")
    if [ -n "$pids" ]; then
      kill -KILL $pids 2>/dev/null || true
      sleep 0.1
    fi
    echo "   -> $element stopped"
  done

  for element in "${running[@]}"; do
    # No verb: every element waits for one when started bare (the bar paints
    # itself, the cards wait for a key or a click). `setsid` so the new process
    # outlives this script, whose shell is about to exit.
    #
    # The bar is the StatusNotifier host, and an indicator registers when *it*
    # starts - so restarting the bar empties its tray until those indicators are
    # restarted (it fills back in as they do; there is nothing to do here).
    setsid "$BIN_DIR/$element" >/dev/null 2>&1 < /dev/null &

    # A card that crashed on start-up (a bad config line, no compositor in this
    # shell) must not be reported as a restart: wait for the process to appear
    # and say so when it never does.
    for _ in $(seq 1 20); do
      if [ -n "$(element_pids "$element")" ]; then
        break
      fi
      sleep 0.1
    done
    if [ -n "$(element_pids "$element")" ]; then
      echo "   -> $element restarted"
    else
      echo "   ! $element did not come back up - run '$BIN_DIR/$element status' to see why" >&2
    fi
  done
fi

# ---------------------------------------------------------------------------
# fish: make ~/.local/bin reachable
# ---------------------------------------------------------------------------
if [ "$BIN_DIR" = "$HOME/.local/bin" ] \
  && [ -f "$CONFIG_HOME/fish/config.fish" ] \
  && ! grep -q 'fish_add_path.*\.local/bin' "$CONFIG_HOME/fish/config.fish"; then
  echo "== Adding ~/.local/bin to fish's PATH =="
  cat >> "$CONFIG_HOME/fish/config.fish" <<EOF

# Added by the hypr-osd installer: the elements live in ~/.local/bin.
fish_add_path $BIN_DIR
EOF
  echo "   -> $CONFIG_HOME/fish/config.fish (open a new shell to pick it up)"
fi

echo

echo "✅ hypr-osd installed:"
for element in "${ELEMENTS[@]}"; do
  echo "   $element -> $BIN_DIR/$element"
done
if [ "$hypr_installed" -eq 1 ]; then
  echo
  echo "The palette lives in $OSD_CONFIG_DIR/theme.css, and the bar is on the top"
  echo "of your screen. Right now:"
  echo "   $BIN_DIR/hypr-osd-bar status          # what every pill currently reads"
  echo "   $BIN_DIR/hypr-osd-volume up           # a volume card"
  echo "   $BIN_DIR/hypr-osd-media &             # start watching for tracks"
  echo "   $BIN_DIR/hypr-osd-session toggle      # the session card"
  echo "   $BIN_DIR/hypr-osd-island show         # the clock's popup, without hovering"
  echo "   ALT + TAB                             # the window switcher"
  echo "   SUPER + SHIFT + TAB                   # every workspace, every window"
  echo "   SUPER + SPACE                         # search applications and files"
  echo "   the grid button at the bar's left     # every application, in drawers"
  echo "   the gear in the system popup's header  # every element's settings"
  echo "   $BIN_DIR/hypr-osd-apps show           # ... the panel, without the button"
  echo "   $BIN_DIR/hypr-osd-bluetooth show      # ... the bluetooth manager, too"
  echo "   $BIN_DIR/hypr-osd-settings show       # ... the settings window, too"
  echo "   $BIN_DIR/hypr-osd-energy status       # the power profile and the effects"
  echo "   SUPER + L                             # lock the screen (hyprlock)"
  echo "   $BIN_DIR/hypr-osd-lock-vars           # ... and re-cut its palette after"
  echo "                                         #     editing theme.css (or use the"
  echo "                                         #     settings window's Lock page)"
  echo "or just log out and back in."
  echo
  echo "Hover the clock in the bar for the island popup; the tray fills in as"
  echo "indicator applications start (they register with the watcher once, when"
  echo "they start - an indicator that was already running needs a restart)."
else
  echo
  echo "Run an element with a verb, e.g. '$BIN_DIR/hypr-osd-bar status', or"
  echo "start a daemon (no verb) and bind the verbs yourself."
fi
