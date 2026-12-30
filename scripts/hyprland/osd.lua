-- hypr-osd ↔ Hyprland integration
-- ---------------------------------------------------------------------------
-- Installed by scripts/install.sh and loaded from ~/.config/hypr/hyprland.lua
-- with a single line:
--
--     require("osd")
--
-- This file is the source of truth for the bar, the autostart, every
-- keybinding and the layer rule on Hyprland (>= 0.55 Lua config). Re-run the
-- installer to regenerate it after editing this template in the repository.
--
-- Nothing here is required for the elements to work: they are ordinary
-- binaries, and `hypr-osd-bar` in a terminal does exactly what the autostart
-- below does. This file is only how the compositor gets to them.

-- Absolute paths of the installed binaries. The installer substitutes the real
-- paths; `$HOME` style expansion happens in sh, not here, so they stay literal.
local bar = "@BAR_OSD_BIN@"
local island = "@ISLAND_OSD_BIN@"
local notify_osd = "@NOTIFY_OSD_BIN@"
local stats = "@STATS_OSD_BIN@"
local bluetooth_osd = "@BLUETOOTH_OSD_BIN@"
local volume_osd = "@VOLUME_OSD_BIN@"
local media_osd = "@MEDIA_OSD_BIN@"
local session_osd = "@SESSION_OSD_BIN@"
local switcher_osd = "@SWITCHER_OSD_BIN@"
local overview_osd = "@OVERVIEW_OSD_BIN@"
local launcher_osd = "@LAUNCHER_OSD_BIN@"
local apps_osd = "@APPS_OSD_BIN@"
local settings_osd = "@SETTINGS_OSD_BIN@"
local energy_osd = "@ENERGY_OSD_BIN@"

-- Start the daemons at login. The bar is visible from that moment (it is the
-- bar); the cards show nothing until they are asked to. They all sit in the
-- background (one small GTK process each) so the first key press, and the first
-- track that starts playing, have a card ready instead of paying for GTK
-- start-up. The switcher is the one that really wants this: its card has to be
-- up before you let go of Alt. Set to false to start them lazily - the first key
-- press still works, it just takes a moment longer, and a track that starts
-- before the daemon is up is missed.
local AUTOSTART = true

if AUTOSTART then
    -- `hyprland.start` runs on the first config parse of a session; a
    -- `hyprctl reload` later re-parses the config but does not re-run it
    -- (that is what makes it "once", like `exec-once`).
    hl.on("hyprland.start", function()
        -- The notification daemon comes first: it owns
        -- org.freedesktop.Notifications, which every program that raises a
        -- notification sends to, and the bar's middle badge reads its list. Up
        -- before the bar, so the first notification of the session has
        -- somewhere to go.
        hl.exec_cmd(notify_osd)
        hl.exec_cmd(bar)
        -- The island popup is a program of its own because a GTK widget cannot
        -- paint outside its own window: the panel that unfolds from the bar's
        -- clock is a second layer-shell surface. It shows nothing until the
        -- clock is hovered, which is why it can be running all the time.
        hl.exec_cmd(island)
        -- The same for the system popup, which unfolds from the bar's status
        -- pill and hangs under the bar's right end.
        hl.exec_cmd(stats)
        -- The bluetooth manager: the card the popup's bluetooth tile opens. It
        -- reads nothing until it is shown, but having it up means the first
        -- click paints at once instead of paying for GTK start-up first.
        hl.exec_cmd(bluetooth_osd)
        hl.exec_cmd(volume_osd)
        hl.exec_cmd(media_osd)
        hl.exec_cmd(session_osd)
        hl.exec_cmd(switcher_osd)
        hl.exec_cmd(overview_osd)
        -- The launcher scans the installed applications once, while nobody is
        -- waiting, so the first SUPER + SPACE draws at once instead of reading a
        -- few hundred .desktop files first. The applications panel reads the
        -- same list, and does it in the same pass-rich moment: it is a card the
        -- bar's button opens, so it has to be ready to paint on the first click.
        hl.exec_cmd(launcher_osd)
        hl.exec_cmd(apps_osd)

        -- The energy daemon watches the machine's power profile and drops the
        -- compositor's expensive effects while it is set to save (see the
        -- settings window's System tab, and ~/.config/hypr-osd/energy.conf). It
        -- is headless - it never shows a card - so it has to be running from the
        -- start, or a machine that boots into power-saver keeps its blur.
        hl.exec_cmd(energy_osd)
        -- hypridle locks on idle and before sleep (see the lock screen section
        -- below). It is optional and independent of the OSDs, so it is started
        -- only when it is installed - a missing binary is not an error here, and
        -- `sh -c` is what makes the test and the start one command (Hyprland's
        -- exec does not report a failure anywhere the user would see it).
        hl.exec_cmd("sh -c 'command -v hypridle >/dev/null 2>&1 && hypridle'")
    end)
