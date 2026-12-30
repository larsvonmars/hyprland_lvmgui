//! `hypr-osd-island` - the desktop's homescreen, unfolded from the bar's middle.
//!
//! The bar's player pill (with the clock beside it) is the handle; this is what
//! comes out of it. Hovering the pill asks this program to open
//! (`hypr-osd-island open`), and from then on the panel looks after itself: it
//! samples the pointer until either the dwell is up (open) or the pointer has
//! been away long enough (close), because *leaving* means moving onto the panel
//! itself - somewhere the bar cannot see.
//!
//! The panel is the overview: a rail of its own pages down the left (Home, Media,
//! Wallpaper, Calendar, Notifications, Clips), a greeting and the clock, six quick
//! switches, the player, the notification hub, a calendar and the machine's three
//! meters (see `view`), and the other programs - System, Sound, Bluetooth,
//! Settings - in one row along the bottom edge. The rail *switches pages*; that
//! bottom row *hands over*: pressing System folds this panel and opens
//! `hypr-osd-stats`, Sound opens the volume card, and so on. The quick switches
//! are the part that acts here - Wi-Fi opens the network page, while bluetooth,
//! do-not-disturb, the two sound endpoints and the power profile are flipped in
//! place (see `home`). The rail's **Wallpaper** page is hyprpaper as pictures
//! (`wallpaper`): a hero of the picture in force, one picture per output, a grid
//! of what the library holds, and the slideshow knobs - the page the settings
//! window used to carry as rows.
//!
//! It is a separate program from the bar on purpose. A GTK widget can never paint
//! outside its own window, so an "expansion" of a 40-pixel pill is necessarily a
//! second layer-shell surface - and a second surface inside the bar's process
//! would mean the bar carrying a homescreen's readings, a calendar, a progress
//! bar and a notification hub for the whole session to draw them for a few
//! seconds at a time.
//!
//! Verbs (`hypr-osd-island <verb>`):
//!
//! ```text
//!   open [connector] [x y w h]
//!                        start watching: the panel appears if the pointer stays.
//!                        The connector is the monitor the bar is on, which is
//!                        what the hot zone is measured against (the bar is
//!                        pinned to the output it started on, and that is not
//!                        always the focused one). The four numbers are the
//!                        player pill's rectangle inside the bar's card - the
//!                        bar measures it, because the pill is as wide as its
//!                        track.
//!   tap [connector] [x y w h]
//!                        a finger tapped the player: open *now*, pinned, with a
//!                        tap catcher around the card - a second tap (or one
//!                        anywhere outside the card) takes it away. Same
//!                        arguments as `open`, because it is the same request
//!                        from a different gesture.
//!   close                take it away now
//!   toggle               close it if it is up, otherwise show it
//!   show                 put it up and keep it there (no pointer tracking)
//!   status               print what the panel would show, up or not
//!                        (including the notifications the bus carried)
//!   wallpaper [monitor]  open the panel on its wallpaper page; the page's own
//!                        verbs are `wallpapers` (the readings), `wallpaper-set
//!                        <path> [monitor]`, `wallpaper-fit <mode> [monitor]`,
//!                        `wallpaper-next [monitor]`, `wallpaper-mirror <monitor>`
//!                        and `wallpaper-unpin <monitor>`. An empty monitor is
//!                        every screen (the fallback block).
//!   (no verb)            start the daemon and wait for the bar
//! ```
//!
//! A **finger** never uses the hover machine at all: it has no pointer to rest
//! on the player and none to move away afterwards, and GDK turns its tap into an
//! emulated pointer that stays where the finger lifted. So the bar sends `tap`
//! instead of `open`, and this panel opens pinned with a *tap catcher* around
//! its card (see `Osd::tap_catcher`) - a dimmed surface whose four bands turn a
//! tap anywhere else into "close". Any other way out (a `close`, a `toggle`, the
//! bar's player tapped again) takes the catcher down with it; `Osd::hide` would
//! hide it as a backstop, but a card can be shut while its dim is still up, so
//! the close paths say so explicitly.

mod calendar;
mod centre;
mod clipboard;
mod home;
mod media;
mod view;
mod wallpaper;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use hypr_osd_core::clipboard::{invoked_as_store, store_from_stdin, Store as ClipStore, Watch};
use hypr_osd_core::hover::{self, Action, BarGeometry, Delays, Machine, Side};
use hypr_osd_core::island::{Island, Origin};
use hypr_osd_core::notify::{self, State};
use hypr_osd_core::{bluetooth, hardware, system};
use hypr_osd_core::{
    css, run, state, touch, Config, Content, Keyboard, Opts, Osd, Placement, CARD_PAD_X,
};

use calendar::entry::{self, Entry, Stamp};
use calendar::store::{self, Calendar, DUE_WINDOW_MINUTES};
use home::Home;
use view::{IslandView, Page};
/// D-Bus application id - and therefore the single-instance key: the `open` the
/// bar runs reaches the running panel instead of starting a second one.
const APP_ID: &str = "com.schells2.osd.island";
/// Layer-shell namespace, the collection's shared prefix.
const NAMESPACE: &str = "hypr-osd";
/// Element name: `~/.config/hypr-osd/island.conf`.
const ELEMENT: &str = "island";

// Defaults. The geometry ones mirror the bar's own defaults, because this panel
// has to know where the bar is without being told: it hangs itself below the
// bar's bottom edge, and its hot zone is the rectangle the bar sends.
const DEFAULT_BAR_HEIGHT: i32 = 40;
const DEFAULT_BAR_MARGIN_TOP: i32 = 0;
const DEFAULT_BAR_MARGIN_X: i32 = 0;
const DEFAULT_GAP: i32 = 6;
/// Only used for an `open` that arrives without a rectangle (a hand-typed one,
/// or a bar too old to send one): the width of the strip in the middle of the
/// bar that counts as "over the player pill". The bar normally measures the
/// pill and sends it, because the player is as wide as its track.
const DEFAULT_HOT_WIDTH: i32 = 280;
/// The rail of the island's own pages down the left edge, and the two columns
/// beside it. The homescreen is wider than the player popup this replaced: six
/// quick tiles need the room, and the card's width is also its hover zone (see
/// [`Settings::width`]).
const DEFAULT_RAIL_WIDTH: i32 = 58;
const DEFAULT_LEFT_WIDTH: i32 = 520;
const DEFAULT_RIGHT_WIDTH: i32 = 250;
const DEFAULT_OPEN_DELAY_MS: u64 = 120;
const DEFAULT_CLOSE_DELAY_MS: u64 = 300;
const DEFAULT_POLL_MS: u64 = 50;
const DEFAULT_TICK_MS: u64 = 1000;
/// How much taller the *bar* is while the machine is a tablet, in logical
/// pixels. The bar grows so a fingertip can hit its pills (44px targets in a
/// 52px strip); this panel hangs below it and has to know the same number,
/// because its own surface position and the hole it leaves in its tap catcher
/// are both measured from `island.conf`'s `bar_height` - which is the *laptop*
/// height. This must match `TOUCH_HEIGHT_EXTRA` in `hypr-osd-bar`: the two
/// programs never talk about their geometry, they both read the machine's state
/// and the config files, so a value that drifted would put the panel in the bar
/// or leave a gap under it.
const TOUCH_HEIGHT_EXTRA: i32 = 12;

/// How much wider the panel is while the machine is a tablet, in logical pixels.
///
/// The touch rules in `island.css` grow the state chips in the header and the
/// transport row, and those are horizontal: a card that kept its pointer width
/// would measure wider than the slot it is asked for (GTK then warns and the
/// size the tap catcher's hole is measured from stops matching the card the
/// shell draws). The width is one number for the whole card, so it grows by the
/// room the finger-sized controls needed.
const TOUCH_WIDTH_EXTRA: i32 = 96;
/// How often the panel re-reads what is playing while it is up. The follower in
/// the *bar* is what announces a new track; this is what keeps the progress bar
/// moving, because `playerctl --follow` deliberately only speaks when the
/// metadata changes - position is not metadata.
const DEFAULT_MEDIA_EVERY_MS: u64 = 700;
/// How often the list of players is re-read. Slower than the track: listing them
/// forks `playerctl` a second time, and the list only changes when a player comes
/// or goes.
const DEFAULT_PLAYERS_EVERY_MS: u64 = 3000;
/// How many notifications the tile lists. The hub remembers a few more than it
/// draws (see `notify`), so dismissing one promotes the next.
const DEFAULT_NOTIFICATION_ROWS: i32 = 3;
/// How often the quick tiles are read. Slower than the clock: each reading forks
/// `iw`, `wpctl` and `powerprofilesctl`, and none of those change between two
/// heartbeats often enough to be worth a process a second. The battery is sysfs
/// and free, but it rides along.
const DEFAULT_HOME_EVERY_MS: u64 = 3000;
/// How often bluetooth is re-read. Much slower than the quick tiles: `refresh` is
/// a chain of four `bluetoothctl` calls, and the controller's state changes only
/// when somebody presses its button.
const DEFAULT_BLUETOOTH_EVERY_MS: u64 = 6000;
/// How many minutes before a new event's or reminder's start its editor suggests
/// reminding, which is also what the "add" verbs use.
const DEFAULT_REMINDER_LEAD_MINUTES: i32 = 10;
/// How many copies the clipboard tray keeps, unless `island.conf` says
/// otherwise. Big enough that an afternoon of copying is still there, small
/// enough that the file is a page and not an archive.
const DEFAULT_CLIPBOARD_LIMIT: i32 = 40;
/// How often the calendar's due reminders are looked at. Half a minute is well
/// inside [`DUE_WINDOW`], and a file read that cheap does not need a faster
/// clock.
const REMINDER_TICK: Duration = Duration::from_secs(30);
/// How long the card takes to travel between its two pages. A little longer than
/// the page crossfade (`PAGE_FADE_MS` in the view), so the content has settled
/// when the shape arrives.
const PANEL_RESIZE: Duration = Duration::from_millis(240);