end


-------------------
---- THE BAR ------
-------------------

-- The bar is not an OSD: it owns a layer-shell surface across the top of every
-- screen (one per monitor, kept in step with the compositor's monitor list, so
-- plugging a screen in grows a bar onto it and unplugging one takes that bar
-- away), reserves its strip with the compositor (so tiled windows start below
-- it), and is up for the whole session. Everything on it - the workspaces, the
-- focused window's title, what is playing, the tray, the system readings, the
-- link/sound/battery pill and the clock - is read and drawn by the bar itself:
-- no helper scripts, and nothing to configure here beyond starting it. Set
-- `output` in ~/.config/hypr-osd/bar.conf to put it on one screen only.
--
-- It has no keybinding of its own, with one deliberate exception: the tray's,
-- which is the only action here that needs the bar's own memory (see the tray
-- section below). Its verbs exist for scripting and for testing, and reach the
-- running bar over D-Bus:
--
--     hypr-osd-bar hide | show | toggle | refresh | status
--     hypr-osd-bar minimise | restore [n|0x…] | minimised
--
-- `status` prints what every pill currently reads and which screens the bars are
-- on, which is the fastest way to answer "why does the volume pill say 0 %" and
-- "why is there no bar on that monitor". The last three are the tray, below.
--
-- Two of its pills are *handles* for the popups: the clock unfolds the island
-- (hover), and the status pill unfolds the system popup. Both panels decide for
-- themselves when to close, which is the only way it can work - the pointer
-- leaving the pill for the panel is leaving the bar's surface, which the bar
-- never sees. See the island and the system popup sections below.
--
-- The bar is also the tray host: it owns org.kde.StatusNotifierWatcher on the
-- session bus, which is what makes application indicators visible at all. That
-- is one session-wide object with one set of icons, so exactly one of the bars
-- carries it: the screen named by `output`, else the one that had the focus when
-- the bar started. An indicator that started *before* the bar registered will
-- not appear until it is restarted (indicators register once, when they start).
--
-- Hovering the clock unfolds the island popup, and hovering the status pill
-- unfolds the system popup (see the popups section below). Nothing else about
-- the bar needs a key or a rule - the tray's key is the only exception, and it
-- is the next section.


----------------------------------------
---- THE TRAY (WINDOWS PUT AWAY) -------
----------------------------------------

-- Hyprland has no minimise. What it has is special workspaces, so that is what
-- the bar uses: SUPER + H moves the focused window onto `special:minimized`,
-- which is never toggled onto a screen. The window is out of the way, still
-- running, and the bar draws it as an icon in its tray, at the left of the
-- application indicators - a taskbar's own gesture, in the place this desktop
-- keeps small pictures that are worth a click.
--
-- A click on that icon brings the window back where it was, and SUPER + SHIFT + H
-- brings back the one put away last, which is the keyboard way to undo a press of
-- SUPER + H. Both reach the bar as verbs, because the *bar* is what keeps the
-- step: Hyprland's special workspace holds the window, not where it came from, so
-- the workspace it goes back to is remembered in the bar's own memory (and, since
-- a bar that is restarted has forgotten it, the icon says so on hover and the
-- window comes back to the workspace you are on).
--
--     hypr-osd-bar minimise        put the focused window away
--     hypr-osd-bar restore [n]     bring one back - 1 is the leftmost icon
--     hypr-osd-bar restore 0x…     ... or name the window by its address
--     hypr-osd-bar minimised       list what is put away, one per line
--
-- `hypr-osd-bar status` prints the same list among the pills. The workspace name
-- is not configurable, and only the bar knows it: `special:minimized` is what
-- keeps a put-away window out of the switcher and the overview, which offer the
-- windows you can actually switch to.
--
-- A window that already lives on a special workspace (the scratchpad, SUPER + S)
-- is refused and left alone: it is put away in the sense that matters, and moving
-- it to ours would trade one hidden workspace for another - including the way
-- back, which would lead to a workspace that is just as hidden.
hl.bind("SUPER + H", hl.dsp.exec_cmd(bar .. " minimise"), {
    description = "Tray: put this window away",
})

hl.bind("SUPER + SHIFT + H", hl.dsp.exec_cmd(bar .. " restore"), {
    description = "Tray: bring the last window back",
})


------------------------------
---- THE DESKTOP SETTINGS ----
------------------------------

-- The settings window's Hyprland tab keeps its values in
-- ~/.config/hypr-osd/desktop.conf and writes them out as Lua in the file named
-- below - one `hl.config({...})` call holding *only* the options somebody has
-- set, then one `hl.monitor({...})` call per output the Display page has been
-- given a value for. Nothing of yours is overridden by an untouched page. The
-- window hands that file to the compositor itself whenever a value changes, which
-- is what makes those settings live; this line is what makes them part of the
-- session's config, i.e. what makes them survive a login.
--
-- (The `hl.monitor` calls come after the `hl.config` one and after everything in
-- your own hyprland.lua, because this file is required last - which is what makes
-- a display configured here win over the catch-all `hl.monitor({ output = "" })`
-- rule near the top of the example config.)
--
-- `pcall`, because the file is generated: a missing one (nothing has been set
-- yet) or one this Hyprland refuses (an option it does not have) must not take
-- the rest of the config down with it. A refusal is still worth saying out loud,
-- so it goes to the compositor's log rather than nowhere - the file is loaded
-- before anybody can see a notification, and `hl.notify` does not exist.
local desktop_osd = "@DESKTOP_OSD_LUA@"
local desktop_file = io.open(desktop_osd, "r")
if desktop_file then
    desktop_file:close()
    local loaded, why = pcall(dofile, desktop_osd)
    if not loaded then
        print("hypr-osd: " .. tostring(why))
    end
end


---------------------
---- KEYBINDINGS ----
---------------------

-- The OSD owns the volume *step*, not only the display: it runs wpctl itself and
-- then shows what the sink actually reports. That means these three binds must
-- be the only ones on these keys - if hyprland.lua still has its own
-- `wpctl set-volume ...` binds, the volume moves twice per press. The installer
-- reports them, and `--take-over-keys` comments them out for you.
--
-- `locked` so they keep working on the lock screen - the volume still moves
-- there, though no card is drawn: a session lock shows nothing but the locker's
-- own surface, which is the point of it. `repeating` so holding the key keeps
-- stepping - the same options the stock binds use.
hl.bind("XF86AudioRaiseVolume", hl.dsp.exec_cmd(volume_osd .. " up"), {
    locked = true,
    repeating = true,
})

hl.bind("XF86AudioLowerVolume", hl.dsp.exec_cmd(volume_osd .. " down"), {
    locked = true,
    repeating = true,
})

hl.bind("XF86AudioMute", hl.dsp.exec_cmd(volume_osd .. " toggle"), {
    locked = true,
    repeating = true,
})

-- The microphone key (XF86AudioMicMute) is deliberately left alone: the volume
-- element is about the sink. Its `wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle`
-- bind in hyprland.lua keeps working, or can be pointed at
-- `hypr-osd-volume set-mic-toggle` once there is an element for it.


------------------------------------
---- THE POPUPS (no binds) ---------
------------------------------------