/// What the config file resolved to.
struct Settings {
    /// How the bar sits, in the pixels this panel is placed in.
    bar: BarGeometry,
    /// The width of the pill's hot zone, for an `open` that arrived without a
    /// rectangle: a strip in the middle of the bar.
    hot_width: f64,
    rail_width: i32,
    left_width: i32,
    right_width: i32,
    delays: Delays,
    /// How often to ask the compositor where the pointer is, while it matters.
    poll: Duration,
    tick: Duration,
    media_every: u64,
    /// How often the media tile re-reads the list of players it can follow.
    players_every: u64,
    /// How often the quick tiles are read (`crate::home`), and bluetooth on its
    /// own slower chain.
    home_every: u64,
    bluetooth_every: u64,
    /// What the quick tiles read: the bar's own `network_interface`,
    /// `battery` and `adapter`, so the two surfaces never disagree.
    network_interface: String,
    battery_name: String,
    adapter_name: String,
    /// The cards the bottom row and the Wi-Fi tile hand over to - the same names
    /// the bar's own handles use.
    stats_command: String,
    volume_command: String,
    bluetooth_command: String,
    settings_command: String,
    /// The two programs the media page's launch buttons start. Named rather than
    /// guessed: `spotify` is a flatpak on one machine and `spotify-launcher` a
    /// package on another, and a button that runs the wrong one is worse than a
    /// button that is greyed out and says so.
    spotify_command: String,
    vlc_command: String,
    /// How many notifications the tile lists. Zero is a legitimate answer: the
    /// count and the buttons then stand on their own.
    notification_rows: usize,
    /// Whether a reminder that comes due may raise a desktop notification, and
    /// how many minutes before its start a new entry's editor suggests.
    calendar_notifications: bool,
    reminder_lead_minutes: i32,
    /// Whether the clipboard history is kept at all, and how many copies it
    /// holds. Off means no `wl-paste` watcher is started and the tray page says
    /// so: a machine where the clipboard must not be recorded is a machine
    /// somebody configured, not a bug.
    clipboard: bool,
    clipboard_limit: usize,
}

impl Settings {
    fn load(config: &Config) -> Self {
        Settings {
            bar: BarGeometry {
                height: config.i32("bar_height", DEFAULT_BAR_HEIGHT).max(1) as f64,
                margin_top: config.i32("bar_margin_top", DEFAULT_BAR_MARGIN_TOP).max(0) as f64,
                margin_x: config.i32("bar_margin_x", DEFAULT_BAR_MARGIN_X).max(0) as f64,
                gap: config.i32("gap", DEFAULT_GAP).max(0) as f64,
            },
            hot_width: config.i32("hot_width", DEFAULT_HOT_WIDTH).max(1) as f64,
            rail_width: config.i32("rail_width", DEFAULT_RAIL_WIDTH).max(40),
            left_width: config.i32("left_width", DEFAULT_LEFT_WIDTH).max(160),
            right_width: config.i32("right_width", DEFAULT_RIGHT_WIDTH).max(120),
            delays: Delays {
                open: config.millis("open_delay_ms", DEFAULT_OPEN_DELAY_MS),
                close: config.millis("close_delay_ms", DEFAULT_CLOSE_DELAY_MS),
            },
            poll: config.millis("poll_ms", DEFAULT_POLL_MS),
            tick: config.millis("tick_ms", DEFAULT_TICK_MS),
            media_every: config
                .millis("media_every_ms", DEFAULT_MEDIA_EVERY_MS)
                .as_millis() as u64,
            players_every: config
                .millis("players_every_ms", DEFAULT_PLAYERS_EVERY_MS)
                .as_millis() as u64,
            home_every: config
                .millis("home_every_ms", DEFAULT_HOME_EVERY_MS)
                .as_millis() as u64,
            bluetooth_every: config
                .millis("bluetooth_every_ms", DEFAULT_BLUETOOTH_EVERY_MS)
                .as_millis() as u64,
            network_interface: config.string("network_interface", "wlan0"),
            battery_name: config.string("battery", "BAT1"),
            adapter_name: config.string("adapter", "ADP1"),
            stats_command: config.string("stats_command", "hypr-osd-stats"),
            volume_command: config.string("volume_command", "hypr-osd-volume"),
            bluetooth_command: config.string("bluetooth_command", "hypr-osd-bluetooth"),
            settings_command: config.string("settings_command", "hypr-osd-settings"),
            // `spotify-launcher` rather than `spotify`: it is the command the
            // desktop entry actually installs (`/usr/share/applications/
            // spotify-launcher.desktop`), and it starts the real client.
            spotify_command: config.string("spotify_command", "spotify-launcher"),
            vlc_command: config.string("vlc_command", "vlc"),
            // Five is where the tile stops being a glance and starts being a
            // list; the hub does not remember more than a few anyway.
            notification_rows: config
                .i32("notification_rows", DEFAULT_NOTIFICATION_ROWS)
                .clamp(0, 5) as usize,
            calendar_notifications: config.bool("calendar_notifications", true),
            reminder_lead_minutes: config
                .i32("reminder_lead_minutes", DEFAULT_REMINDER_LEAD_MINUTES)
                .clamp(0, 1440),
            clipboard: config.bool("clipboard", true),
            // A ceiling as well as a floor: a history of thousands is a file
            // that has to be searched, not a tray somebody looks at.
            clipboard_limit: config
                .i32("clipboard_limit", DEFAULT_CLIPBOARD_LIMIT)
                .clamp(0, 500) as usize,
        }
    }

    /// The panel's width: the rail, the two columns, their two gaps, the padding
    /// this panel's own stylesheet adds (`box.island` and `box.body` inset their
    /// content by two pixels a side each), and the padding the island's body puts
    /// around the content. It is what `status` compares the measured card
    /// against - the shape itself is measured, not planned.
    ///
    /// The card's width for a machine in `tablet` state: the same pieces plus the
    /// room the touch-sized header and transport row need (see
    /// [`TOUCH_WIDTH_EXTRA`]).
    fn width(&self, tablet: bool) -> i32 {
        self.rail_width
            + self.left_width
            + self.right_width
            + 2 * 10
            + 2 * CARD_PAD_X
            + 8
            + if tablet { TOUCH_WIDTH_EXTRA } else { 0 }
    }

    /// The bar's geometry for a machine in `tablet` state.
    ///
    /// `island.conf`'s `bar_height` is the laptop height (it has to match
    /// `bar.conf`); the bar grows while the machine is a tablet, so the panel's
    /// geometry has to grow with it. Everything the panel measures - the pill's
    /// hot zone, where its own card hangs, and the hole the tap catcher leaves -
    /// goes through this, so the three can never disagree about where the bar is.
    fn bar(&self, tablet: bool) -> BarGeometry {
        BarGeometry {
            height: self.bar.height
                + if tablet {
                    f64::from(TOUCH_HEIGHT_EXTRA)
                } else {
                    0.0
                },
            ..self.bar
        }
    }
}

/// The panel's state: what the hover machine says, and what is on the card.
struct Panel {
    machine: Machine,
    node: Rc<IslandView>,
    /// The shape the panel unfolds from, and the card it becomes (see
    /// `core::island`). The card's widgets live inside it; the surface is a
    /// transparent canvas the size of the screen.
    island: Rc<Island>,
    /// The connector the bar is on, when the bar said so with `open`. The bar is
    /// pinned to the output it started on, which is not necessarily the focused
    /// one - so the player's hot zone has to be measured on *that* screen, and
    /// the surface drawn there.
    monitor: RefCell<Option<String>>,
    /// The player pill's rectangle inside the bar's card, as the bar measured it
    /// with `open`. `None` for a hand-typed `open`, which then falls back to the
    /// derived centre strip - the pill is as wide as its track, so guessing it
    /// is the one thing this panel cannot do itself.
    pill: RefCell<Option<hover::Rect>>,
    /// The daemon's list, shared with the view: the tile's chips and the centre
    /// page both draw this snapshot, and the bar's badge counts the same thing.
    notifications: Rc<RefCell<State>>,
    /// The D-Bus client the panel reads that list through and sends its buttons
    /// back on (see `core::notify`).
    client: Rc<notify::Client>,
    /// The last homescreen reading (`crate::home`) - what `status` prints with the
    /// card down, and what a repaint of one tile is composed with.
    home: RefCell<Option<Home>>,
    /// The bluetooth controller, shared with the view: the tile's click toggles
    /// *this* reading, and the asynchronous refresh below replaces it. A handle
    /// rather than a field of its own so the two can never disagree.
    bluetooth: Rc<RefCell<bluetooth::Bluetooth>>,
    /// The calendar the homescreen's grid and the full page both read. One
    /// handle, so a form's save is visible to the grid without a reload, and the
    /// reminder ticker sees what the page just wrote.
    calendar: Rc<RefCell<Calendar>>,
    /// The clipboard history the tray draws: the panel writes it (a pin, a
    /// forget, a clear) and the watcher's store step *appends* to its file from
    /// another process, so it is read again on every change rather than kept as
    /// two opinions.
    clipboard: Rc<RefCell<ClipStore>>,
    /// The `wl-paste --watch` process behind that file. Held here so it is
    /// stopped when the panel goes (`Osd::on_shutdown`), and so the heartbeat can
    /// start it again if it died.
    watch: RefCell<Option<Watch>>,
    /// The GIO monitor on the history's directory. Held for the session because a
    /// dropped monitor is a silent one: the tray would stop following the file it
    /// is drawn from.
    history: RefCell<Option<gtk::gio::FileMonitor>>,
    /// The CPU sampler. It has to survive between ticks: the load is the delta
    /// between two readings, and a fresh sampler every three seconds would always
    /// be one reading short (see `core::system`).
    sampler: RefCell<system::Sampler>,
    /// The tablet state the panel's surface and hover geometry were built for.
    /// The bar grows when the machine folds, so this is what `sample` and the
    /// tap catcher's hole measure against - and what the `on_tablet_change`
    /// handler compares to, so a fold applies the new placement exactly once.
    tablet: Cell<bool>,
    /// Whether the tap catcher is up around the card. The catcher itself lives in
    /// the shell (`Osd::tap_catcher`); this is what the close paths and the
    /// heartbeat use to decide whether there is one to take down or re-fit.
    catcher: Cell<bool>,
}