-- Two of the bar's pills are *handles*: the clock unfolds the island (what is
-- playing, what is waiting, the calendar) and the status pill unfolds the system
-- popup (the readings, the pending updates, and the switches: bluetooth, the
-- link, the sound, the power profile, presentation mode, brightness and the
-- keyboard layout).
-- Neither is a window that opens: each is a second layer-shell surface of its
-- own, hanging below the bar, which is why each is its own program (a GTK widget
-- cannot paint outside the window it lives in). The bar asks for the panel when
-- the pointer arrives on the pill; from then on the panel watches the pointer
-- itself, because leaving the pill means moving onto the panel - somewhere the
-- bar cannot see.
--
-- The verbs are for scripting and for testing; both reach the running daemon
-- over D-Bus:
--
--     hypr-osd-island open [connector] | close | toggle | show | status | notify
--     hypr-osd-stats  open [connector] [x y w h] | close | toggle | show | wifi | status
--
-- `status` is the fastest way to answer "why does the popup say that", and it
-- prints its answer without ever drawing a card - including where the two hover
-- zones ended up, which is how "the panel does not open" gets diagnosed. `wifi`
-- switches the wireless radio, which is what the status pill's right click runs:
-- the switch has to read `rfkill` before it can flip it, and that reading lives
-- in the element.
--
-- `open` carries two things the panel cannot work out for itself. The connector
-- says which of the bars the pointer came from - there is one per monitor, and
-- each is the same program in a different surface - because the popup has to be
-- drawn on that screen and measured against it. The four numbers are the pill's
-- rectangle inside that bar's card, so the hot zone is exactly the pill and never
-- reaches the tray beside it. Typed by hand without either, the pointer is
-- watched against a strip at the bar's right end on the focused monitor.
--
-- The system popup also holds the presentation switch, which is a real
-- `systemd-inhibit` child: it is released when the element exits, so a stale
-- block cannot outlive the session's UI.


------------------------------------
---- NOTIFICATIONS (no binds) ------
------------------------------------

-- The desktop's notifications are the collection's own now (`hypr-osd-notify`,
-- started above). It owns org.freedesktop.Notifications, so `notify-send` and
-- every other program that raises a notification is answered here. swaync is
-- taken out of the autostart by the installer, because only one process can own
-- that name - and the installer says so if it finds the line.
--
-- What that buys: a notification's moment on screen is the bar's own middle
-- capsule *extending downwards* - a second row appears under the player, the
-- badge and the clock for a few seconds, the notification fades in inside it,
-- and both leave again. There is no second window and no card: the popup is the
-- pill. The list itself is served over the daemon's own interface instead of
-- being read off the bus. The bar's middle capsule wears a bell and the unread
-- count while something waits; a click on it - or on the preview, or on the
-- clock beside it - opens the island on its notification page, and a long press
-- flips do-not-disturb. That page lists every notification the daemon holds,
-- with the sender's own buttons and a close mark on every row.
--
-- The daemon itself draws nothing (like `hypr-osd-energy`): it is the store and
-- the switch. How long a preview stays is the *bar's* setting (`toast_ms` in
-- bar.conf, 0 turns it off), because it is the bar being interrupted.
--
-- There is no keybinding, on purpose: the badge is the way in, the same way the
-- button at the bar's left end is the way into the applications panel. The verbs
-- are for scripting, and for answering "why did no preview appear":
--
--     hypr-osd-notify status                 who owns the name, what is waiting
--     hypr-osd-notify dnd [on|off|toggle]    no new previews; the list keeps filling
--     hypr-osd-notify dismiss <id> | clear   take one / every notification away
--     hypr-osd-notify send <summary> [body]  raise one of our own
--
-- `~/.config/hypr-osd/notify.conf` holds the history size and the do-not-disturb
-- key the bar's long press and the centre's switch both write; the preview's
-- timing and width live in bar.conf.

------------------------------------
---- THE MEDIA CARD (no binds) -----
------------------------------------

-- The media card is event-driven: the daemon follows `playerctl metadata
-- --follow` and shows the card when a new track starts playing, whichever way it
-- started. There is nothing to bind.
--
-- It is still useful to have a key for "what is playing?" - this shows the card
-- for the current track on demand. SUPER + SHIFT + M is a suggestion; pick
-- whatever is free in hyprland.lua (SUPER + M is a workspace bind by default):
--
-- hl.bind("SUPER + SHIFT + M", hl.dsp.exec_cmd(media_osd .. " show"), {
--     description = "Media: show what is playing",
-- })


------------------------------------
---- THE SESSION CARD ---------------
------------------------------------

-- Lock, suspend, log out, reboot and shut down, in a card. This *is* the
-- desktop's session menu now: the bar it used to be duplicated in is gone, so
-- the card is the only place these five actions live (the five buttons of the
-- tile it was modelled on, `~/.config/waybar/scripts/popup.py`, with the same
-- glyphs and the same destructive-actions-ask-twice rule).
--
-- `toggle` rather than `show`: pressing the key again takes the card away, which
-- is the only way to dismiss it without choosing something (a layer surface
-- never gets the keyboard, so Escape cannot reach it - the card says so in its
-- own hint line).
hl.bind("SUPER + SHIFT + L", hl.dsp.exec_cmd(session_osd .. " toggle"), {
    locked = true,
})

-- The hardware power key. Whether Hyprland sees it at all depends on
-- systemd-logind: with `HandlePowerKey=` set to anything but `ignore`, logind
-- acts on the key itself (this machine suspends) and may consume it before any
-- compositor binding runs. `scripts/install.sh` reports the current setting and
-- the two lines that hand the key over.
--
-- With hypridle running (see the lock screen section), leaving logind alone is
-- not the wrong answer either: hypridle's `before_sleep_cmd` locks the screen
-- first, so the key then suspends an already locked machine instead of showing
-- this card.
hl.bind("XF86PowerOff", hl.dsp.exec_cmd(session_osd .. " toggle"), {
    locked = true,
})


------------------------------------
---- THE WINDOW SWITCHER -----------
------------------------------------

-- Alt-Tab: every window you have open, in the order you last used them, with
-- its application icon and its title, in a grid in the middle of the screen.
--
-- This is one of the three elements that take the keyboard, and it has to be: a
-- switch ends when you let go of Alt, and the only way to see that release is to
-- own the keyboard for as long as the card is up. It is a held gesture, so
-- nothing else is affected - and the card is gone the moment you let go (or
-- press Enter, or Escape to walk away without switching).
--
-- (The other three are the workspace overview below, which owns Escape and the
-- arrows while it is up, and the launcher and the applications panel, which have
-- to be typed into.)
--
-- No `repeating`: holding the key down *is* the walk, and those repeats arrive
-- on the card's own keyboard rather than through this bind - which is also why
-- the first press is the only one Hyprland ever sees. No `locked` either: a
-- window switcher over the lock screen is exactly the wrong thing.
hl.bind("ALT + TAB", hl.dsp.exec_cmd(switcher_osd .. " next"))
hl.bind("ALT + SHIFT + TAB", hl.dsp.exec_cmd(switcher_osd .. " prev"))


------------------------------------
---- THE WORKSPACE OVERVIEW --------
------------------------------------

-- SUPER + SHIFT + TAB: one tap, and the whole desktop is on the screen as a
-- picture of itself - every workspace as a chip along the top, every window as
-- a tile in its own shape, all of them scaled to fit at once. Click a tile (or
-- press Enter) to go there; the digit keys switch workspace; Escape leaves.
--
-- A tap rather than a hold, and the key is a *toggle*: the same gesture takes
-- the card away again. Like the switcher, this card takes the keyboard while it
-- is up - Escape and the arrows have to be the card's own keys, or they would
-- be fighting whatever is behind it. It is one of the three elements that do,
-- and all of them are cards you opened on purpose.
--
-- No `locked`: an overview of the desktop is nothing to show over a lock screen.
hl.bind("SUPER + SHIFT + TAB", hl.dsp.exec_cmd(overview_osd .. " toggle"))


------------------------------------
---- THE LAUNCHER ------------------
------------------------------------

-- SUPER + SPACE: a search card in the middle of the screen. Type and it matches
-- the applications installed on the machine - names, generic names, keywords and
-- categories - and, a moment later, the files and folders in your own
-- directories (Documents, Downloads, Desktop, ... - a bounded walk, not an
-- index). Enter opens the selected one, Escape or the key again takes the card
-- away, and the arrows walk the list.
--
-- This is where linux-launchpad used to be. That one was a Tauri app: a WebKit
-- webview, a Node build and a bundled browser engine to draw one search bar,
-- which is a lot of memory for a rectangle with a text field in it. The element
-- replaces it - the installer comments its `require("launchpad")` line out (and
-- leaves the app itself installed), so the key belongs to exactly one launcher.
--
-- Like the switcher and the overview, the card takes the keyboard while it is up:
-- a layer-shell surface cannot be typed into otherwise. So it is dismissed by
-- Escape, by the key again, or - if you walked away - by its own `idle_close_ms`
-- (a minute by default), which is what makes that safe across a screen lock.
-- No `locked`: a launcher over the lock screen is exactly the wrong thing.
hl.bind("SUPER + SPACE", hl.dsp.exec_cmd(launcher_osd .. " toggle"), {
    description = "Launcher: search applications and files",
})
-- The settings window has no key of its own: the gear in the system popup's
-- header opens it (the popup is its trigger, the way the bar's grid button opens
-- the applications panel). Uncomment this for a key as well.
--
--     hl.bind("SUPER + SHIFT + S", hl.dsp.exec_cmd(settings_osd .. " toggle"), {
--         description = "hypr-osd: every element's settings",
--     })