fn main() -> glib::ExitCode {
    // The clipboard watcher runs *this binary* for every copy: `wl-paste
    // --type text --watch` hands the new selection to the command on its stdin,
    // and that text belongs to this process's stdin - so it has to be answered
    // here, before the single-instance app exists (a forwarded verb would hand
    // the daemon's own stdin to nobody). See `core::clipboard`.
    if invoked_as_store() {
        std::process::exit(store_from_stdin());
    }

    let config = Config::load(ELEMENT);
    let settings = Rc::new(Settings::load(&config));
    // The machine's state when the panel starts decides the two numbers that
    // cannot change through CSS: where the card hangs and how wide it is.
    let tablet = touch::tablet();

    let opts = Opts {
        app_id: APP_ID.to_string(),
        css: css::stylesheet(include_str!("island.css")),
        namespace: NAMESPACE.to_string(),
        // A transparent canvas the size of the screen: the panel does not hang
        // under the top edge from here, it **unfolds out of the player pill** -
        // the shape's own rectangle comes from `core::island`, the bar geometry
        // and the pill the bar sends (see `Placement::Canvas`).
        placement: Placement::Canvas,
        ..Opts::default()
    };

    let panel: Rc<OnceCell<Rc<RefCell<Panel>>>> = Rc::new(OnceCell::new());

    let build = {
        let panel = panel.clone();
        let settings = settings.clone();
        Box::new(move |osd: &Rc<Osd>| {
            // The controller reading is shared with the view before the view is
            // built: the bluetooth tile's click toggles *it*, and the refresh
            // below replaces it in place.
            let bluetooth = Rc::new(RefCell::new(bluetooth::Bluetooth::default()));
            // The calendar is read once, at start-up, and then kept in memory:
            // a form's save and the homescreen's count have to agree, and a
            // file read per repaint would let them drift for a second.
            let calendar = Rc::new(RefCell::new(Calendar::open()));
            // The notification daemon, read over its own interface. One client
            // and one snapshot, shared by the tile, the centre page and `status`.
            let client = Rc::new(notify::Client::new());
            let notifications: Rc<RefCell<State>> = Rc::new(RefCell::new(State::default()));
            // The clipboard history: the file is read once here, and then kept in
            // memory by the tray - the watcher appends to the file from another
            // process, and the monitor below is what tells this one to read it
            // again.
            let clipboard = Rc::new(RefCell::new(ClipStore::open(settings.clipboard_limit)));
            let node = IslandView::new(
                &settings,
                bluetooth.clone(),
                calendar.clone(),
                client.clone(),
                notifications.clone(),
                clipboard.clone(),
            );
            node.render_clock();
            // The card's widgets live inside the island for the whole session:
            // the shape is what the surface draws, and every repaint below goes on
            // changing these same widgets.
            let island = Island::new(&node.root);
            // The card's floor: what `Opts::width` used to be. A tablet's
            // touch-sized rows need more room than the same rows on a laptop, and
            // a card measured from its content would only be as wide as the
            // content asks.
            island.set_min_width(settings.width(tablet) - 2 * CARD_PAD_X);
            // A fresh process has no panel up, whatever the flag says. Without
            // this, an island that was killed while the panel was open would
            // leave the bar's player pill lit up for the rest of the session - the
            // flag is written on show/hide, and a `kill` never reaches either.
            state::write(&state::island_panel(), false);
            let panel_state = Rc::new(RefCell::new(Panel {
                machine: Machine::default(),
                node: node.clone(),
                island: island.clone(),
                monitor: RefCell::new(None),
                pill: RefCell::new(None),
                notifications,
                client,
                home: RefCell::new(None),
                bluetooth,
                calendar,
                clipboard: clipboard.clone(),
                watch: RefCell::new(None),
                history: RefCell::new(None),
                sampler: RefCell::new(system::Sampler::new()),
                tablet: Cell::new(tablet),
                catcher: Cell::new(false),
            }));
            let _ = panel.set(panel_state.clone());

            // ---- the clipboard: one watcher, one file, one page ------------
            // `wl-paste` runs this binary for every copy (see `core::clipboard`),
            // so the history exists while this daemon does - which is the session.
            // The current selection is read once here, so a tray opened a second
            // after login is not empty on a clipboard that already had something
            // in it.
            if settings.clipboard {
                let limit = settings.clipboard_limit.max(1);
                if let Ok(exe) = std::env::current_exe() {
                    *panel_state.borrow().watch.borrow_mut() =
                        Some(Watch::start(&exe.to_string_lossy(), limit));
                }
                let store = panel_state.borrow().clipboard.clone();
                if store.borrow_mut().capture() {
                    node.refresh_clipboard();
                }
                // The file is written by another process, so the change is what
                // this one watches: a GIO monitor on the history file wakes the
                // main loop exactly when the watcher appended a copy. There is no
                // polling and nothing to miss - GIO re-creates the watch if the
                // file is replaced, which the store's atomic rename does.
                watch_history(panel_state.clone());
            } else {
                eprintln!("hypr-osd-island: clipboard history is off (island.conf: clipboard)");
            }

            // The rail's Home button is the way out of the panel when the
            // homescreen is already showing - the same gesture as a second press
            // of the bar's player. The view is built before the hover machine
            // exists, so it is handed the way home here, once.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let shell = Rc::downgrade(osd);
                node.set_dismiss(move || {
                    let Some(osd) = shell.upgrade() else {
                        return;
                    };
                    let action = panel.borrow_mut().machine.dismiss();
                    act(&panel, &osd, &settings, action);
                });
            }

            // The calendar page takes the panel over while it is up: it is
            // pinned (a pointer wandering off a form must not put the card
            // away), and it takes the keyboard while it is showing (a title, a
            // date and a feed address are typed). The notification centre is
            // pinned for the same reason - its rows have buttons to aim at - but
            // it takes no keyboard: nothing there is typed into. Both are handed
            // back with the homescreen.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let shell = Rc::downgrade(osd);
                node.set_on_page(move |page| {
                    let Some(osd) = shell.upgrade() else {
                        return;
                    };
                    match page {
                        Page::Calendar => {
                            panel.borrow_mut().machine.pin();
                            osd.set_keyboard(Keyboard::Exclusive);
                        }
                        // The wallpaper page is typed into as well: its library
                        // filter is how a folder of sixty pictures is searched, and
                        // a layer surface has no other way to hear a key.
                        Page::Wallpaper => {
                            panel.borrow_mut().machine.pin();
                            osd.set_keyboard(Keyboard::Exclusive);
                            // The card hangs under the bar and cannot be taller
                            // than the screen it is on, so the page is told how
                            // much room it has before it is drawn.
                            let height = panel
                                .borrow()
                                .monitor
                                .borrow()
                                .as_deref()
                                .and_then(hover::monitor_of)
                                .or_else(hover::focused_monitor)
                                .map(|output| output.height.round() as i32);
                            if let Some(height) = height {
                                panel.borrow().node.wallpaper_set_screen_height(height);
                            }
                        }
                        // The clipboard tray is typed into as well: the filter
                        // is how a history of forty copies is read. Pinned like
                        // the calendar, and the caret goes into the field once the
                        // page is on screen.
                        Page::Clips => {
                            panel.borrow_mut().machine.pin();
                            osd.set_keyboard(Keyboard::Exclusive);
                            let node = panel.borrow().node.clone();
                            glib::timeout_add_local_once(Duration::from_millis(30), move || {
                                node.focus_clips();
                            });
                        }
                        // The media page has nothing to type into (it has
                        // nothing at all yet), so it is pinned like the centre
                        // and takes no keyboard.
                        Page::Media | Page::Notify => {
                            panel.borrow_mut().machine.pin();
                            osd.set_keyboard(Keyboard::None);
                        }
                        Page::Home => {
                            if !panel.borrow().catcher.get() {
                                panel.borrow_mut().machine.resume(Instant::now());
                            }
                            osd.set_keyboard(Keyboard::None);
                        }
                    }
                    // A page change while the card is on screen is a movement:
                    // the content has already swapped (and crossfaded), and the
                    // shape travels to the size the new page asks for. A verb
                    // that switches the page *before* showing the panel must not
                    // animate here - the surface is about to unfold at the new
                    // size already, and a resize would cancel that morph.
                    if osd.is_visible() {
                        let panel = panel.clone();
                        let settings = settings.clone();
                        let osd = osd.clone();
                        glib::timeout_add_local_once(Duration::from_millis(16), move || {
                            resize(&panel, &osd, &settings);
                        });
                    }
                });
            }

            // Escape is the way out of the calendar page, and out of the panel
            // when the homescreen is showing. Only the page has the keyboard, so
            // the handler is armed for exactly the time it can hear anything.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let shell = Rc::downgrade(osd);
                osd.on_keys(
                    move |key, _| {
                        if *key != gdk::Key::Escape {
                            return glib::Propagation::Proceed;
                        }
                        let Some(osd) = shell.upgrade() else {
                            return glib::Propagation::Proceed;
                        };
                        let node = panel.borrow().node.clone();
                        if node.page() != Page::Home {
                            node.show_home();
                        } else {
                            let action = panel.borrow_mut().machine.dismiss();
                            act(&panel, &osd, &settings, action);
                        }
                        glib::Propagation::Stop
                    },
                    |_| {},
                );
            }

            // The fold: while the machine is a tablet the bar is taller (its
            // pills are finger-sized), and this panel hangs below it, so its own
            // placement moves with it. `begin_touch` hands the current answer
            // over once at start-up - which is what `tablet` above already used,
            // so the first call is a no-op and a bar that comes up folded needs
            // no second rebuild.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let shell = Rc::downgrade(osd);
                osd.on_tablet_change(move |tablet| {
                    if panel.borrow().tablet.replace(tablet) == tablet {
                        return;
                    }
                    let Some(osd) = shell.upgrade() else {
                        return;
                    };
                    // The bar just got taller (or shorter), so the shape it
                    // unfolds from moved: re-place a panel that is up on the new
                    // geometry - there is no surface to rebuild any more, the
                    // canvas is the screen either way.
                    panel
                        .borrow()
                        .island
                        .set_min_width(settings.width(tablet) - 2 * CARD_PAD_X);
                    if panel.borrow().machine.is_open() {
                        reshape(&panel, &settings);
                    }
                    // The card just moved; a catcher around it has to leave its
                    // hole where the card now is, or the dim would cover part of
                    // it (or fail to cover the part outside).
                    if panel.borrow().catcher.get() {
                        catch_taps(&panel, &osd, &settings);
                    }
                });
            }

            // The daemon runs from the session's start too: asking for its list
            // once, here, means the tile is already right the first time the
            // panel opens. `Changed` is what keeps it right afterwards - a
            // notification, a dismissal or the DND switch comes back through the
            // same signal, so nothing polls for it.
            {
                let panel = Rc::downgrade(&panel_state);
                let client = {
                    let client = panel_state.borrow().client.clone();
                    client
                };
                client.on_changed(move || {
                    if let Some(panel) = panel.upgrade() {
                        refresh_notifications(&panel);
                    }
                });
            }
            refresh_notifications(&panel_state);

            // One heartbeat for the slow things - the clock, and what is playing
            // while the panel is up.
            let ticks = Rc::new(Cell::new(0u64));
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let osd = osd.clone();
                glib::timeout_add_local(settings.tick, move || {
                    let count = ticks.get() + 1;
                    ticks.set(count);
                    if panel.borrow().machine.is_open() {
                        panel.borrow().node.render_clock();
                        // A row that says "5 min" has to become "6 min" without
                        // anything having happened, so the ages are refreshed with
                        // the clock rather than with the list.
                        panel.borrow().node.render_ages();
                        if every(count, settings.media_every, settings.tick) {
                            // The list of players rides the same heartbeat, on a
                            // slower interval of its own.
                            poll_media(&panel, every(count, settings.players_every, settings.tick));
                        }
                        // The homescreen's quick tiles and its three meters, on
                        // their own slower interval: each reading forks a tool,
                        // and none of them changes often enough to be read every
                        // second.
                        if every(count, settings.home_every, settings.tick) {
                            poll_home(&panel, &settings);
                        }
                        // The notification list's safety net: `Changed` is the
                        // real mechanism, and this is what recovers from a
                        // daemon that was restarted under a panel that was up.
                        if every(count, 5000, settings.tick) {
                            refresh_notifications(&panel);
                        }
                        if every(count, settings.bluetooth_every, settings.tick) {
                            refresh_bluetooth(&panel);
                        }
                        // A copy appended by the watcher while the panel is up can
                        // make the tray taller, and a page sized by its content
                        // has to be told.
                        reshape(&panel, &settings);
                        // The tap catcher's hole is the card's rectangle, so it
                        // follows the same growth (see `catch_taps`).
                        if panel.borrow().catcher.get() {
                            catch_taps(&panel, &osd, &settings);
                        }
                    }
                    // The clipboard watcher runs whether or not the panel is up -
                    // it is the *session's* history, not the card's - so its
                    // liveness is checked out here, on its own slow interval.
                    if every(count, 10_000, settings.tick) {
                        let state = panel.borrow();
                        let mut watch = state.watch.borrow_mut();
                        if let Some(watch) = watch.as_mut() {
                            watch.revive();
                        }
                    }
                    glib::ControlFlow::Continue
                });
            }

            // The pointer, on its own faster clock - and only while there is
            // something to watch. An idle island asks the compositor for nothing
            // at all, where the script this replaces polled for the whole session.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let osd = osd.clone();
                glib::timeout_add_local(settings.poll, move || {
                    if panel.borrow().machine.is_watching() {
                        let action = sample(&panel, &settings);
                        act(&panel, &osd, &settings, action);
                    }
                    glib::ControlFlow::Continue
                });
            }

            // A reminder is worth nothing if it only comes due on a card nobody
            // has open: this runs for the whole session, reads the store the page
            // writes, and raises an ordinary desktop notification through
            // `notify-send` (the collection's own daemon draws those), so the
            // reminder lands wherever this desktop shows notifications.
            //
            // `fired` is what makes an occurrence once-only: the key carries the
            // day and the minute, so the next day's occurrence of a repeating
            // reminder is a key of its own, while the same one cannot be said
            // twice if a tick lands inside the same minute.
            {
                let panel = panel_state.clone();
                let settings = settings.clone();
                let fired: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
                glib::timeout_add_local(REMINDER_TICK, move || {
                    if settings.calendar_notifications {
                        let today = Stamp::today();
                        let now = Stamp::now_minute();
                        let due = panel.borrow().calendar.borrow().due(
                            today.day,
                            now,
                            DUE_WINDOW_MINUTES,
                        );
                        for item in due {
                            let mut fired = fired.borrow_mut();
                            if fired.contains(&item.key) {
                                continue;
                            }
                            fired.push(item.key.clone());
                            if hardware::installed("notify-send") {
                                let body = format!("{} · {}", item.when, item.title);
                                hardware::launch(
                                    "notify-send",
                                    &[
                                        "-a",
                                        "Calendar",
                                        "-i",
                                        "calendar-clock",
                                        item.title.as_str(),
                                        body.as_str(),
                                    ],
                                );
                            }
                            // Keep yesterday's keys (a restart may re-read the
                            // same minute), drop everything older.
                            fired.retain(|key| {
                                key.rsplit_once(':')
                                    .and_then(|(head, _)| head.rsplit_once('@'))
                                    .and_then(|(_, day)| day.parse::<i32>().ok())
                                    .is_some_and(|day| day >= today.day - 1)
                            });
                        }
                    }
                    glib::ControlFlow::Continue
                });
            }

            // The watcher is a child process: it does not die with its parent, so
            // the shutdown path has to stop it - a `wl-paste` left behind would go
            // on filling a history nobody draws.
            {
                let panel = panel_state.clone();
                osd.on_shutdown(move || {
                    if let Some(mut watch) = panel.borrow().watch.borrow_mut().take() {
                        watch.stop();
                    }
                });
            }

            Content::Single(island.canvas().clone().upcast::<gtk::Widget>())
        })
    };

    let handle = {
        let panel = panel.clone();
        let settings = settings.clone();
        Rc::new(
            move |osd: &Rc<Osd>, args: &[String]| -> Result<String, String> {
                let state = panel.clone();
                let panel = panel
                    .get()
                    .ok_or("the panel has not finished starting up")?;
                let Some(verb) = args.first().map(String::as_str) else {
                    return Ok(String::new());
                };
                match verb {
                    // What the bar's player pill runs when the pointer arrives.
                    // It only *arms* the panel: the dwell, and the decision to
                    // open, are the panel's own (see `hover`).
                    "open" => {
                        aim(panel, osd, &args[1..]);
                        panel.borrow_mut().machine.arm(Instant::now());
                        Ok(String::new())
                    }
                    // A finger tapped the bar's player. It is the same request as
                    // `open` - the same connector, the same pill - from a gesture
                    // that cannot hover: the panel opens at once, stays up
                    // (pinned), and a tap catcher around its card is the way back
                    // out. A second tap on the pill closes it, because the panel
                    // will not leave on its own any more.
                    "tap" => {
                        aim(panel, osd, &args[1..]);
                        if panel.borrow().machine.is_open() {
                            let action = panel.borrow_mut().machine.dismiss();
                            act(panel, osd, &settings, action);
                        } else {
                            panel.borrow_mut().machine.pin();
                            act(panel, osd, &settings, Action::Show);
                            // After the show: the card's size is only known once
                            // it has been laid out (see `card_size`), and a hole
                            // in the dim is worth nothing if it is not over the
                            // card.
                            catch_taps(panel, osd, &settings);
                        }
                        Ok(String::new())
                    }
                    "close" => {
                        let action = panel.borrow_mut().machine.dismiss();
                        act(panel, osd, &settings, action);
                        Ok(String::new())
                    }
                    "toggle" => {
                        let action = {
                            let mut state = panel.borrow_mut();
                            if state.machine.is_open() {
                                state.machine.dismiss()
                            } else {
                                state.machine.pin();
                                Action::Show
                            }
                        };
                        act(panel, osd, &settings, action);
                        Ok(String::new())
                    }
                    "show" => {
                        panel.borrow_mut().machine.pin();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    "status" => Ok(status(&panel.borrow(), &settings)),
                    // Open the panel on the full calendar page. `show_calendar`
                    // pins the panel and takes the keyboard through the view's
                    // page hook, so the surface is already the calendar's when
                    // it unfolds.
                    "calendar" => {
                        let node = panel.borrow().node.clone();
                        node.show_calendar();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // Open the panel on the notification centre - what the bar's
                    // middle badge runs, and the tile's Open chip switches to.
                    "notify" | "notifications" => {
                        refresh_notifications(panel);
                        let node = panel.borrow().node.clone();
                        node.show_notify();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // Open the panel on the media page: the player grown up, with
                    // the record turning in it. It is a page rather than a card of
                    // its own, so opening it while the panel is up is a crossfade
                    // and a resize (see the view's `show_media`).
                    "media" => {
                        let node = panel.borrow().node.clone();
                        node.show_media();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // Open the panel on the clipboard tray - what the rail's Clips
                    // button means, and the way the page is driven from a script.
                    "clipboard" => {
                        let node = panel.borrow().node.clone();
                        node.show_clips();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // Open the panel on the wallpaper page: the desktop's
                    // background as pictures, one per output. It replaced the
                    // settings window's page of hyprpaper keys, so this is also
                    // how the picture is chosen from a script.
                    "wallpaper" => {
                        let node = panel.borrow().node.clone();
                        node.show_wallpaper();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // What the wallpaper page holds, without a card: the picture
                    // in force, every output's, and what the library browsed.
                    "wallpapers" => Ok(panel.borrow().node.wallpaper_status()),
                    // Put one picture on one output, without a card:
                    //   wallpaper-set <path> [monitor]
                    // The monitor may be empty or `all` for the fallback block.
                    "wallpaper-set" => {
                        let path = args
                            .get(1)
                            .filter(|path| !path.trim().is_empty())
                            .ok_or("wallpaper-set wants a picture or a folder")?
                            .clone();
                        let monitor = match args.get(2).map(String::as_str) {
                            None | Some("all" | "*" | "-") => String::new(),
                            Some(monitor) => monitor.to_string(),
                        };
                        let node = panel.borrow().node.clone();
                        node.wallpaper_set(&path, &monitor)
                    }
                    // Set the fit mode of what one output is showing:
                    //   wallpaper-fit <cover|contain|tile|fill> [monitor]
                    "wallpaper-fit" => {
                        let fit = args
                            .get(1)
                            .ok_or("wallpaper-fit wants one of cover, contain, tile, fill")?
                            .clone();
                        let monitor = match args.get(2).map(String::as_str) {
                            None | Some("all" | "*" | "-") => String::new(),
                            Some(monitor) => monitor.to_string(),
                        };
                        let node = panel.borrow().node.clone();
                        node.wallpaper_fit(&fit, &monitor)
                    }
                    // Put a random picture from the library on an output - the
                    // picker's shuffle mark, without a pointer.
                    "wallpaper-next" => {
                        let monitor = match args.get(1).map(String::as_str) {
                            None | Some("all" | "*" | "-") => String::new(),
                            Some(monitor) => monitor.to_string(),
                        };
                        let node = panel.borrow().node.clone();
                        node.wallpaper_next(&monitor)
                    }
                    // Give every screen one screen's picture (`wallpaper-mirror
                    // <monitor>`), or drop a screen's own picture so it follows
                    // the fallback again (`wallpaper-unpin <monitor>`) - the two
                    // marks in the display row.
                    "wallpaper-mirror" => {
                        let monitor = args
                            .get(1)
                            .filter(|monitor| !monitor.trim().is_empty())
                            .ok_or("wallpaper-mirror wants a connector (see `wallpapers`)")?
                            .clone();
                        let node = panel.borrow().node.clone();
                        node.wallpaper_mirror(&monitor)
                    }
                    "wallpaper-unpin" => {
                        let monitor = args
                            .get(1)
                            .filter(|monitor| !monitor.trim().is_empty())
                            .ok_or("wallpaper-unpin wants a connector (see `wallpapers`)")?
                            .clone();
                        let node = panel.borrow().node.clone();
                        node.wallpaper_unpin(&monitor)
                    }
                    // What the history holds, without a card - the answer to "did
                    // the watcher store that" and "which id do I pin".
                    "clips" => Ok(clips_text(&panel.borrow())),
                    // Put one copy back on the clipboard, and pin, forget or clear
                    // - the same three things a row's buttons do.
                    "clip-copy" => {
                        let id = clip_id(args.get(1))?;
                        let copied = panel.borrow().clipboard.borrow().copy(id);
                        Ok(if copied {
                            format!("copied {id} to the clipboard")
                        } else {
                            format!("no copy {id} (see `clips`)")
                        })
                    }
                    "clip-pin" => {
                        let id = clip_id(args.get(1))?;
                        let on = !matches!(args.get(2).map(String::as_str), Some("off" | "no" | "0"));
                        let store = panel.borrow().clipboard.clone();
                        let changed = store.borrow_mut().set_pinned(id, on);
                        repaint_clips(panel);
                        Ok(if changed {
                            format!("{id} {}", if on { "pinned" } else { "unpinned" })
                        } else {
                            format!("no copy {id} needed that")
                        })
                    }
                    "clip-remove" => {
                        let id = clip_id(args.get(1))?;
                        let store = panel.borrow().clipboard.clone();
                        let removed = store.borrow_mut().remove(id);
                        repaint_clips(panel);
                        Ok(if removed {
                            format!("forgot {id}")
                        } else {
                            format!("no copy {id}")
                        })
                    }
                    "clip-clear" => {
                        let store = panel.borrow().clipboard.clone();
                        let cleared = store.borrow_mut().clear();
                        repaint_clips(panel);
                        Ok(if cleared {
                            "cleared (pinned copies stay)".to_string()
                        } else {
                            "nothing to clear".to_string()
                        })
                    }
                    // Store a text without touching the real clipboard - the way
                    // the tray is filled from a script, and the only way a test
                    // can add a copy while a session is in use.
                    "clip-add" => {
                        let text = args[1..].join(" ");
                        if text.trim().is_empty() {
                            return Err("clip-add wants something to store".to_string());
                        }
                        let store = panel.borrow().clipboard.clone();
                        let added = store.borrow_mut().add(&text);
                        repaint_clips(panel);
                        Ok(if added {
                            "stored".to_string()
                        } else {
                            "not stored (empty, or bigger than 32 KiB)".to_string()
                        })
                    }
                    // Read the live selection once and store it - what the watcher
                    // does on its own after the first change.
                    "clip-capture" => {
                        let store = panel.borrow().clipboard.clone();
                        let captured = store.borrow_mut().capture();
                        repaint_clips(panel);
                        Ok(if captured {
                            "stored the selection".to_string()
                        } else {
                            "no text on the clipboard, or the same one again".to_string()
                        })
                    }
                    // The same panel, opened on the feed manager instead of
                    // the agenda - what the toolbar's Feeds chip shows.
                    "feeds" => {
                        let node = panel.borrow().node.clone();
                        node.show_feeds();
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // The calendar's editor, opened on a day without a click:
                    // `new-event [date]` or `new-reminder [date]`.
                    "new-event" | "new-reminder" => {
                        let kind = if verb == "new-event" {
                            entry::Kind::Event
                        } else {
                            entry::Kind::Reminder
                        };
                        let day = args
                            .get(1)
                            .and_then(|text| entry::parse_date(text))
                            .map(|stamp| stamp.day)
                            .unwrap_or_else(|| Stamp::today().day);
                        let node = panel.borrow().node.clone();
                        node.show_editor(kind, day);
                        act(panel, osd, &settings, Action::Show);
                        Ok(String::new())
                    }
                    // What one day holds, without a card - the way "why is
                    // that row first" and "did the feed import" are answered.
                    "agenda" => {
                        let day = match args.get(1) {
                            Some(text) => entry::parse_date(text).ok_or_else(|| {
                                format!("`{text}` is not a date (the shape is 2026-11-16)")
                            })?,
                            None => Stamp::today(),
                        };
                        let panel = panel.borrow();
                        let text = {
                            let calendar = panel.calendar.borrow();
                            agenda_text(&calendar, day)
                        };
                        Ok(text)
                    }
                    // `add-event <title> <date> [HH:MM]` and
                    // `add-reminder <title> <date> <HH:MM> [lead minutes]`. They
                    // write the same store the page writes, so the card and the
                    // `status` reading agree immediately.
                    "add-event" => {
                        let title = args
                            .get(1)
                            .ok_or_else(|| "add-event wants a title".to_string())?;
                        let date = args
                            .get(2)
                            .and_then(|text| entry::parse_date(text))
                            .ok_or_else(|| {
                                "add-event wants a date after the title (2026-11-16)"
                                    .to_string()
                            })?;
                        let start = match args.get(3).and_then(|text| entry::parse_time(text)) {
                            Some((hour, minute)) => date.with_time(hour, minute),
                            None if args.get(3).is_none() => date,
                            None => return Err("the time wants the shape 09:30".to_string()),
                        };
                        let end = start.minute.map(|_| start.at_minutes(60));
                        let uid = panel
                            .borrow()
                            .calendar
                            .borrow_mut()
                            .add(Entry::event(title.clone(), start, end))
                            .map_err(|error| format!("cannot save the event: {error}"))?;
                        panel.borrow().node.refresh_calendar();
                        Ok(format!("added `{title}` ({uid})"))
                    }
                    "add-reminder" => {
                        let title = args
                            .get(1)
                            .ok_or_else(|| "add-reminder wants a title".to_string())?;
                        let date = args
                            .get(2)
                            .and_then(|text| entry::parse_date(text))
                            .ok_or_else(|| {
                                "add-reminder wants a date after the title (2026-11-16)"
                                    .to_string()
                            })?;
                        let (hour, minute) = args
                            .get(3)
                            .and_then(|text| entry::parse_time(text))
                            .ok_or_else(|| "add-reminder wants a time (09:30)".to_string())?;
                        let lead = args
                            .get(4)
                            .and_then(|text| text.parse::<i32>().ok())
                            .unwrap_or(settings.reminder_lead_minutes)
                            .clamp(0, 1440);
                        let mut item = Entry::reminder(title.clone(), date.with_time(hour, minute));
                        item.lead_minutes = Some(lead).filter(|lead| *lead > 0);
                        let uid = panel
                            .borrow()
                            .calendar
                            .borrow_mut()
                            .add(item)
                            .map_err(|error| format!("cannot save the reminder: {error}"))?;
                        panel.borrow().node.refresh_calendar();
                        Ok(format!("added `{title}` ({uid})"))
                    }
                    // `subscribe <url> [name]`: the feed is written down at once
                    // and the first download runs in the background, so the verb
                    // answers without waiting for a network.
                    "subscribe" => {
                        let url = args
                            .get(1)
                            .ok_or_else(|| "subscribe wants an address".to_string())?
                            .clone();
                        let name = args
                            .get(2)
                            .cloned()
                            .unwrap_or_else(|| store::default_name(&url));
                        let name = panel
                            .borrow()
                            .calendar
                            .borrow_mut()
                            .add_feed(&name, &url)
                            .map_err(|error| format!("cannot subscribe: {error}"))?;
                        fetch_into(state.clone(), name.clone(), url);
                        Ok(format!("subscribed `{name}` - fetching it"))
                    }
                    "refresh-feeds" => {
                        let feeds: Vec<(String, String)> = panel
                            .borrow()
                            .calendar
                            .borrow()
                            .feeds()
                            .iter()
                            .map(|feed| (feed.name.clone(), feed.url.clone()))
                            .collect();
                        for (name, url) in &feeds {
                            fetch_into(state.clone(), name.clone(), url.clone());
                        }
                        Ok(format!("refreshing {} feed(s)", feeds.len()))
                    }
                    "remove-event" => {
                        let uid = args
                            .get(1)
                            .ok_or_else(|| "remove-event wants an entry id".to_string())?;
                        let removed = panel
                            .borrow()
                            .calendar
                            .borrow_mut()
                            .remove(uid)
                            .map_err(|error| format!("cannot save the calendar: {error}"))?;
                        panel.borrow().node.refresh_calendar();
                        Ok(if removed {
                            format!("removed {uid}")
                        } else {
                            format!("no local entry {uid}")
                        })
                    }
                    // What the media page remembers having played, newest
                    // first - without a card, which is how the history is
                    // checked (and how "why is that row there" is answered).
                    // `recent clear` empties it, exactly as the page's bin does.
                    "recent" => {
                        let node = panel.borrow().node.clone();
                        if args.get(1).map(String::as_str) == Some("clear") {
                            node.clear_recent();
                            return Ok("forgot the history".to_string());
                        }
                        let tracks = node.recent_tracks();
                        if tracks.is_empty() {
                            return Ok("nothing played yet".to_string());
                        }
                        Ok(tracks
                            .iter()
                            .enumerate()
                            .map(|(index, track)| {
                                format!(
                                    "{:>2}. {} - {}{}",
                                    index + 1,
                                    track.title,
                                    track.subtitle(),
                                    if track.url.is_empty() {
                                        " (no location)"
                                    } else {
                                        ""
                                    }
                                )
                            })
                            .collect::<Vec<String>>()
                            .join("\n"))
                    }
                    other => Err(format!(
                        "unknown command `{other}` (open | tap | close | toggle | show | status | notify | media | recent [clear] | wallpaper | wallpapers | wallpaper-set | wallpaper-fit | wallpaper-next | wallpaper-mirror | wallpaper-unpin | calendar | feeds | clipboard | clips | clip-add | clip-copy | clip-pin | clip-remove | clip-clear | clip-capture | new-event | new-reminder | agenda | add-event | add-reminder | subscribe | refresh-feeds | remove-event)"
                    )),
                }
            },
        )
    };

    run(opts, build, handle)
}

/// Remember which bar this panel belongs to, and where its pill is.
///
/// The bar sends both with `open`/`tap`: the connector (the panel is drawn on
/// that screen) and the pill's rectangle inside the bar's card (that is the hot
/// zone, because the player pill is as wide as its track and cannot be derived
/// from the bar's edges). A hand-typed `open` may send neither, and then the
/// panel keeps its own fallbacks - the focused monitor and the derived strip.
fn aim(panel: &Rc<RefCell<Panel>>, osd: &Rc<Osd>, args: &[String]) {
    let (connector, rect) = hover::parse_open(args);
    let state = panel.borrow();
    if let Some(connector) = connector {
        osd.pin_output(Some(&connector));
        *state.monitor.borrow_mut() = Some(connector);
    }
    *state.pill.borrow_mut() = rect;
}

/// Show or hide the surface, and say so in the state flag while doing it.
///
/// The flag is what the bar's player pill reads to light up. It is written here
/// and nowhere else, so the two programs cannot disagree about whether the panel
/// is up.
fn act(panel: &Rc<RefCell<Panel>>, osd: &Rc<Osd>, settings: &Settings, action: Action) {
    match action {
        Action::None => {}
        Action::Show => {
            // The homescreen's small agenda and the tile's marks are about
            // *today*, and the panel may have been down for days: paint them
            // before the surface appears rather than showing a stale day.
            panel.borrow().node.clone().render_calendar();
            // Read what is playing *before* the surface appears, so the panel
            // opens with the track on it rather than with "Nothing playing" for
            // as long as the round trip takes. The same is true of the quick
            // tiles: an open homescreen that said "Off" everywhere for a moment
            // would look broken.
            poll_media(panel, true);
            poll_home(panel, settings);
            // The daemon's list, too: a notification that arrived while the panel
            // was down is exactly what the tile and the centre page are for.
            refresh_notifications(panel);
            // Bluetooth is read off the asynchronous chain: four `bluetoothctl`
            // calls are not worth parking the first frame for. The tile says
            // "…" until the answer lands (it is the one reading with no cheap
            // synchronous form).
            refresh_bluetooth(panel);
            // The shape starts as the player pill the pointer came from, and the
            // surface comes up already holding it: a panel that appeared at its
            // full size for one frame and then grew would flash. A panel that is
            // *already* up (a verb asking for another page while it is open)
            // keeps its shape - the page change animates it instead, and replaying
            // the open morph would fade the content out and in for nothing.
            let already = osd.is_visible() && panel.borrow().machine.is_open();
            if !already {
                if let Some(origin) = origin_of(&panel.borrow(), settings) {
                    panel.borrow().island.unfold(&origin, settings.hot_width);
                }
                osd.show();
            }
            state::write(&state::island_panel(), true);
        }
        Action::Hide => {
            // A card cannot be gone while the dim it opened still covers the
            // screen. `Osd::hide` would take the catcher away too as a backstop,
            // but the tap catcher is the element's, so the element says it here -
            // and every close path goes through this function.
            clear_catcher(panel, osd);
            // The panel is going away, so its next appearance has to be the
            // homescreen: a calendar page left behind would open on a stale
            // month and keep the keyboard grabbed for nothing.
            panel.borrow().node.reset_page();
            osd.set_keyboard(Keyboard::None);
            // The flag goes out first so the bar starts retracting its pills
            // while the shape is still shrinking: they are one movement.
            state::write(&state::island_panel(), false);
            let osd = osd.clone();
            panel.borrow().island.fold(move || osd.hide());
        }
    }
}

/// Where this panel unfolds from, resolved the way every zone here is: against
/// the monitor the *bar* is on, not the focused one.
///
/// A hand-typed `open` may name neither, and then the focused output and the
/// derived centre strip are the fallbacks - the player pill is as wide as its
/// track, so how wide it is cannot be guessed.
fn origin_of(panel: &Panel, settings: &Settings) -> Option<Origin> {
    let monitor = panel
        .monitor
        .borrow()
        .as_deref()
        .and_then(hover::monitor_of)
        .or_else(hover::focused_monitor)?;
    Some(Origin {
        side: Side::Centre,
        bar: settings.bar(panel.tablet.get()),
        monitor,
        pill: *panel.pill.borrow(),
    })
}

/// Put the shape where the bar's geometry now says it belongs, without animating
/// it: what a fold (or an unfolding) needs, because the bar just grew taller and
/// the shape moved with it.
fn reshape(panel: &Rc<RefCell<Panel>>, settings: &Settings) {
    let state = panel.borrow();
    if let Some(origin) = origin_of(&state, settings) {
        state.island.refresh(&origin);
    }
}

/// Travel the card from the page it was showing to the one it shows now.
///
/// The size the new page asks for is measured *after* the stack swapped its
/// visible child, and the island interpolates its rectangle to it - the card
/// grows (or shrinks) around content that is already laid out at the size it
/// will keep. The tap catcher's hole is refitted at the end, so a finger-opened
/// panel is only dim around the place the card actually ended up.
fn resize(panel: &Rc<RefCell<Panel>>, osd: &Rc<Osd>, settings: &Rc<Settings>) {
    let Some(origin) = origin_of(&panel.borrow(), settings) else {
        return;
    };
    let island = panel.borrow().island.clone();
    let panel = panel.clone();
    let osd = osd.clone();
    let settings = settings.clone();
    island.resize_to(
        &origin,
        PANEL_RESIZE,
        Some(Box::new(move || {
            if panel.borrow().catcher.get() {
                catch_taps(&panel, &osd, &settings);
            }
        })),
    );
}

/// Put the tap catcher around the panel's card (see `Osd::tap_catcher`).
///
/// The catcher is what a *finger*-opened panel gets instead of a hover: a dimmed
/// full-screen surface with the card's rectangle left open, so a tap anywhere
/// else is "close". It is armed from the `tap` verb, re-fitted by the heartbeat
/// (the card can grow when a notification or a track arrives while it is up) and
/// by a fold (the card moves down), and taken down by [`clear_catcher`] on every
/// close path.
fn catch_taps(panel: &Rc<RefCell<Panel>>, osd: &Rc<Osd>, settings: &Rc<Settings>) {
    let Some(origin) = origin_of(&panel.borrow(), settings) else {
        return;
    };
    let hole = panel.borrow().island.hole(&origin);
    let shell = Rc::downgrade(osd);
    let close_panel = panel.clone();
    let settings = settings.clone();
    osd.tap_catcher(Some(hole), move || {
        let Some(osd) = shell.upgrade() else {
            return;
        };
        let action = close_panel.borrow_mut().machine.dismiss();
        act(&close_panel, &osd, &settings, action);
    });
    panel.borrow().catcher.set(true);
}

/// Take the tap catcher down, if there is one. Nothing happens when there is
/// not - a panel opened by a pointer has no catcher, and closing it must not
/// disturb a card that is still up.
fn clear_catcher(panel: &Rc<RefCell<Panel>>, osd: &Rc<Osd>) {
    if panel.borrow().catcher.replace(false) {
        // The callback is required by the shell even when the catcher is only
        // being taken away; nothing can land on a hidden catcher to run it.
        osd.tap_catcher(None, || {});
    }
}

/// One pointer sample: read the cursor, work out whether it is over the pill or
/// over the panel, and let the machine decide what to do about it.
fn sample(panel: &Rc<RefCell<Panel>>, settings: &Rc<Settings>) -> Action {
    let Some(origin) = origin_of(&panel.borrow(), settings) else {
        return Action::None;
    };
    let Some(cursor) = hover::cursor() else {
        // The compositor did not answer. Leaving the state alone is the right
        // reaction: a panel that closed because a socket hiccupped would be worse
        // than one that stayed up a moment too long.
        return Action::None;
    };
    // The pill's hot zone is the rectangle the bar measured and sent with
    // `open`: the player is as wide as its track, so it cannot be derived. A
    // hand-typed `open` falls back to a strip in the middle of the bar, where
    // the player is. The island is the whole shape - the neck between the bar and
    // the card is material now, so a pointer on it belongs to the panel.
    let (pill, island) = panel.borrow().island.zones(&origin, settings.hot_width);
    panel.borrow_mut().machine.sample(
        pill.contains(cursor, 0.0),
        island.contains(cursor, 8.0),
        Instant::now(),
        settings.delays,
    )
}

/// Read what is playing and put it on the tile - and the header chip, which is
/// drawn from the tile's own snapshot so the two cannot disagree.
fn poll_media(panel: &Rc<RefCell<Panel>>, read_players: bool) {
    let panel = panel.borrow();
    panel.node.refresh_media(read_players);
    let playback = panel.node.playback();
    let notifications = panel.notifications.borrow().clone();
    panel.node.render_chips(playback.as_ref(), &notifications);
}

/// Ask the notification daemon for its list and paint both views from the
/// answer. The call is asynchronous and answered on the main loop; a daemon that
/// is not running (or not answering) leaves the previous snapshot on screen.
fn refresh_notifications(panel: &Rc<RefCell<Panel>>) {
    let (client, notifications, node) = {
        let panel = panel.borrow();
        (
            panel.client.clone(),
            panel.notifications.clone(),
            panel.node.clone(),
        )
    };
    client.state(move |answer| {
        let Some(answer) = answer else {
            return;
        };
        // One answer, two views. The repaint is skipped when nothing moved, so
        // the slow safety read on the heartbeat costs a bus round trip and no
        // widget work at all.
        let moved = *notifications.borrow() != answer;
        *notifications.borrow_mut() = answer.clone();
        if !moved {
            return;
        }
        node.render_notifications(&answer);
        // The header chip is painted from the same snapshot, so the two cannot
        // disagree about what is waiting.
        let playback = node.playback();
        node.render_chips(playback.as_ref(), &answer);
    });
}

/// Read the machine's own facts and paint the quick tiles and the system tile.
///
/// The CPU sampler lives in the panel because the load is a *delta*: reading it
/// from a fresh sampler would always be one reading short. Everything else is
/// the cheap one-off read `crate::home` makes.
fn poll_home(panel: &Rc<RefCell<Panel>>, settings: &Settings) {
    let home = home::read(
        &settings.network_interface,
        &settings.battery_name,
        &settings.adapter_name,
    );
    let reading = panel.borrow().sampler.borrow_mut().read();
    {
        let panel = panel.borrow();
        panel.node.render_home(&home);
        panel.node.render_system(&reading);
    }
    *panel.borrow().home.borrow_mut() = Some(home);
}

/// Re-read the bluetooth controller on its asynchronous chain and paint the
/// tile. The device list is not asked for (`limit` zero): the homescreen needs
/// the controller's state, not the rows the manager card draws.
fn refresh_bluetooth(panel: &Rc<RefCell<Panel>>) {
    let weak = Rc::downgrade(panel);
    bluetooth::refresh(0, move |state, _devices| {
        let Some(panel) = weak.upgrade() else {
            return;
        };
        let node = panel.borrow().node.clone();
        *panel.borrow().bluetooth.borrow_mut() = state;
        node.render_bluetooth_tile();
    });
}

/// Watch the clipboard history's *directory* and repaint the tray when the file
/// changes.
///
/// The watcher's store step is a different process, so what crosses between them
/// is the file - and a GIO monitor is what turns its append into a repaint without
/// a poll. The *directory* is watched rather than the file because the store
/// writes through a temp file and a rename: a file monitor would have to be
/// recreated after every write, while a directory monitor reports the rename that
/// put the new history in place.
fn watch_history(panel: Rc<RefCell<Panel>>) {
    let path = panel.borrow().clipboard.borrow().path().to_path_buf();
    let Some(directory) = path.parent().map(|directory| directory.to_path_buf()) else {
        return;
    };
    let monitor = gtk::gio::File::for_path(&directory).monitor_directory(
        gtk::gio::FileMonitorFlags::NONE,
        gtk::gio::Cancellable::NONE,
    );
    let monitor = match monitor {
        Ok(monitor) => monitor,
        Err(error) => {
            eprintln!(
                "hypr-osd-island: cannot watch {}: {error} (the tray will not follow the file)",
                directory.display()
            );
            return;
        }
    };
    {
        let panel = Rc::downgrade(&panel);
        monitor.connect_changed(move |_, file, _, _| {
            // Everything else in that directory is the store's temp file on its
            // way to the rename: repainting for it would draw the old history
            // once more, a moment before drawing the new one.
            if file.path().as_deref() != Some(path.as_path()) {
                return;
            }
            if let Some(panel) = panel.upgrade() {
                panel.borrow().node.clone().refresh_clipboard();
            }
        });
    }
    // The monitor is what keeps the watch alive; `Panel` owns it for the session.
    *panel.borrow().history.borrow_mut() = Some(monitor);
}

/// Whether this tick is the one for an interval (the bar's `every`, which this
/// panel needs for the same reason: the interval is in milliseconds and the
/// heartbeat may not be).
fn every(count: u64, interval_ms: u64, tick: Duration) -> bool {
    let tick_ms = tick.as_millis().max(1) as u64;
    count.is_multiple_of((interval_ms / tick_ms).max(1))
}

/// What `clips` prints: the history as the tray has it, one line per copy, with
/// the id its verbs take. Read fresh from the file, because the verb's job is to
/// answer for the history and not for the last paint of a card that may be down.
fn clips_text(panel: &Panel) -> String {
    panel.clipboard.borrow_mut().reload();
    let store = panel.clipboard.borrow();
    let entries = store.entries();
    let pinned = entries.iter().filter(|entry| entry.pinned).count();
    let now = notify::now_seconds();
    let mut text = format!(
        "{} copied · {pinned} pinned · limit {} · {}",
        entries.len(),
        store.limit(),
        if panel.watch.borrow().is_some() {
            "watching the clipboard"
        } else {
            "no watcher (island.conf: clipboard)"
        }
    );
    for entry in entries {
        text.push_str(&format!(
            "\n  {}  {:<7}  {:<6}  {}{}",
            entry.id,
            entry.kind().word(),
            entry.age(now),
            entry.preview(),
            if entry.pinned { "  [pinned]" } else { "" }
        ));
    }
    text
}

/// The id a clipboard verb was given. One error message, so every one of them
/// says the same thing about what it wants.
fn clip_id(arg: Option<&String>) -> Result<u64, String> {
    arg.and_then(|text| text.trim().parse::<u64>().ok())
        .ok_or_else(|| "that verb wants a copy id (see `clips`)".to_string())
}

/// Repaint the tray after a verb changed the history, so a page that is up is
/// already right when the command answers.
fn repaint_clips(panel: &Rc<RefCell<Panel>>) {
    panel.borrow().node.clone().refresh_clipboard();
}

/// What one day holds, one line per entry - the `agenda` verb's answer.
fn agenda_text(calendar: &Calendar, day: Stamp) -> String {
    let entries = calendar.entries_on(day.day);
    let mut text = format!(
        "{} · {} {}",
        day.date_label(),
        entries.len(),
        if entries.len() == 1 {
            "entry"
        } else {
            "entries"
        }
    );
    for entry in entries {
        let origin = match &entry.feed {
            Some(feed) => format!("{} · {feed}", entry.kind.word()),
            None => entry.kind.word().to_string(),
        };
        text.push_str(&format!(
            "\n  {}  {}  ({origin}){}",
            entry.stamp_on(day.day).time_label(),
            entry.title,
            if entry.done { " done" } else { "" }
        ));
    }
    text
}

/// Download one feed in the background and put it on both calendar surfaces when
/// it answers. The panel state is a `OnceCell`, so a fetch that outlives a
/// shutting-down daemon simply finds nothing to update.
fn fetch_into(panel: Rc<OnceCell<Rc<RefCell<Panel>>>>, name: String, url: String) {
    store::fetch(&url, move |result| {
        let Some(state) = panel.get() else {
            return;
        };
        let node = state.borrow().node.clone();
        match result {
            Ok(text) => match state
                .borrow()
                .calendar
                .borrow_mut()
                .store_feed(&name, &text)
            {
                Ok(count) => eprintln!("hypr-osd-island: {name}: {count} entries"),
                Err(error) => {
                    state
                        .borrow()
                        .calendar
                        .borrow_mut()
                        .store_feed_error(&name, &error);
                    eprintln!("hypr-osd-island: {name}: {error}");
                }
            },
            Err(error) => {
                state
                    .borrow()
                    .calendar
                    .borrow_mut()
                    .store_feed_error(&name, &error);
                eprintln!("hypr-osd-island: {name}: {error}");
            }
        }
        node.refresh_calendar();
    });
}

/// What `status` prints: what the panel would show, whether or not it is up.
fn status(panel: &Panel, settings: &Settings) -> String {
    // Read now rather than reporting the last poll: this verb's job is to say
    // what the panel *would* show, and the panel may have been down for hours.
    // It is the same read the heartbeat makes while the panel is up - and reading
    // the tile is also what leaves it up to date for the next time it opens.
    panel.node.refresh_media(true);
    let playback = panel.node.playback();
    // What the Media row's buttons are set to, and which player they are aimed at.
    let controls = match &playback {
        Some(playback) => format!(
            "shuffle {} · repeat {} · volume {}",
            if playback.shuffle { "on" } else { "off" },
            playback.repeat.verb().to_lowercase(),
            match playback.volume {
                Some(level) => format!("{}%", (level * 100.0).round() as i32),
                None => "not reported".to_string(),
            }
        ),
        None => "nothing to control".to_string(),
    };
    let players = panel.node.players_list();
    let following = match panel.node.target().name() {
        Some(name) => format!("following {name}"),
        None => "following the active player".to_string(),
    };
    let players_line = if players.is_empty() {
        "none running".to_string()
    } else {
        format!("{} · {following}", players.join(", "))
    };
    // What the media page's rows would draw: the history is the file, not the
    // card, so this answers with the panel down as well.
    let tracks = panel.node.recent_tracks();
    let recent_line = if tracks.is_empty() {
        "nothing played yet".to_string()
    } else {
        format!(
            "{} remembered · {}",
            tracks.len(),
            tracks
                .iter()
                .take(3)
                .map(|track| track.title.clone())
                .collect::<Vec<String>>()
                .join(" · ")
        )
    };
    let now = glib::DateTime::now_local().ok();
    let format = |pattern: &str| {
        now.as_ref()
            .and_then(|now| now.format(pattern).ok())
            .map(|text| text.to_string())
            .unwrap_or_default()
    };
    // The rows the tile would draw, from the snapshot the daemon last sent.
    // (A daemon that stops answering leaves the last answer on screen; `status`
    // reports that snapshot rather than blocking the shell on a bus round trip.)
    let state = panel.notifications.borrow().clone();
    let latest = if state.items.is_empty() {
        "nothing waiting".to_string()
    } else {
        let now = notify::now_seconds();
        state
            .items
            .iter()
            .map(|item| format!("{} · {} · {}", item.app, item.title(), item.age(now)))
            .collect::<Vec<_>>()
            .join("\n           ")
    };

    // The homescreen's own readings, read now for the same reason: this verb
    // answers with the card down. The bluetooth chain is the blocking form
    // (`now`), which is exactly what a status read is for.
    let home = home::read(
        &settings.network_interface,
        &settings.battery_name,
        &settings.adapter_name,
    );
    let (controller, _) = bluetooth::now(0);
    let reading = system::read_now();
    let hour = now
        .as_ref()
        .map(|now| now.hour().clamp(0, 23) as u32)
        .unwrap_or(0);
    let battery = home.battery.map_or_else(
        || "none".to_string(),
        |battery| {
            format!(
                "{}% {}",
                battery.percent,
                match battery.charging {
                    hardware::Charging::Yes => "charging",
                    hardware::Charging::Full => "charged",
                    hardware::Charging::Plugged => "plugged in",
                    hardware::Charging::No => "on battery",
                }
            )
        },
    );
    let sound = home.volume.map_or_else(
        || "none".to_string(),
        |volume| {
            format!(
                "{}%{}",
                volume.percent,
                if volume.muted { " muted" } else { "" }
            )
        },
    );
    let microphone = home.microphone.map_or_else(
        || "none".to_string(),
        |microphone| {
            if microphone.muted {
                "muted".to_string()
            } else {
                "live".to_string()
            }
        },
    );
    let system_line = format!(
        "cpu {:.0}% · memory {:.0}% · {}",
        reading.cpu,
        reading.memory,
        match reading.temperature {
            Some(temperature) => format!("{temperature:.0}°C"),
            None => "no temperature sensor".to_string(),
        }
    );
    let calendar_line = {
        let calendar = panel.calendar.borrow();
        let today = Stamp::today();
        let count = calendar.count_on(today.day);
        let feeds = calendar.feeds().len();
        let mut line = format!(
            "{count} today · {feeds} feed{}",
            if feeds == 1 { "" } else { "s" }
        );
        if let Some(next) = calendar.next(today.day, Stamp::now_minute()) {
            line.push_str(&format!(" · next {next}"));
        }
        line
    };
    [
        match origin_of(panel, settings) {
            Some(origin) => {
                let (_, island) = panel.island.zones(&origin, settings.hot_width);
                format!(
                    "panel      {:.0},{:.0} {:.0}x{:.0} - one shape, from the bar's top edge",
                    island.x, island.y, island.width, island.height
                )
            }
            None => "panel      no shape - the compositor did not answer hyprctl".to_string(),
        },
        format!(
            "state      {}",
            if panel.machine.is_open() {
                "open"
            } else {
                "closed"
            }
        ),
        format!(
            "page       {}",
            match panel.node.page() {
                Page::Media => "media",
                Page::Wallpaper => "wallpaper",
                Page::Calendar => "calendar",
                Page::Notify => "notifications",
                Page::Clips => "clipboard",
                Page::Home => "home",
            }
        ),
        format!(
            "clock      {} · {}",
            format("%H:%M"),
            format("%A, %d %B %Y")
        ),
        format!(
            "home       {} · battery {battery} · sound {sound} · mic {microphone} · power {}",
            home.greeting(hour),
            home.power.as_deref().unwrap_or("no daemon")
        ),
        format!("wireless   {}", home.wifi.state()),
        format!("system     {system_line}"),
        format!("calendar   {calendar_line}"),
        format!("bluetooth  {}", controller.state()),
        format!(
            "media      {}",
            playback
                .as_ref()
                .map(|playback| {
                    let progress = if playback.length > 0 {
                        format!(" · {} / {}", playback.elapsed(), playback.total())
                    } else {
                        String::new()
                    };
                    format!(
                        "{}{}{progress}",
                        playback.track.summary(),
                        if playback.playing { "" } else { " (paused)" }
                    )
                })
                .unwrap_or_else(|| "nothing playing".to_string())
        ),
        format!("controls   {controls}"),
        format!("players    {players_line}"),
        format!("recent     {recent_line}"),
        // The wallpaper page's own reading: hyprpaper, one picture per output,
        // and what its library holds - the first thing to look at when a picture
        // change seems to have done nothing.
        format!(
            "wallpaper  {}",
            panel.node.wallpaper_status().replace('\n', "\n           ")
        ),
        format!(
            "notified   {} waiting, dnd {}",
            state.count(),
            if state.dnd { "on" } else { "off" }
        ),
        format!("latest     {latest}"),
        format!("clipboard  {}", {
            let store = panel.clipboard.borrow();
            let entries = store.entries();
            let pinned = entries.iter().filter(|entry| entry.pinned).count();
            let newest = entries.first().map_or_else(
                || "nothing copied".to_string(),
                |entry| {
                    format!(
                        "{} · {} · {}",
                        entry.kind().word(),
                        entry.age(notify::now_seconds()),
                        entry.preview()
                    )
                },
            );
            format!(
                "{} copied, {pinned} pinned, limit {} · {newest}",
                entries.len(),
                store.limit()
            )
        }),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interval_shorter_than_the_tick_is_every_tick() {
        let tick = Duration::from_millis(1000);
        // 700 ms cannot be honoured by a 1 s heartbeat, so it happens every tick
        // rather than never.
        assert!(every(1, 700, tick));
        // A whole number of ticks is counted properly.
        assert!(!every(1, 2000, tick));
        assert!(every(2, 2000, tick));
        assert!(every(7, 7000, tick));
    }

    /// The bar this panel hangs from, as `island.conf` and the bar's own defaults
    /// describe it on the laptop side of the fold.
    fn bar(height: f64) -> BarGeometry {
        BarGeometry {
            height,
            margin_top: 8.0,
            margin_x: 12.0,
            gap: 6.0,
        }
    }

    /// The monitor this desktop has: 1368x912 logical, *away from the layout
    /// origin* - which is the point, because the hole has to be monitor-relative.
    fn monitor() -> hover::Rect {
        hover::Rect {
            x: 1903.0,
            y: 1440.0,
            width: 1368.0,
            height: 912.0,
        }
    }

    /// The origin this panel would unfold from on that bar.
    fn place(height: f64) -> Origin {
        Origin {
            side: Side::Centre,
            bar: bar(height),
            monitor: monitor(),
            pill: None,
        }
    }

    #[test]
    fn the_tap_catcher_leaves_the_card_open_in_monitor_coordinates() {
        let hole = place(52.0).hole((476.0, 300.0));
        // The card's own size is what the element measured.
        assert_eq!(hole.width, 476);
        assert_eq!(hole.height, 300);
        // Centred on the monitor, measured from *its* top-left corner - a hole
        // in the layout's coordinates would be dim over the whole card.
        assert_eq!(hole.x, (1368 - 476) / 2);
        // And its top edge is past the tablet bar and the panel's one gap: the
        // shape's own neck above it is fill, not room the card keeps back.
        assert_eq!(hole.y, 8 + 52 + 6);
    }

    #[test]
    fn a_fold_moves_the_hole_down_with_the_bar() {
        // The same panel at the laptop's 40px bar and at the tablet's taller one:
        // the panel hangs lower, and so does the hole that must stay over it.
        let laptop = place(40.0).hole((476.0, 300.0));
        let folded = place(40.0 + f64::from(TOUCH_HEIGHT_EXTRA)).hole((476.0, 300.0));
        assert_eq!(folded.y - laptop.y, TOUCH_HEIGHT_EXTRA);
        assert_eq!(folded.height, laptop.height);
    }
}