------------------------------------
---- THE APPLICATIONS PANEL -------
------------------------------------

-- The button at the bar's *left* end opens the applications panel: the drawer
-- of every application that is installed, with the same search field the
-- launcher has. This is the old launchpad's main window - the grid with the
-- category list down the side and the favourites on top - rebuilt as a card of
-- this collection. Nothing binds it: the trigger is the bar's own button, which
-- is the point of it (a launcher you can reach without a key is one you can
-- reach with the pointer that is already there).
--
-- The bar runs this element, so it is the *bar* that needs to know where the
-- binary is: `apps_command` in ~/.config/hypr-osd/bar.conf. It is not wired
-- here at all - the only thing this file does for the panel is start it.
--
-- Like the launcher it takes the keyboard while it is up (a layer surface cannot
-- be typed into otherwise): arrow keys walk the tiles, Tab changes drawer,
-- Enter opens, Escape - or the button again - closes it, and a right click on a
-- tile pins it to the "Pinned" drawer. `idle_close_ms` in
-- ~/.config/hypr-osd/apps.conf is the safety net for a panel that was up when
-- the screen locked.
--
-- If you would rather have a key for it as well, this is the free one this
-- desktop has (SUPER + SPACE is the search card, so the *browse* card is what
-- this would add):
--
-- hl.bind("SUPER + A", hl.dsp.exec_cmd(apps_osd .. " toggle"), {
--     description = "Applications: every application, in drawers",
-- })


-------------------------------
---- TOUCH: THE TABLET --------
-------------------------------

-- A touchscreen has no pointer to hover and no key to press, so the panels that
-- are normally reached by hovering or by a key need their own way in. This
-- section is that way: the gestures that open them, the switch that says the
-- machine has been folded into a tablet, and the on-screen keyboard that only
-- exists while it is one.
--
-- None of it is required. On a machine with no touchscreen the gestures simply
-- never fire, and every key and pointer path above keeps working on the machine
-- that has one.

-- ---- the tablet-mode switch ------------------------------------------------
--
-- The Surface Type Cover's switch is how a fold is announced, and Hyprland 0.56
-- is the only program that can see it: the switch arrives as *binds* (there is
-- no switch event on the IPC socket, and `hyprctl -j devices` lists the switch's
-- name but not its state). So the two binds below are the whole detection
-- mechanism, and they hand the answer to the bar, which writes it into
-- $XDG_RUNTIME_DIR/hypr-osd-tablet. Every other element reads that flag (an
-- element that is not running when the fold happens must not come up believing
-- the wrong thing), adds or removes its `touch` CSS class, and the bar starts or
-- stops the on-screen keyboard with it.
--
-- The switch's name has to match `hyprctl devices` exactly, spaces and all. On a
-- machine with no such switch these binds are simply never fired - the keyboard
-- presence is the fallback every element uses instead.
--
--     hypr-osd-bar tablet on      # folded back / cover detached
--     hypr-osd-bar tablet off     # back to a laptop
hl.bind("switch:on:Microsoft Surface Type Cover Tablet Mode Switch", hl.dsp.exec_cmd(bar .. " tablet on"), {
    description = "hypr-osd: the machine is a tablet now",
})
hl.bind("switch:off:Microsoft Surface Type Cover Tablet Mode Switch", hl.dsp.exec_cmd(bar .. " tablet off"), {
    description = "hypr-osd: the machine is a laptop again",
})

-- ---- the gestures ----------------------------------------------------------
--
-- These are **hyprgrass** gestures, not Hyprland keybinds. hyprgrass is a hyprpm
-- plugin (https://github.com/horriblename/hyprgrass): it is what turns raw
-- touches into gestures, and Hyprland's own `hl.gesture` only knows the
-- trackpad. Install it with
--
--     hyprpm add https://github.com/horriblename/hyprgrass
--     hyprpm enable hyprgrass
--     hyprpm reload -n
--
-- and `hyprctl plugins list` names it when it is loaded. Without it the guard
-- below leaves this block unread and everything else keeps working - the panels
-- are still reachable by tapping the bar (a finger tap opens the same cards a
-- hover and a click open), just not by swiping.
--
-- One thing worth knowing about this build (hyprgrass v0.8.2 against Hyprland
-- 0.56): a *gesture* action may be a string (`"workspace"`) or a Lua function,
-- but a dispatcher (`hl.dsp.exec_cmd(...)`) only works in a **bind**. So every
-- gesture below is a `hyprgrass.bind` whose action runs one of this collection's
-- verbs. (The workspace swipe is not registered here at all: it is Hyprland's
-- own gesture, and lives in `hyprland.lua` - see the end of this block.)
if hl.plugin.hyprgrass then
    hl.config({
        plugin = {
            hyprgrass = {
                -- Default 1.0 is tuned for trackpads and is too insensitive on a
                -- touchscreen; upstream recommends ~4.0 for tablets. It scales
                -- every gesture: swipes register after a shorter drag.
                sensitivity = 4.0,
                -- How far in from the edge an edge swipe has to start, and how
                -- long a finger has to rest for the long press.
                edge_margin = 40,
                long_press_delay = 500,
            },
        },
    })

    -- Run a command from a gesture. `pattern` is the shape (see below), and the
    -- action is one of this collection's verb lines - the same ones the keys run,
    -- so the card a finger opens is the card a key opens.
    local function touch_bind(pattern, command)
        hl.plugin.hyprgrass.bind({ pattern = pattern, action = hl.dsp.exec_cmd(command) })
    end

    -- ---- edge swipes: one finger, starting at an edge ----
    --
    -- `origin` is the edge the swipe starts on - named by the direction you would
    -- leave the screen through it, so the top edge is "up" - and `direction` is
    -- where the finger goes. They are the tablet's own grammar: pull the control
    -- centre down from the top, the overview up from the bottom, the drawers in
    -- from the sides.
    touch_bind({ kind = "edge", origin = "up", direction = "down" }, stats .. " toggle")
    touch_bind({ kind = "edge", origin = "down", direction = "up" }, overview_osd .. " toggle")
    touch_bind({ kind = "edge", origin = "left", direction = "right" }, apps_osd .. " toggle")
    touch_bind({ kind = "edge", origin = "right", direction = "left" }, island .. " toggle")

    -- ---- whole-hand swipes: two and three fingers ----
    --
    -- Two fingers up/down is the volume, one step per gesture - the wheel the
    -- bar's status pill takes with a mouse, which a touchscreen cannot turn.
    touch_bind({ kind = "swipe", fingers = 2, direction = "up" }, volume_osd .. " up")
    touch_bind({ kind = "swipe", fingers = 2, direction = "down" }, volume_osd .. " down")

    -- Three fingers up is the window switcher, down is the session card.
    touch_bind({ kind = "swipe", fingers = 3, direction = "up" }, switcher_osd .. " show")
    touch_bind({ kind = "swipe", fingers = 3, direction = "down" }, session_osd .. " toggle")

    -- The **workspace swipe is deliberately not here.** It is Hyprland's own
    -- gesture rather than one of this collection's panels, and it is usually
    -- already registered in `hyprland.lua` (in this desktop's own hyprgrass
    -- block: three fingers, horizontal, `action = "workspace"`). Registering the
    -- same pattern twice is not an error, but the plugin keeps only the first
    -- one and reports the second as `Gesture will be overshadowed by a previous
    -- gesture` - a config error on every reload for no benefit. If no
    -- `hyprgrass.gesture` is registered elsewhere, add this to `hyprland.lua`:
    --
    --     hl.plugin.hyprgrass.gesture({
    --         pattern = { kind = "swipe", fingers = 3, direction = "horizontal" },
    --         action  = "workspace",
    --     })

    -- A three-finger tap is the same window switcher without the travel: the
    -- quick way to pick another window when the machine is being held with two
    -- hands.
    touch_bind({ kind = "tap", fingers = 3 }, switcher_osd .. " show")
end

-- ---- the on-screen keyboard ------------------------------------------------
--
-- A tablet without its Type Cover can only type into a card through an on-screen
-- keyboard, and squeekboard is the one a Hyprland session has (it is in
-- `extra`: `sudo pacman -S squeekboard`). Nothing here starts it: the bar does,
-- and only while the machine is a tablet - a keyboard daemon running on a laptop
-- would cover the launcher's search field the moment it is focused.
--
-- Two things are worth configuring for it here. While the screen is **locked**
-- hyprlock owns the session and only layers with `above_lock` are drawn (and
-- made interactive); squeekboard has no text input to show itself for on that
-- screen, so it is force-shown with its D-Bus method instead:
--
--     busctl call --user sm.puri.OSK0 /sm/puri/OSK0 sm.puri.OSK0 SetVisible b true
--
-- The namespace is squeekboard's own (`osk`, on the compositor's top layer),
-- which is what this rule matches; `hyprctl layers` shows it while the keyboard
-- is up. `above_lock = 2` is deliberate: 1 would draw it over the lock screen
-- but leave it inert, and a keyboard nobody can press is not a way to unlock a
-- tablet. The cost is that this one surface is interactive while the session is
-- locked - it is the keyboard, and typing on it is the point. `hypr-osd-lock`
-- (`SUPER + L`, hypridle) force-shows it on a tablet and takes it down again on
-- unlock; hyprlock itself has no text input for an on-screen keyboard to appear
-- for (see the lock screen section below).
hl.layer_rule({
    name  = "squeekboard-above-lock",
    match = { namespace = "^osk$" },
    above_lock = 2,
})


--------------------------------
---- THE LOCK SCREEN -----------
--------------------------------

-- hyprlock draws the lock screen. It is a program of its own with a config of
-- its own (~/.config/hypr/hyprlock.conf, installed from this repository's
-- configs/); Hyprland only has to start it. Everything that locks - the session
-- card's Lock row, its Suspend row, the idle timers, and this key - leads to the
-- same screen, because they all end up running the same binary.
--
-- SUPER + SHIFT + L opens the session card, so bare SUPER + L gets the lock.
-- The command is this collection's own lock script rather than `hyprlock`
-- directly: on a tablet it also puts the on-screen keyboard over the lock screen
-- (hyprlock has no text input to summon one, so a finger would otherwise have no
-- way to type the password - see the TOUCH section above). On a laptop the script
-- is just the locker, and the `pidof` guard inside it is what keeps a second
-- press on an already locked screen from starting a second locker.
hl.bind("SUPER + L", hl.dsp.exec_cmd("sh -c 'command -v hypr-osd-lock >/dev/null 2>&1 && exec hypr-osd-lock; pidof hyprlock >/dev/null || hyprlock'"), {
    locked = true,
})

-- Idle locking is hypridle's job, not Hyprland's: `~/.config/hypr/hypridle.conf`
-- (installed from configs/) locks after 5 minutes, blanks the panel at 10 and
-- suspends at 30. hypridle is started in the autostart block above when it is
-- installed, and the config is only ever read if it is - so skip
--     sudo pacman -S hypridle
-- if a lock screen only when you ask for one is what you want.


-------------------
---- LAYER RULE ----
-------------------

-- The bar and every card are drawn on layer-shell surfaces, which are not
-- windows: no window rules apply to them, and they need none. Hyprland places
-- them (the bar across the top, a card at the bottom edge or in the middle, on
-- the focused monitor, above fullscreen windows), and none of them ever takes
-- keyboard focus - with the four deliberate exceptions noted above (the
-- switcher, the overview, the launcher and the applications panel).
--
-- The one thing worth configuring is what happens to the *transparent* frame
-- around a card: it is part of the surface, so without this rule it would
-- swallow clicks on whatever is behind it. `ignore_alpha` makes pixels below
-- 20 % opacity click-through, which leaves the card itself as the only part of an
-- OSD you can actually hit - the volume slider and the media card's skip buttons
-- need that, and the shadow around a card does not. One rule covers every
-- element, because they share the `hypr-osd` namespace prefix.
hl.layer_rule({
    name  = "hypr-osd",
    match = { namespace = "^hypr-osd" },
    ignore_alpha = 0.2,
})
