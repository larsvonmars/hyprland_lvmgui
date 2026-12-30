//! The island panel: the desktop's homescreen.
//!
//! What used to be a player popup with a calendar is now the panel the bar's
//! middle hands over to - a homescreen in the shape of the rice this desktop
//! follows: a rail of the island's own pages down the left, a greeting and the
//! clock across the top, a grid of quick switches, the player, the notification
//! hub and the calendar below, and the other programs along the bottom edge.
//!
//! ```text
//!  ┌─ rail ─┬───────────────────────────────────────────────────────────┐
//!  │  ◉     │  (L) Good morning, Lars                      11:49         │
//!  │  ▦     │      Sunday, 16 November 2026          [87%] [playing]    │
//!  │  ♪     │ ─────────────────────────────────────────────────────────  │
//!  │  ♥     │ ┌ wifi ┐┌ bt ┐┌ dnd ┐┌ now playing ─────────────┐         │
//!  │        │ ┌sound ┐┌ mic┐┌ pwr ┐│ cover, track, progress,  │         │
//!  │        │ └──────┘└────┘└─────┘│ transport, players       │         │
//!  │        │ ┌ notifications ──────┐└──────────────────────────┘        │
//!  │        │ │ newest rows         │┌ calendar ──────────────────┐      │
//!  │        │ └─────────────────────┘│ month grid                 │      │
//!  │        │ ┌ system ─────────────┐└────────────────────────────┘      │
//!  │        │ │ cpu/ram/temp meters │                                │   │
//!  │        │ └─────────────────────┘                                │   │
//!  ├────────┴───────────────────────────────────────────────────────────┤
//!  │ [System] [Sound] [Bluetooth] [Settings]                            │
//!  └────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! The **rail** is this card's own navigation: Home, Media, Wallpaper, Calendar,
//! Notifications and Clips are pages of the island, drawn in the same card, and
//! the page that is showing wears the accent. The **bottom row** is the other
//! programs - System (`hypr-osd-stats`), Sound (`hypr-osd-volume`), Bluetooth
//! (`hypr-osd-bluetooth`) and Settings (`hypr-osd-settings`) - and a press there
//! folds this panel and opens the card that owns that part of the desktop, which
//! is what the whole rail used to do. The homescreen is the overview, so a card
//! that is not a page here is handed over rather than duplicated. The **quick
//! tiles** are the part that *is* a control: the Wi-Fi tile opens the network
//! page (joining a network needs a keyboard), and bluetooth power,
//! do-not-disturb, the sink's mute, the microphone's mute and the power profile
//! are flipped from here.
//!
//! The rail's **Media** page is the same player grown up (see `crate::media`): a
//! record turning in the accent's light, the track in the card's own voice, the
//! tile's three controls at a size a page has room for, the tracks the panel has
//! heard (with a click that asks the player to open one again), and the two
//! players this desktop usually starts from here. Its width is the homescreen's,
//! so moving between the two changes the words and the height, not the card.
//!
//! The rail's **Wallpaper** page is the desktop's background as pictures (see
//! `crate::wallpaper`): hyprpaper's config drawn as a hero of the picture in
//! force, a chip per output so each screen can wear its own, and a grid of
//! thumbnails from the library. It is the page the settings window used to carry
//! as ten rows of `key = value`, moved to where a picture can be looked at.
//!
//! The view paints what it is handed and runs the commands its buttons mean.
//! Reading the quick tiles is `main`'s business (`crate::home`), with one
//! deliberate exception: the media tile reads the player itself, because two of
//! its controls change what it shows from the inside. A click on the progress bar
//! seeks, and a click on a player chip follows another player; only the tile
//! knows either happened, so the tile is what reads again (and `main` reads *the
//! tile* when it paints the header chip).
//!
//! One detail follows from the hover design: the panel's width is what its hot
//! zone is measured against, so a widget that wants more room than it was given
//! is a bug and not a layout surprise. Every label a track, a notification or a
//! tile can fill in is therefore capped with [`text::cap_width`].
//!
//! The card itself - the fill, the border, the shadow, the 22px radius - is the
//! shell's (`box.card` in `base.css`), because this panel is a card like every
//! OSD in the collection; what is here is only what goes inside one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::bluetooth;
use hypr_osd_core::icons::names;
use hypr_osd_core::mpris::{self, Direction, Playback, Player, Repeat};
use hypr_osd_core::system::{Reading as SystemReading, TEMP_CRIT, TEMP_WARN};
use hypr_osd_core::timer::Timer;
use hypr_osd_core::{art, hardware, icons, text};

use crate::calendar::entry::{Entry, Kind, Stamp};
use crate::calendar::store::Calendar;
use crate::calendar::view::CalendarPage;
use crate::calendar::Month;
use crate::centre::NotificationCentre;
use crate::clipboard::ClipboardPage;
use crate::home::{self, Home, Wifi};
use crate::media::{self, Disc, Recent};
use crate::wallpaper::WallpaperPage;
use crate::Settings;
use hypr_osd_core::clipboard::Store as ClipboardStore;
use hypr_osd_core::notify::{self, Item, State};

/// How large the panel's own marks are drawn. Three sizes, because they answer
/// three questions: a heading's or a chip's icon sits beside a 10px word and is
/// part of it, a quick tile's mark is what the eye lands on first, and the
/// transport and calendar buttons are what the pointer aims at.
const SMALL_ICON: i32 = 12;
const TILE_ICON: i32 = 17;
const RAIL_ICON: i32 = 18;
const BUTTON_ICON: i32 = 14;

/// The cover: a square tile at the same 12px radius as every other nested
/// surface, with the stand-in drawn on it when a player reports no artwork (or
/// artwork that cannot be fetched).
const ART: i32 = 48;
const ART_ICON: i32 = 22;
/// The gap between the cover and the two lines of text beside it.
const ART_GAP: i32 = 10;
/// The media *page*'s controls are the tile's at a size a page has room for: the
/// transport marks and the play button are what the pointer aims at there.
const PAGE_ICON: i32 = 20;
/// The artwork in a recently-played card, the gap beside it, and the padding the
/// card puts around both (`box.recent-card` in `island.css`).
const RECENT_ART: i32 = 44;
const RECENT_GAP: i32 = 9;
const RECENT_PAD: i32 = 8;
/// How narrow a recently-played card may get before the row drops one, and how
/// many cards the page draws at most. The history keeps more than the page shows
/// (`media::CAP`), so a track promoted back to the front does not push another
/// out of the file just because a card is narrow. 150px is what a title needs
/// before it is all ellipsis: the card is a cover and about fourteen characters.
const RECENT_MIN: i32 = 150;
const RECENT_MAX: usize = 5;
/// What one player chip may ask for, in pixels.
const PLAYER_CHIP: i32 = 72;
/// How long a volume drag has to settle before it reaches the player. A drag
/// asks for a new level every pixel, and every one of them would be a
/// `playerctl` process.
const VOLUME_SETTLE: Duration = Duration::from_millis(180);

/// The numbers a notification row is measured against. The first two are the
/// horizontal padding of `box.tile` and `box.notif-row` in `island.css`, and the
/// third is the icon badge plus the gap beside it: a row's text column is what is
/// left of the panel's left column once they are taken off.
const TILE_PAD_X: i32 = 10;
const ROW_PAD_X: i32 = 6;
const ROW_ART: i32 = 24 + 8;
/// The width of the age at the end of a row's first line - `59 min` is the
/// longest it ever gets.
const ROW_AGE: i32 = 38;

/// How much room a quick tile gives its icon before the words begin, and the
/// padding the tile puts around both (`box.quick-tile` in `island.css`). The
/// state line's cap is worked out from these, so a long SSID cannot widen the
/// card whose width the hover zone is measured against.
const QUICK_ICON: i32 = TILE_ICON + 8;
const QUICK_PAD_X: i32 = 9;

/// The three resource meters in the system tile: how wide the mark and the
/// number are held, so the three bars start and end on the same column.
const METRIC_MARK: i32 = 58;
const METRIC_VALUE: i32 = 40;
const METRIC_ICON: i32 = 11;

/// The weekday headings, Monday first - the same order [`Month::weeks`] lays the
/// grid out in.
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// The homescreen's small agenda: how many of today's entries it lists, and how
/// wide the time column in front of each title is. Three rows is what makes the
/// tile a glance; the rest is a "+N more" and one click away.
const MINI_ROWS: usize = 3;
const MINI_TIME: i32 = 42;

/// How long a page takes to fade into the next one. The card's own morph is
/// slightly longer (`PANEL_RESIZE` in `main`), so the content has settled by the
/// time the shape arrives - a fade that outlives the card reads as a stall.
const PAGE_FADE_MS: u32 = 220;

/// How a quick tile is coloured: the default surface, the accent for something
/// that is *on*, and the warning colour for a switch that is holding something
/// back - the same three states the chips use.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TileState {
    Off,
    On,
    Warn,
}

/// One quick switch: a mark, its name, and the one line that says what it is
/// doing. Held together so a repaint can change all three in place - rebuilding
/// the grid every three seconds would take the button out from under a pointer
/// that is resting on it.
struct QuickTile {
    button: gtk::Button,
    icon: gtk::Image,
    state: gtk::Label,
}

impl QuickTile {
    fn new(icon: &str, name: &str, width: i32, state_width: i32) -> Self {
        let icon = icons::lucide(icon, TILE_ICON);
        icon.add_css_class("quick-icon");
        icon.set_valign(gtk::Align::Center);

        let name = gtk::Label::new(Some(name));
        name.add_css_class("quick-name");
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&name, width - QUICK_ICON - 2 * QUICK_PAD_X);
        let state = gtk::Label::new(None);
        state.add_css_class("quick-state");
        state.set_xalign(0.0);
        state.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&state, state_width);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        words.append(&name);
        words.append(&state);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&icon);
        row.append(&words);

        let button = gtk::Button::new();
        button.add_css_class("quick-tile");
        button.set_child(Some(&row));
        button.set_focus_on_click(false);
        button.set_can_focus(false);
        button.set_size_request(width, -1);

        QuickTile {
            button,
            icon,
            state,
        }
    }

    /// Paint the tile. The button itself is what the classes are set on, so the
    /// whole surface tints - a state worth seeing from across the card.
    fn set(&self, icon: &str, state: &str, class: TileState, tooltip: &str) {
        icons::set_lucide(&self.icon, icon, TILE_ICON);
        self.state.set_text(state);
        set_class(&self.button, "on", class == TileState::On);
        set_class(&self.button, "warn", class == TileState::Warn);
        self.button.set_tooltip_text(Some(tooltip));
    }

    fn set_enabled(&self, enabled: bool) {
        self.button.set_sensitive(enabled);
    }
}

/// One of the bottom row's links: the button, the program it opens and the verb
/// it passes. Collected while the row is built because the click handler needs
/// the view's `dismiss`, which exists only after the whole view does.
type Outbound = (gtk::Button, String, Vec<String>);

/// Which page of the card is showing. The homescreen is the island itself; the
/// others are its own pages, drawn in the same card so they read as the island
/// grown up rather than as a second window. `Media` is the player grown up - the
/// record, the words, the transport at page size and what was played before (see
/// `crate::media`) - `Wallpaper` the desktop's background as pictures (`crate::wallpaper`),
/// and `Clips` the clipboard history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Media,
    Wallpaper,
    Calendar,
    Notify,
    Clips,
}

/// Told which page is showing; `main` pins the panel while a page is up (and
/// takes the keyboard while the calendar is, see
/// [`IslandView::set_on_page`]).
type PageCallback = Rc<dyn Fn(Page)>;

pub struct IslandView {
    /// The panel's content: the card's child.
    pub root: gtk::Box,
    /// The greeting the user is addressed by; the date sits under it.
    user: String,
    greeting: gtk::Label,
    date: gtk::Label,
    clock: gtk::Label,
    /// The battery chip beside the clock, and the state chips the header
    /// rebuilds (`playing`, unread, DND).
    battery_chip: gtk::Label,
    chips: gtk::Box,
    /// The six quick switches.
    wifi_tile: QuickTile,
    bluetooth_tile: QuickTile,
    dnd_tile: QuickTile,
    sound_tile: QuickTile,
    microphone_tile: QuickTile,
    power_tile: QuickTile,
    /// The system tile: three readings and the meters under them.
    cpu_value: gtk::Label,
    cpu_bar: gtk::ProgressBar,
    memory_value: gtk::Label,
    memory_bar: gtk::ProgressBar,
    temperature_value: gtk::Label,
    temperature_bar: gtk::ProgressBar,
    /// The last bluetooth reading, shared with `main` so the tile's click has
    /// something to toggle *from* without a blocking read.
    bluetooth: Rc<RefCell<bluetooth::Bluetooth>>,
    /// What the rail's Home button does when the homescreen is already showing:
    /// close this panel. Set by `main` once the hover machine exists (the view is
    /// built first), so Home has a real way out instead of spawning a second
    /// `hypr-osd-island` - and so a panel a *finger* opened (it is pinned, and
    /// has no pointer to leave with) can be put away from the inside.
    on_dismiss: RefCell<Option<Rc<dyn Fn()>>>,
    /// The rail's buttons, with the page each one shows: the accent follows the
    /// page, so they are kept rather than found by walking the widget tree.
    rail_buttons: Vec<(gtk::Button, Page)>,
    /// The media tile: the cover and the two lines beside it, the progress bar,
    /// the five transport buttons, the player's own volume and the chips that
    /// choose which player this is.
    art: gtk::Stack,
    cover: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
    /// The three controls, once per player surface. One set of builders serves
    /// the tile and the page ([`SeekBlock`], [`TransportRow`], [`VolumeRow`]): a
    /// seek is a seek wherever it is drawn, and a second copy of the arithmetic
    /// that turns a click on the bar into a second of the track would be a second
    /// place to be wrong.
    seek: SeekBlock,
    transport: TransportRow,
    volume: VolumeRow,
    page_seek: SeekBlock,
    page_transport: TransportRow,
    page_volume: VolumeRow,
    /// The media page: the record, the track's name in the card's own voice, the
    /// chip that says what the player is doing, and the rows of what it played
    /// before.
    disc: Rc<Disc>,
    page_title: gtk::Label,
    page_artist: gtk::Label,
    page_album: gtk::Label,
    page_state: gtk::Label,
    /// The page's inner width - what its labels are capped to, because a wrapped
    /// or over-long label would widen the card, and the card's width is what the
    /// panel's hover zone is measured against.
    page_width: i32,
    recent_row: gtk::Box,
    recent_empty: gtk::Label,
    /// The tracks this panel has heard, newest first, and the keys of the cards
    /// the row is drawing - the second is what keeps a poll from rebuilding five
    /// buttons twice a second.
    recent: RefCell<Recent>,
    recent_keys: RefCell<Vec<String>>,
    /// The chips that choose the player. Empty, and hidden, unless something
    /// else is running. One row per player surface: the tile's and the page's.
    players_row: gtk::Box,
    page_players_row: gtk::Box,
    /// What the tile is showing, and which player its buttons are aimed at -
    /// held as shared handles because they are what a *click* inside the tile
    /// changes, and the handlers are built before this view exists.
    playback: Rc<RefCell<Option<Playback>>>,
    target: Rc<RefCell<Player>>,
    /// The players that can be controlled, re-read on the caller's slower clock
    /// (`read_players` in [`IslandView::refresh_media`]).
    players: RefCell<Vec<String>>,
    /// `mpris:artUrl` currently on the cover, so a slow download cannot paint
    /// itself over the track that replaced it.
    art_url: RefCell<String>,
    /// Whether a volume drag is in flight. While it is, the slider belongs to the
    /// pointer: the poll may not pull it back under the finger, and the level the
    /// drag settles on is what reaches the player a moment later (see
    /// [`VOLUME_SETTLE`]).
    settling: Rc<Cell<bool>>,
    notif_count: gtk::Label,
    /// Where the notification rows are built.
    notif_rows: gtk::Box,
    /// The age label of every row, with the notification it belongs to: the one
    /// part of a row that has to change while nothing else does.
    ages: RefCell<Vec<(gtk::Label, Item)>>,
    /// The daemon's list, as of the last repaint - what the DND chip toggles
    /// *from* without a round trip, and what the full page draws.
    notifications: Rc<RefCell<State>>,
    /// How many rows the tile draws, and how wide the column they sit in is.
    rows: usize,
    column_width: i32,
    /// The calendar tile's inner width, for capping its rows.
    calendar_width: i32,
    notif_actions: gtk::Box,
    dnd: gtk::Button,
    clear: gtk::Button,
    calendar_title: gtk::Label,
    calendar_grid: gtk::Grid,
    /// The one line under the small grid that says whether the full calendar has
    /// anything for today - and the reason the grid is worth clicking.
    calendar_summary: gtk::Label,
    /// Today's next few entries under the summary - the homescreen's small
    /// agenda, and the part that makes the tile useful without a click.
    calendar_list: gtk::Box,
    /// The day the small grid was last painted for, so a clock tick that crosses
    /// midnight can repaint today's list instead of leaving yesterday's up.
    today: Cell<i32>,
    month: RefCell<Month>,
    /// The homescreen, the media, calendar and notification pages, and the
    /// stores the last two read.
    pages: gtk::Stack,
    calendar_page: Rc<CalendarPage>,
    centre: Rc<NotificationCentre>,
    clipboard_page: Rc<ClipboardPage>,
    /// The desktop's background as pictures - the page the settings window used
    /// to carry as rows of hyprpaper options.
    wallpaper_page: Rc<WallpaperPage>,
    calendar: Rc<RefCell<Calendar>>,
    /// Told which page is now showing. `main` sets it: the panel is pinned (and
    /// the calendar is typed into) while a page is up, and handed back to the
    /// pointer for the homescreen.
    on_page: RefCell<Option<PageCallback>>,
}

impl IslandView {
    pub fn new(
        settings: &Rc<Settings>,
        bluetooth: Rc<RefCell<bluetooth::Bluetooth>>,
        calendar: Rc<RefCell<Calendar>>,
        client: Rc<notify::Client>,
        notifications: Rc<RefCell<State>>,
        clipboard: Rc<RefCell<ClipboardStore>>,
    ) -> Rc<IslandView> {
        // The two handles a click inside the media tile reaches: which player the
        // tile follows, and the snapshot it is drawn from. They exist before the
        // widgets because the widgets' handlers capture them - and they are held
        // as shared handles rather than as fields for the same reason (the fields
        // only exist once the whole view does).
        let target: Rc<RefCell<Player>> = Rc::new(RefCell::new(Player::Active));
        let playback: Rc<RefCell<Option<Playback>>> = Rc::new(RefCell::new(None));
        let settle: Rc<Timer> = Rc::new(Timer::new());
        let settling: Rc<Cell<bool>> = Rc::new(Cell::new(false));

        // ---- the rail: the panel's own pages, one press away ---------------
        // The rail is a page switch, not a dock: every button here shows a page
        // of *this* card. The cards that are not pages of the island sit in the
        // bottom row instead (see "the bottom row" below), where a press leaves
        // the panel rather than moving inside it - the two used to share this
        // column, and a dock that mixed "go there" with "close this and open
        // that" gave no clue which a button would do.
        let mut rail_buttons: Vec<(gtk::Button, Page)> = Vec::new();
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 4);
        rail.add_css_class("rail");
        rail.set_size_request(settings.rail_width, -1);

        for (icon, label, tooltip, page) in [
            // Home is where the panel already is, and it wears the accent at
            // build time because the homescreen is what the card opens on.
            (names::GRID, "Home", "Home", Page::Home),
            // The player's own page: the same tile's controls, a record that turns,
            // and the tracks the panel has heard.
            (names::MUSIC, "Media", "Media", Page::Media),
            // The desktop's background, as pictures: hyprpaper's own config, a
            // grid of what the library holds, and one picture per output. It used
            // to be a page of eighty rows in the settings window, which is a bad
            // place to choose a picture from - you cannot see one there.
            (names::DISPLAY, "Wall", "Wallpaper", Page::Wallpaper),
            // The clock mark rather than a calendar drawing: Lucide carries no
            // calendar in this bundle, and a clock is what a calendar is read
            // against.
            (names::CLOCK, "Calendar", "Calendar", Page::Calendar),
            // The word, not the sentence: the rail is 52px of usable width and
            // the tooltip carries the rest.
            (names::BELL, "Notify", "Notifications", Page::Notify),
            // The clipboard tray: the last page, beside the notification centre.
            // `Clips` rather than `Clipboard`, for the same reason `Notify` is not
            // `Notifications` - the rail has room for five letters.
            (names::CLIPBOARD, "Clips", "Clipboard history", Page::Clips),
        ] {
            let button = rail_button(icon, label, page == Page::Home);
            button.set_tooltip_text(Some(tooltip));
            rail.append(&button);
            rail_buttons.push((button, page));
        }

        // ---- header: who, when, and what the machine is doing --------------
        // The avatar is a letter tile, the same stand-in the switcher and the
        // notification rows use for an application whose icon cannot be had. It
        // is the account's initial, which is enough to make the panel feel
        // addressed to somebody without reading a picture.
        let user = home::user();
        let avatar_letter = gtk::Label::new(Some(&text::initial(&user)));
        avatar_letter.add_css_class("avatar-letter");
        avatar_letter.set_halign(gtk::Align::Center);
        avatar_letter.set_valign(gtk::Align::Center);
        avatar_letter.set_vexpand(true);
        let avatar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        avatar.add_css_class("avatar");
        avatar.set_size_request(38, 38);
        avatar.set_halign(gtk::Align::Start);
        avatar.set_valign(gtk::Align::Center);
        avatar.append(&avatar_letter);

        let greeting = gtk::Label::new(None);
        greeting.add_css_class("greeting");
        greeting.set_xalign(0.0);
        let date = gtk::Label::new(None);
        date.add_css_class("island-date");
        date.set_xalign(0.0);
        let heading = gtk::Box::new(gtk::Orientation::Vertical, 1);
        heading.set_valign(gtk::Align::Center);
        heading.set_hexpand(true);
        heading.append(&greeting);
        heading.append(&date);

        // The battery is a reading rather than a switch, so it is a chip beside
        // the clock instead of a quick tile - and it is hidden on a machine that
        // has no battery at all.
        let battery_chip = gtk::Label::new(None);
        battery_chip.add_css_class("chip");
        battery_chip.add_css_class("accent");
        battery_chip.set_valign(gtk::Align::Center);
        battery_chip.set_visible(false);

        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chips.add_css_class("chips");
        chips.set_valign(gtk::Align::Center);

        let clock = gtk::Label::new(None);
        clock.add_css_class("island-clock");
        clock.set_xalign(1.0);
        clock.set_valign(gtk::Align::Center);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("island-header");
        header.append(&avatar);
        header.append(&heading);
        // The battery is a reading and lives outside `chips`: that box is
        // rebuilt from scratch on every repaint (see `render_chips`), and a
        // reading would be thrown away with it.
        header.append(&battery_chip);
        header.append(&chips);
        header.append(&clock);

        // ---- the quick switches --------------------------------------------
        // Six tiles in two rows of three: the radio and the two sound endpoints
        // are switches, the Wi-Fi tile opens the page that can join a network,
        // and the power tile cycles the profile. Every tile is the same size and
        // every label is capped, because the card's width is what the panel's
        // hover zone is measured against.
        let quick_width = ((settings.left_width - 16) / 3).max(80);
        let quick_state = (quick_width - QUICK_ICON - 2 * QUICK_PAD_X).max(40);
        let wifi_tile = QuickTile::new(names::WIFI, "Wi-Fi", quick_width, quick_state);
        let bluetooth_tile =
            QuickTile::new(names::BLUETOOTH, "Bluetooth", quick_width, quick_state);
        let dnd_tile = QuickTile::new(names::BELL, "Do not disturb", quick_width, quick_state);
        let sound_tile = QuickTile::new(names::VOLUME_HIGH, "Sound", quick_width, quick_state);
        let microphone_tile = QuickTile::new(names::MIC, "Microphone", quick_width, quick_state);
        let power_tile = QuickTile::new(names::POWER_MODE, "Power", quick_width, quick_state);

        let quick_grid = gtk::Grid::new();
        quick_grid.add_css_class("quick-grid");
        quick_grid.set_row_spacing(8);
        quick_grid.set_column_spacing(8);
        quick_grid.set_column_homogeneous(true);
        for (index, tile) in [
            &wifi_tile,
            &bluetooth_tile,
            &dnd_tile,
            &sound_tile,
            &microphone_tile,
            &power_tile,
        ]
        .into_iter()
        .enumerate()
        {
            quick_grid.attach(&tile.button, (index % 3) as i32, (index / 3) as i32, 1, 1);
        }

        // ---- media tile ----------------------------------------------------
        // The cover. An image with a pixel size, not a picture: a picture never
        // shrinks below the artwork's own size, so one 500x500 cover would size
        // the whole panel. The stack is what swaps it for the stand-in when a
        // player reports no artwork, or artwork that cannot be read.
        let cover = gtk::Image::new();
        cover.add_css_class("cover");
        cover.set_pixel_size(ART - 8);
        // Together with the CSS border-radius this is what keeps the cover inside
        // its rounded tile.
        cover.set_overflow(gtk::Overflow::Hidden);
        let art_fallback = icons::lucide(names::MUSIC, ART_ICON);
        art_fallback.add_css_class("art-fallback");
        let art = gtk::Stack::new();
        art.add_css_class("art");
        art.set_size_request(ART, ART);
        art.set_valign(gtk::Align::Center);
        art.add_named(&cover, Some("cover"));
        art.add_named(&art_fallback, Some("fallback"));
        art.set_visible_child_name("fallback");

        let title = gtk::Label::new(Some("Nothing playing"));
        title.add_css_class("track");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("artist");
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.add_css_class("words");
        words.set_valign(gtk::Align::Center);
        words.set_hexpand(true);
        words.append(&title);
        words.append(&subtitle);
        // Capped here rather than in the render: an ellipsised label still asks
        // for its whole text when it is measured, and one long track name would
        // widen the column - and with it the card, whose width is what the
        // panel's hover zone is measured against.
        let words_width = settings.left_width - 2 * TILE_PAD_X - ART - ART_GAP;
        text::cap_width(&title, words_width);
        text::cap_width(&subtitle, words_width);

        let art_row = gtk::Box::new(gtk::Orientation::Horizontal, ART_GAP);
        art_row.add_css_class("art-row");
        art_row.append(&art);
        art_row.append(&words);

        // The progress read-out, the transport and the player's own volume: the
        // same three blocks the media page draws, at the size a tile has room for.
        // The blocks own the arithmetic (a click seeks, a drag settles, a button
        // aims at the chosen player) so the two surfaces cannot drift apart.
        let seek = SeekBlock::new(&target, &playback, Scale::Tile);

        // The transport: what is on both sides of the play button is the state of
        // the player rather than another action, and both read their state from
        // what is on screen - which the poll then reads back from the player.
        let transport = TransportRow::new(&target, &playback, Scale::Tile);

        // The player's own volume: `None` for a player that reports none - not
        // every player has one, and this is not the sink's.
        let volume = VolumeRow::new(&target, &settle, &settling, Scale::Tile);

        let players_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        players_row.add_css_class("players");

        let media = tile("now playing", names::MUSIC);
        media.append(&art_row);
        media.append(&seek.root);
        media.append(&transport.root);
        media.append(&volume.root);
        media.append(&players_row);

        // ---- notification tile ---------------------------------------------
        // The tile, its chips and the centre page all read the *same* snapshot
        // (`notifications`, shared with `main`): the bar's badge counts it too,
        // so there is one list and never a second opinion.
        let notif_count = gtk::Label::new(Some("All caught up"));
        notif_count.add_css_class("notif-count");
        notif_count.set_xalign(0.0);

        // The rows. Nothing is put in here at build time: the first answer from
        // the daemon fills them in, and until then the count above says it all.
        let notif_rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        notif_rows.add_css_class("notif-rows");

        let dnd = chip_button(names::BELL, "DND off", {
            let client = client.clone();
            let notifications = notifications.clone();
            move || {
                let on = notifications.borrow().dnd;
                client.set_dnd(!on);
            }
        });
        // The centre is a page of this card, so its chip is wired once the view
        // exists - the same order the calendar's month buttons use.
        let open = chip_button(names::LIST, "Open centre", || {});
        let clear = chip_button(names::TRASH, "Clear all", {
            let client = client.clone();
            move || client.dismiss_all()
        });
        clear.add_css_class("danger");

        // One row: three chips are narrower than the columns they sit in, and the
        // panel's width is the calendar's business.
        let notif_actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        notif_actions.add_css_class("notif-actions");
        notif_actions.append(&dnd);
        notif_actions.append(&open);
        notif_actions.append(&clear);

        let notifications_tile = tile("notifications", names::BELL);
        notifications_tile.append(&notif_count);
        notifications_tile.append(&notif_rows);
        notifications_tile.append(&notif_actions);

        let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
        left.add_css_class("column");
        left.set_size_request(settings.left_width, -1);
        left.append(&quick_grid);
        left.append(&media);
        left.append(&notifications_tile);

        // ---- calendar tile -------------------------------------------------
        let previous_month = icon_button(names::CHEVRON_LEFT, "Previous month");
        let next_month = icon_button(names::CHEVRON_RIGHT, "Next month");
        // The tile's heading carries the way into the full calendar, because
        // the grid is a glance and the page is the calendar: the chip and a
        // click on any day both open it.
        let (calendar_tile, calendar_head) = tile_with_head("calendar", names::CLOCK);
        let open_calendar = icon_button(names::LIST, "Open the full calendar");
        open_calendar.add_css_class("cal-open");
        let calendar_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        calendar_spacer.set_hexpand(true);
        calendar_head.append(&calendar_spacer);
        calendar_head.append(&open_calendar);

        let calendar_title = gtk::Label::new(None);
        calendar_title.add_css_class("cal-title");
        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        title_row.add_css_class("cal-head-row");
        title_row.append(&previous_month);
        title_row.append(&calendar_title);
        title_row.append(&next_month);

        let calendar_grid = gtk::Grid::new();
        calendar_grid.add_css_class("cal-grid");
        calendar_grid.set_row_spacing(2);
        calendar_grid.set_column_spacing(2);
        calendar_grid.set_halign(gtk::Align::Center);

        let calendar_summary = gtk::Label::new(None);
        calendar_summary.add_css_class("cal-summary");
        calendar_summary.set_xalign(0.0);
        text::cap_width(&calendar_summary, settings.right_width - 2 * TILE_PAD_X);

        // What today actually holds, one line each, under the grid: the
        // homescreen's small agenda. Its rows are painted by `render_calendar`,
        // and a click anywhere in it opens the full page on today.
        let calendar_list = gtk::Box::new(gtk::Orientation::Vertical, 1);
        calendar_list.add_css_class("cal-mini");

        calendar_tile.append(&title_row);
        calendar_tile.append(&calendar_grid);
        calendar_tile.append(&calendar_summary);
        calendar_tile.append(&calendar_list);

        // The page the tile opens lives in the same card: it is the calendar
        // grown up, not another card with its own store.
        let calendar_page = CalendarPage::new(calendar.clone(), settings.reminder_lead_minutes);

        // The notification centre: every notification the daemon holds, one page
        // over from the homescreen's three-row glance.
        let centre = NotificationCentre::new(
            client.clone(),
            settings.left_width + settings.right_width + 8,
        );

        // The clipboard tray: what was copied, on a page of its own beside the
        // centre. It is handed the store rather than a snapshot: a row's click,
        // its pin and its forget mark all *change* the history, and the page
        // repaints from the store it wrote to.
        let clipboard_page = ClipboardPage::new(
            clipboard.clone(),
            settings.left_width + settings.right_width + 8,
        );

        // ---- media page ----------------------------------------------------
        // The player, grown up. The rail's Media button used to hand over to
        // `hypr-osd-media`, which gave away the one thing this card can already
        // draw; the page is where the player moves to instead: the record turning
        // in the accent's light, the track's name in the card's own voice, the
        // same three controls the tile carries at the size a page has room for,
        // what was played before, and the two players this desktop is most likely
        // to want. It asks for the homescreen's content width, so switching to it
        // changes the words and the height, not the card's width (see the pages
        // stack below).
        let page_width = settings.left_width + settings.right_width + 8;
        let media_page = gtk::Box::new(gtk::Orientation::Vertical, 8);
        media_page.add_css_class("page");
        media_page.add_css_class("media-page");
        media_page.set_size_request(page_width, -1);

        // The heading, with the chip that says what the player is doing - the
        // same three states the header's own chip wears.
        let media_head = section_row("media", names::MUSIC);
        let head_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head_spacer.set_hexpand(true);
        let page_state = gtk::Label::new(None);
        page_state.add_css_class("chip");
        page_state.add_css_class("dim");
        page_state.set_valign(gtk::Align::Center);
        media_head.append(&head_spacer);
        media_head.append(&page_state);

        // The record, and everything beside it. Every label here is capped rather
        // than trusted: an ellipsised label still asks for its whole text when it
        // is measured, and one long track name would widen the card - whose width
        // is what the panel's hover zone is measured against.
        let disc = Disc::new(media::DISC);
        let info_width = (page_width - media::DISC - 16 - 2 * TILE_PAD_X).max(120);
        let page_title = gtk::Label::new(Some("Nothing playing"));
        page_title.add_css_class("media-title");
        page_title.set_xalign(0.0);
        page_title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&page_title, info_width);
        let page_artist = gtk::Label::new(None);
        page_artist.add_css_class("media-artist");
        page_artist.set_xalign(0.0);
        page_artist.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&page_artist, info_width);
        let page_album = gtk::Label::new(None);
        page_album.add_css_class("media-album");
        page_album.set_xalign(0.0);
        page_album.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&page_album, info_width);

        let page_seek = SeekBlock::new(&target, &playback, Scale::Page);
        let page_transport = TransportRow::new(&target, &playback, Scale::Page);
        let page_volume = VolumeRow::new(&target, &settle, &settling, Scale::Page);
        let page_players_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        page_players_row.add_css_class("players");

        let page_words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        page_words.add_css_class("media-words");
        page_words.set_hexpand(true);
        page_words.set_valign(gtk::Align::Center);
        page_words.append(&page_title);
        page_words.append(&page_artist);
        page_words.append(&page_album);

        let info = gtk::Box::new(gtk::Orientation::Vertical, 8);
        info.add_css_class("media-info");
        info.set_hexpand(true);
        info.set_valign(gtk::Align::Center);
        info.append(&page_words);
        info.append(&page_seek.root);
        info.append(&page_transport.root);
        info.append(&page_volume.root);
        info.append(&page_players_row);

        let hero = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        hero.add_css_class("media-hero");
        hero.append(disc.widget());
        hero.append(&info);

        // What was played before. The cards are built from the history by
        // `render_recent` - nothing is put in here at build time, and the empty
        // line is what the page says until the panel has heard something.
        let (recent_tile, recent_head) = tile_with_head("recently played", names::ROTATE_CW);
        let recent_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        recent_spacer.set_hexpand(true);
        let recent_clear = icon_button(names::TRASH, "Forget the history");
        recent_head.append(&recent_spacer);
        recent_head.append(&recent_clear);

        let recent_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        recent_row.add_css_class("recent-row");
        // Not homogeneous: every card already asks for the same width (worked out
        // in `render_recent`), and a homogeneous row would stretch the last one
        // across the whole page when the history is short.
        recent_row.set_halign(gtk::Align::Start);
        let recent_empty = gtk::Label::new(Some(
            "Nothing yet - this panel remembers the tracks it hears while it is open.",
        ));
        recent_empty.add_css_class("recent-empty");
        recent_empty.set_xalign(0.0);
        text::cap_width(&recent_empty, page_width - 2 * TILE_PAD_X);
        recent_tile.append(&recent_row);
        recent_tile.append(&recent_empty);

        // ...and the two players this desktop is most likely to want. They sit
        // under the record rather than beside it, because the record is what the
        // page is about - and a player that is not installed is a button that
        // says so instead of one that looks live and does nothing.
        let launch = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        launch.add_css_class("launch-row");
        for (icon, label, program, hint) in [
            (
                names::AUDIO_LINES,
                "Spotify",
                settings.spotify_command.clone(),
                "Open Spotify",
            ),
            (
                names::CLAPPERBOARD,
                "VLC",
                settings.vlc_command.clone(),
                "Open VLC",
            ),
        ] {
            let installed = hardware::installed(&program);
            let button = chip_button(icon, label, move || hardware::launch(&program, &[]));
            button.add_css_class("launch");
            if installed {
                button.set_tooltip_text(Some(hint));
            } else {
                button.set_sensitive(false);
                button.set_tooltip_text(Some(&format!(
                    "`{label}` is not installed - name its program in island.conf"
                )));
            }
            launch.append(&button);
        }

        media_page.append(&media_head);
        media_page.append(&hero);
        media_page.append(&recent_tile);
        media_page.append(&launch);

        // ---- wallpaper page ------------------------------------------------
        // The other page that is about a picture rather than a reading: the
        // desktop's background, chosen by looking at it. It lives here rather
        // than in the settings window because a picker is a thing you *see* -
        // and because one picture per output is a second dimension a page of
        // rows was never going to draw well.
        let wallpaper_page = WallpaperPage::new(page_width);

        // ---- system tile ---------------------------------------------------
        // The machine's load, at a glance - the same three readings the system
        // popup draws, one step smaller. The card that can *do* something about
        // them is the System link along the bottom edge, so the heading carries no
        // mark of its own any more: one destination, one button.
        let system = tile("system", names::CPU);

        let cpu_value = metric_value();
        let cpu_bar = metric_bar();
        let memory_value = metric_value();
        let memory_bar = metric_bar();
        let temperature_value = metric_value();
        let temperature_bar = metric_bar();
        let metrics = gtk::Box::new(gtk::Orientation::Vertical, 6);
        metrics.add_css_class("metrics");
        metrics.append(&metric_row(names::CPU, "CPU", &cpu_value, &cpu_bar));
        metrics.append(&metric_row(
            names::MEMORY,
            "RAM",
            &memory_value,
            &memory_bar,
        ));
        metrics.append(&metric_row(
            names::TEMPERATURE,
            "TEMP",
            &temperature_value,
            &temperature_bar,
        ));
        system.append(&metrics);

        let right = gtk::Box::new(gtk::Orientation::Vertical, 8);
        right.add_css_class("column");
        right.set_size_request(settings.right_width, -1);
        right.append(&calendar_tile);
        right.append(&system);

        // ---- the panel -----------------------------------------------------
        // The rail runs the panel's whole height, so the header sits inside the
        // content column rather than above the rail: the buttons are a dock
        // beside the homescreen, not a strip under its title.
        let handle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        handle.add_css_class("handle");
        handle.set_halign(gtk::Align::Center);
        handle.set_size_request(46, 4);

        let columns = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        columns.add_css_class("columns");
        columns.append(&left);
        columns.append(&right);

        let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
        separator.add_css_class("sep");

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("content");
        content.set_hexpand(true);
        content.append(&header);
        content.append(&separator);
        content.append(&columns);

        // The homescreen, the media page, the full calendar and the notification
        // centre are pages of one card: the rail and the panel's shape stay, and
        // only the content changes - which is what makes them read as the island
        // grown up rather than as a second window that happened to arrive.
        let pages = gtk::Stack::new();
        pages.add_css_class("pages");
        // A crossfade rather than a slide: the two pages have different widths,
        // and sliding a 1194px page through an 888px card reads as a jam. The
        // card's own rectangle travels (see `Island::resize_to`), which is the
        // movement the eye follows; the pages only swap under it. A desktop with
        // animations switched off gets the swap alone - the island jumps too.
        let animations =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
        pages.set_transition_type(if animations {
            gtk::StackTransitionType::Crossfade
        } else {
            gtk::StackTransitionType::None
        });
        pages.set_transition_duration(PAGE_FADE_MS);
        // A stack measures its *largest* page by default, which would make the
        // homescreen as wide as the calendar grid for as long as this process
        // lives. Not homogeneous is the whole point of putting the two in one
        // stack: the card is the page that is showing.
        pages.set_hhomogeneous(false);
        pages.set_vhomogeneous(false);
        pages.set_hexpand(true);
        pages.add_named(&content, Some("home"));
        pages.add_named(&media_page, Some("media"));
        pages.add_named(&wallpaper_page.root, Some("wallpaper"));
        pages.add_named(&calendar_page.root, Some("calendar"));
        pages.add_named(&centre.root, Some("notify"));
        pages.add_named(&clipboard_page.root, Some("clips"));
        pages.set_visible_child_name("home");

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        body.add_css_class("body");
        body.append(&rail);
        body.append(&pages);

        // ---- the bottom row: the other programs ----------------------------
        // The cards that are not pages of this island. One row under everything,
        // which is where a "leave and open that" belongs - the rail says "go
        // there", this says "and that is somewhere else". The commands are
        // collected with their buttons because the handlers need the view's
        // `dismiss`, which exists only once the whole view does.
        let mut outbound: Vec<Outbound> = Vec::new();
        let links = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        links.add_css_class("links");
        // Equal shares of the card's width: four words of very different lengths,
        // and a row that is ragged on the right reads as a mistake.
        links.set_homogeneous(true);
        for (icon, label, program, verb) in [
            // System and Bluetooth are `toggle`: both cards can be up already
            // (the system popup from its own pill, the manager from the system
            // popup), and a card opened *pinned* from here has no bar handle to
            // put it away again. Pressing the same link a second time is then the
            // way out - and both cards carry a close mark of their own as well.
            (names::CPU, "System", &settings.stats_command, "toggle"),
            (
                names::VOLUME_HIGH,
                "Sound",
                &settings.volume_command,
                "show",
            ),
            (
                names::BLUETOOTH,
                "Bluetooth",
                &settings.bluetooth_command,
                "toggle",
            ),
            (
                names::SETTINGS,
                "Settings",
                &settings.settings_command,
                "show",
            ),
        ] {
            let button = chip_button(icon, label, || {});
            button.add_css_class("link");
            links.append(&button);
            outbound.push((button, program.clone(), vec![verb.to_string()]));
        }

        let footer = gtk::Separator::new(gtk::Orientation::Horizontal);
        footer.add_css_class("sep");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("island");
        root.append(&handle);
        root.append(&body);
        root.append(&footer);
        root.append(&links);

        // The tiles move into the view below; a `gtk::Button` clone *is* the same
        // widget, so the click handlers keep a handle to the thing they belong
        // to without the tiles having to live outside the view.
        let wifi_button = wifi_tile.button.clone();
        let bluetooth_button = bluetooth_tile.button.clone();
        let dnd_button = dnd_tile.button.clone();
        let sound_button = sound_tile.button.clone();
        let microphone_button = microphone_tile.button.clone();
        let power_button = power_tile.button.clone();

        let view = Rc::new(IslandView {
            root,
            user,
            greeting,
            date,
            clock,
            battery_chip,
            chips,
            wifi_tile,
            bluetooth_tile,
            dnd_tile,
            sound_tile,
            microphone_tile,
            power_tile,
            cpu_value,
            cpu_bar,
            memory_value,
            memory_bar,
            temperature_value,
            temperature_bar,
            bluetooth,
            on_dismiss: RefCell::new(None),
            rail_buttons,
            art,
            cover,
            title,
            subtitle,
            seek,
            transport,
            volume,
            page_seek,
            page_transport,
            page_volume,
            disc,
            page_title,
            page_artist,
            page_album,
            page_state,
            page_width,
            recent_row,
            recent_empty,
            recent: RefCell::new(Recent::load()),
            recent_keys: RefCell::new(Vec::new()),
            players_row,
            page_players_row,
            playback,
            target,
            players: RefCell::new(Vec::new()),
            art_url: RefCell::new(String::new()),
            settling,
            notif_count,
            notif_rows,
            ages: RefCell::new(Vec::new()),
            notifications: notifications.clone(),
            rows: settings.notification_rows,
            column_width: settings.left_width,
            calendar_width: settings.right_width - 2 * TILE_PAD_X,
            notif_actions,
            dnd,
            clear,
            calendar_title,
            calendar_grid,
            calendar_summary,
            calendar_list,
            today: Cell::new(Stamp::today().day),
            month: RefCell::new(Month::today()),
            pages,
            calendar_page,
            centre,
            clipboard_page,
            wallpaper_page,
            calendar,
            on_page: RefCell::new(None),
        });

        // The two calendar buttons are wired last, once the view exists: they
        // redraw the very grid they sit above.
        {
            let view = view.clone();
            previous_month.connect_clicked(move |_| view.shift_month(-1));
        }
        {
            let view = view.clone();
            next_month.connect_clicked(move |_| view.shift_month(1));
        }
        // ...and the notification tile's Open chip switches to the centre page,
        // which is the same view, so it can only be wired here.
        {
            let view = view.clone();
            open.connect_clicked(move |_| view.show_notify());
        }

        // The rail switches pages. Home has one extra meaning: pressed while the
        // homescreen is *already* showing it puts the panel away, the same
        // gesture as a second press of the bar's player - which is the way out of
        // a panel a finger opened, because that one is pinned and has no pointer
        // to leave with.
        for (button, page) in view.rail_buttons.clone() {
            let weak = Rc::downgrade(&view);
            button.connect_clicked(move |_| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                if page == Page::Home && view.page() == Page::Home {
                    view.dismiss();
                } else {
                    view.show_page(page);
                }
            });
        }

        // The bottom row hands over to the card that owns that part of the
        // desktop. The order matters - the panel folds away first, so the card
        // arrives on its own rather than behind a homescreen that is still up.
        for (button, program, args) in outbound {
            let weak = Rc::downgrade(&view);
            button.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.dismiss();
                }
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                hardware::launch(&program, &args);
            });
        }

        // The quick switches. Wi-Fi opens the system popup (joining a network
        // needs a keyboard, and that card owns the joining); bluetooth power is
        // flipped in place; the two sound endpoints are one `wpctl` toggle each;
        // the power tile cycles the profile. The two that have a state to read
        // *from* paint their intent at once and let the next read correct it.
        {
            let program = settings.stats_command.clone();
            wifi_button.connect_clicked(move |_| {
                hardware::launch(&program, &["show"]);
            });
        }
        {
            let weak = Rc::downgrade(&view);
            let state = view.bluetooth.clone();
            bluetooth_button.connect_clicked(move |_| {
                let powered = state.borrow().powered;
                bluetooth::set_powered(!powered);
                state.borrow_mut().powered = !powered;
                if let Some(view) = weak.upgrade() {
                    view.render_bluetooth_tile();
                }
            });
        }
        {
            let client = client.clone();
            let notifications = notifications.clone();
            dnd_button.connect_clicked(move |_| {
                let on = notifications.borrow().dnd;
                client.set_dnd(!on);
            });
        }
        sound_button.connect_clicked(move |_| {
            hardware::toggle_mute(hardware::SINK);
        });
        microphone_button.connect_clicked(move |_| {
            hardware::toggle_mute(hardware::MICROPHONE);
        });
        {
            let weak = Rc::downgrade(&view);
            power_button.connect_clicked(move |_| {
                let current = hypr_osd_core::energy::active_profile().unwrap_or_default();
                let next = home::next_profile(&current);
                hardware::launch("powerprofilesctl", &["set", next]);
                // Paint the click rather than wait for the heartbeat: a profile
                // change is a second of silence at most, and a tile that did not
                // move would read as a button that missed.
                if let Some(view) = weak.upgrade() {
                    view.render_power_tile(Some(next));
                }
            });
        }

        // The calendar page's own buttons are wired last, once the view exists:
        // Home is a page change, and a change of data repaints the homescreen's
        // grid so its summary follows.
        {
            let weak = Rc::downgrade(&view);
            view.calendar_page.set_on_back(move || {
                if let Some(view) = weak.upgrade() {
                    view.show_home();
                }
            });
        }
        {
            let weak = Rc::downgrade(&view);
            view.calendar_page.set_on_changed(move || {
                if let Some(view) = weak.upgrade() {
                    view.render_calendar();
                }
            });
        }
        {
            let weak = Rc::downgrade(&view);
            open_calendar.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.show_calendar();
                }
            });
        }
        // The history's bin empties the file the page is drawn from, and the
        // empty line takes the cards' place at once - the same "paint the click"
        // the quick tiles use.
        {
            let weak = Rc::downgrade(&view);
            recent_clear.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.recent.borrow_mut().clear();
                    view.render_recent();
                }
            });
        }
        {
            // The mini agenda is a click target of its own: the rows are
            // labels (and would otherwise do nothing), and a click on today's
            // list belongs in the page that can change it.
            let weak = Rc::downgrade(&view);
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(view) = weak.upgrade() {
                    view.show_calendar();
                }
            });
            view.calendar_list.add_controller(click);
            view.calendar_list
                .set_tooltip_text(Some("Open today in the calendar"));
            view.calendar_list.set_cursor_from_name(Some("pointer"));
        }

        view.render_calendar();
        // The history the panel remembers from its last session: the media page
        // opens with what was played before, not with an empty row.
        view.render_recent();
        view
    }

    /// Switch to one of the card's own pages - what the rail's buttons mean.
    ///
    /// Home is the homescreen (which repaints its small agenda on the way in),
    /// Media is the still-empty player page, and the calendar and the notification
    /// centre are the two that used to be reachable only through a tile's chip.
    pub fn show_page(self: &Rc<Self>, page: Page) {
        match page {
            Page::Home => self.show_home(),
            Page::Media => self.show_media(),
            Page::Wallpaper => self.show_wallpaper(),
            Page::Calendar => self.show_calendar(),
            Page::Notify => self.show_notify(),
            Page::Clips => self.show_clips(),
        }
    }

    /// Open the full calendar on today.
    pub fn show_calendar(self: &Rc<Self>) {
        self.show_calendar_on(Stamp::today().day);
    }

    /// Repaint both calendar surfaces from the store - what a verb that changed
    /// an entry calls, so the page and the homescreen's summary agree at once.
    pub fn refresh_calendar(self: &Rc<Self>) {
        self.render_calendar();
        self.calendar_page.refresh();
    }

    /// Open the full calendar on one day - what a click on the small grid means.
    pub fn show_calendar_on(self: &Rc<Self>, day: i32) {
        self.calendar_page.show_day(day);
        self.pages.set_visible_child_name("calendar");
        self.set_current(Page::Calendar);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Calendar);
        }
    }

    /// Open the calendar page on its feed manager.
    pub fn show_feeds(self: &Rc<Self>) {
        self.calendar_page.show_day(Stamp::today().day);
        self.calendar_page.open_feeds_page();
        self.pages.set_visible_child_name("calendar");
        self.set_current(Page::Calendar);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Calendar);
        }
    }

    /// Open the calendar page with the editor for a new entry showing, on `day`.
    pub fn show_editor(self: &Rc<Self>, kind: crate::calendar::entry::Kind, day: i32) {
        self.calendar_page.show_day(day);
        self.calendar_page.open_editor(kind);
        self.pages.set_visible_child_name("calendar");
        self.set_current(Page::Calendar);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Calendar);
        }
    }

    /// Open the notification centre - what the bar's middle badge and the tile's
    /// Open chip mean.
    pub fn show_notify(self: &Rc<Self>) {
        self.centre.render(&self.notifications.borrow());
        self.pages.set_visible_child_name("notify");
        self.set_current(Page::Notify);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Notify);
        }
    }

    /// Open the media page: the player grown up, with the record turning in it.
    ///
    /// The turn is started *here* rather than by the heartbeat, because a page
    /// switched to while the panel is up may not see another poll for most of a
    /// second - and a record that starts still and begins to spin a moment later
    /// reads as a stutter.
    pub fn show_media(self: &Rc<Self>) {
        self.pages.set_visible_child_name("media");
        self.set_current(Page::Media);
        self.spin();
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Media);
        }
    }

    /// Open the clipboard tray - what the rail's Clips button and the `clipboard`
    /// verb mean.
    ///
    /// The page is painted from the store on the way in: a copy may have landed
    /// while the panel was down, and the file monitor that normally repaints this
    /// page cannot be relied on to have woken a panel that was not on screen.
    pub fn show_clips(self: &Rc<Self>) {
        self.clipboard_page.refresh();
        self.clipboard_page.clear_filter();
        self.pages.set_visible_child_name("clips");
        self.set_current(Page::Clips);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Clips);
        }
    }

    /// Repaint the clipboard tray from the store - what `main` calls when the
    /// history file changed under it (the watcher appended a copy).
    ///
    /// It repaints whether or not the page is showing: the rows are cheap, the
    /// change happens a few times a minute at most, and a page that had to be told
    /// it was visible to be correct would be a page with two states to get wrong.
    pub fn refresh_clipboard(self: &Rc<Self>) {
        self.clipboard_page.refresh();
    }

    /// Put the caret in the clipboard page's filter - what entering that page
    /// does, because it is opened to *find* a copy as often as to click one.
    pub fn focus_clips(self: &Rc<Self>) {
        self.clipboard_page.focus_search();
    }

    /// Back to the homescreen.
    pub fn show_home(self: &Rc<Self>) {
        self.pages.set_visible_child_name("home");
        // The clipboard's filter belongs to a visit, not to the page: coming back
        // has to show the whole history, not last time's search. The wallpaper's
        // library filter is the same kind of thing.
        self.clipboard_page.clear_filter();
        self.wallpaper_page.clear_filter();
        self.render_calendar();
        self.set_current(Page::Home);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Home);
        }
    }

    /// Move the rail's accent to the page that is showing: a card that changed its
    /// content without saying so would read as a panel that flickered.
    fn set_current(&self, page: Page) {
        for (button, mine) in &self.rail_buttons {
            set_class(button, "current", *mine == page);
        }
        // Every page change passes through here, which makes it the one place
        // that has to know the record only turns while its own page is up.
        self.spin();
    }

    /// Put the page away without telling anybody - the panel is closing, and
    /// `main` is already doing the handing back that [`show_home`] would.
    pub fn reset_page(&self) {
        // No fade while the card is folding: the whole panel is one animation
        // then, and a crossfade underneath it only muddies the shape.
        self.pages
            .set_transition_type(gtk::StackTransitionType::None);
        self.pages.set_visible_child_name("home");
        // The page the record lives on is no longer showing, so it stops: a
        // frame clock left running under a folded panel is the one thing this
        // animation must never cost.
        self.disc.set_playing(false);
        // No page change callback fires here (the panel is closing, and `main` is
        // already doing the handing back), so the rail's accent is moved by hand:
        // the next appearance has to open on the homescreen button lit.
        self.set_current(Page::Home);
        let pages = self.pages.clone();
        glib::timeout_add_local_once(Duration::ZERO, move || {
            let animations =
                gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
            pages.set_transition_type(if animations {
                gtk::StackTransitionType::Crossfade
            } else {
                gtk::StackTransitionType::None
            });
            pages.set_transition_duration(PAGE_FADE_MS);
        });
        self.calendar_page.leave_silently();
        // A filter typed into the clipboard tray or the wallpaper library is part
        // of the visit that is ending; the next open shows the history and the
        // pictures, not last time's search.
        self.clipboard_page.clear_filter();
        self.wallpaper_page.clear_filter();
    }

    /// Open the wallpaper page: hyprpaper as pictures - the hero, the grid of what
    /// the library holds, and the output the next tap applies to.
    ///
    /// The page reads the folders again on the way in: a picture may have been
    /// dropped into the library while the panel was down, and a grid that only
    /// refreshed with the heartbeat would go on hiding it.
    pub fn show_wallpaper(self: &Rc<Self>) {
        self.wallpaper_page.reload_on_show();
        self.pages.set_visible_child_name("wallpaper");
        self.set_current(Page::Wallpaper);
        if let Some(callback) = self.on_page.borrow().as_ref() {
            callback(Page::Wallpaper);
        }
    }

    /// What the wallpaper page holds, without a card - the `wallpapers` verb.
    pub fn wallpaper_status(&self) -> String {
        self.wallpaper_page.status()
    }

    /// Tell the wallpaper page how tall the screen it is opening on is - see
    /// [`WallpaperPage::set_screen_height`].
    pub fn wallpaper_set_screen_height(&self, height: i32) {
        self.wallpaper_page.set_screen_height(height);
    }

    /// Put one picture on one output (empty `monitor` = every output) - what the
    /// `wallpaper-set` verb answers with, and the same call a tile makes.
    pub fn wallpaper_set(self: &Rc<Self>, path: &str, monitor: &str) -> Result<String, String> {
        self.wallpaper_page.select_monitor(monitor);
        self.wallpaper_page.apply(path)?;
        Ok(self.wallpaper_page.status())
    }

    /// Set the fit mode of one output (empty `monitor` = the fallback for every
    /// output) - the `wallpaper-fit` verb.
    pub fn wallpaper_fit(self: &Rc<Self>, fit: &str, monitor: &str) -> Result<String, String> {
        self.wallpaper_page.select_monitor(monitor);
        self.wallpaper_page.set_fit(fit)?;
        Ok(self.wallpaper_page.status())
    }

    /// Put a random picture from the library on one output - the `wallpaper-next`
    /// verb, and the page's shuffle mark.
    pub fn wallpaper_next(self: &Rc<Self>, monitor: &str) -> Result<String, String> {
        self.wallpaper_page.select_monitor(monitor);
        self.wallpaper_page.shuffle()
    }

    /// Give every screen the picture `monitor` is showing and drop the per-output
    /// overrides - the display row's link mark, and `wallpaper-mirror`.
    pub fn wallpaper_mirror(self: &Rc<Self>, monitor: &str) -> Result<String, String> {
        self.wallpaper_page.select_monitor(monitor);
        self.wallpaper_page.copy_to_all()?;
        Ok(self.wallpaper_page.status())
    }

    /// Drop `monitor`'s own picture so it follows the fallback again - the display
    /// row's unlink mark, and `wallpaper-unpin`.
    pub fn wallpaper_unpin(self: &Rc<Self>, monitor: &str) -> Result<String, String> {
        self.wallpaper_page.select_monitor(monitor);
        self.wallpaper_page.follow_fallback()?;
        Ok(self.wallpaper_page.status())
    }

    /// Which page the card is showing.
    pub fn page(&self) -> Page {
        match self.pages.visible_child_name().as_deref() {
            Some("media") => Page::Media,
            Some("wallpaper") => Page::Wallpaper,
            Some("calendar") => Page::Calendar,
            Some("notify") => Page::Notify,
            Some("clips") => Page::Clips,
            _ => Page::Home,
        }
    }

    /// What `main` does when a page is entered or left: pin the panel while one
    /// is up (and take the keyboard for the calendar, which is typed into), and
    /// hand both back for the homescreen.
    pub fn set_on_page(&self, callback: impl Fn(Page) + 'static) {
        *self.on_page.borrow_mut() = Some(Rc::new(callback));
    }

    /// What the rail's Home button does when the homescreen is already showing:
    /// put the panel away. `main` sets this once the hover machine exists (the
    /// view is built first), so Home is the same gesture as a second press of the
    /// bar's player.
    pub fn set_dismiss(&self, dismiss: impl Fn() + 'static) {
        *self.on_dismiss.borrow_mut() = Some(Rc::new(dismiss));
    }

    fn dismiss(&self) {
        if let Some(dismiss) = self.on_dismiss.borrow().as_ref() {
            dismiss();
        }
    }

    /// The clock, the date, and the greeting the hour deserves. Called once a
    /// second while the panel is up.
    pub fn render_clock(self: &Rc<Self>) {
        let now = glib::DateTime::now_local().ok();
        let text = |pattern: &str| {
            now.as_ref()
                .and_then(|now| now.format(pattern).ok())
                .map(|text| text.to_string())
                .unwrap_or_default()
        };
        self.clock.set_text(&text("%H:%M"));
        self.date.set_text(&text("%A, %d %B %Y"));
        let hour = now
            .as_ref()
            .map(|now| now.hour().clamp(0, 23) as u32)
            .unwrap_or(0);
        self.greeting
            .set_text(&home::greeting_line(hour, &self.user));
        // The small agenda is about *today*: a panel left open across midnight
        // has to say the new day's entries, not the old day's.
        let today = Stamp::today().day;
        if self.today.replace(today) != today {
            self.render_calendar();
        }
    }

    // ---- the quick switches ------------------------------------------------

    /// Paint everything `crate::home` read, plus the bluetooth answer that came
    /// in on its own slower chain (the shared state, so the tile and `main`
    /// cannot disagree).
    pub fn render_home(&self, home: &Home) {
        match &home.wifi {
            Wifi::Missing => {
                self.wifi_tile.set(
                    names::WIFI_OFF,
                    "No adapter",
                    TileState::Off,
                    "No wireless adapter",
                );
                self.wifi_tile.set_enabled(false);
            }
            Wifi::Off => {
                self.wifi_tile.set(
                    names::WIFI_OFF,
                    "Off",
                    TileState::Off,
                    "Open network settings",
                );
                self.wifi_tile.set_enabled(true);
            }
            Wifi::Disconnected => {
                self.wifi_tile.set(
                    names::WIFI_OFF,
                    "Disconnected",
                    TileState::Off,
                    "Open network settings",
                );
                self.wifi_tile.set_enabled(true);
            }
            Wifi::Joined { signal, .. } => {
                // The same three steps the bar's pill draws, so a weak link reads
                // weak in both places.
                let icon = match signal {
                    signal if *signal >= 66 => names::WIFI_HIGH,
                    signal if *signal >= 33 => names::WIFI_LOW,
                    _ => names::WIFI_ZERO,
                };
                self.wifi_tile.set(
                    icon,
                    &home.wifi.state(),
                    TileState::On,
                    "Open network settings",
                );
            }
        }
        // A machine with no wireless card has nothing to open a page about.
        self.wifi_tile.set_enabled(home.wifi.present());

        match home.volume {
            None => {
                self.sound_tile.set(
                    names::VOLUME_OFF,
                    "No audio",
                    TileState::Off,
                    "No audio sink",
                );
                self.sound_tile.set_enabled(false);
            }
            Some(volume) => {
                let icon = if volume.muted || volume.percent == 0 {
                    names::VOLUME_OFF
                } else if volume.percent < 50 {
                    names::VOLUME_LOW
                } else {
                    names::VOLUME_HIGH
                };
                let state = if volume.muted {
                    "Muted".to_string()
                } else {
                    format!("{}%", volume.percent)
                };
                self.sound_tile.set(
                    icon,
                    &state,
                    if volume.muted {
                        TileState::Warn
                    } else {
                        TileState::On
                    },
                    "Mute or unmute the sink",
                );
                self.sound_tile.set_enabled(true);
            }
        }

        match home.microphone {
            None => {
                self.microphone_tile.set(
                    names::MIC_OFF,
                    "No input",
                    TileState::Off,
                    "No microphone",
                );
                self.microphone_tile.set_enabled(false);
            }
            Some(microphone) => {
                let muted = microphone.muted;
                self.microphone_tile.set(
                    if muted { names::MIC_OFF } else { names::MIC },
                    if muted { "Muted" } else { "On" },
                    if muted {
                        TileState::Warn
                    } else {
                        TileState::On
                    },
                    "Mute or unmute the microphone",
                );
                self.microphone_tile.set_enabled(true);
            }
        }

        self.render_power_tile(home.power.as_deref());
        // Bluetooth is painted by `main` when its own (four-call) read lands;
        // until then the tile keeps whatever it last said, and says nothing on a
        // fresh process rather than "No controller" about a card that has not
        // been asked yet.

        if let Some(battery) = home.battery {
            self.battery_chip.set_text(&format!("{}%", battery.percent));
            self.battery_chip.set_visible(true);
            // The same two thresholds the bar's pill uses, so the two cannot say
            // different things about the same charge.
            set_class(&self.battery_chip, "warn", battery.warning());
            set_class(&self.battery_chip, "accent", !battery.warning());
            self.battery_chip
                .set_tooltip_text(Some(&match battery.charging {
                    hardware::Charging::Yes => "Charging".to_string(),
                    hardware::Charging::Full => "Charged".to_string(),
                    hardware::Charging::Plugged => "Plugged in".to_string(),
                    hardware::Charging::No => "On battery".to_string(),
                }));
        } else {
            self.battery_chip.set_visible(false);
        }
    }

    /// The bluetooth tile on its own, because its click changes the *intent*
    /// before the daemon has answered: the tile paints the state the button just
    /// asked for, and the next asynchronous read corrects it.
    pub fn render_bluetooth_tile(&self) {
        let bluetooth = self.bluetooth.borrow();
        let (state, class) = if !bluetooth.present {
            ("No controller".to_string(), TileState::Off)
        } else if !bluetooth.powered {
            ("Off".to_string(), TileState::Off)
        } else if bluetooth.connected == 0 {
            ("On".to_string(), TileState::On)
        } else {
            (
                format!("On · {} connected", bluetooth.connected),
                TileState::On,
            )
        };
        self.bluetooth_tile.set(
            names::BLUETOOTH,
            &state,
            class,
            if bluetooth.present {
                bluetooth.action()
            } else {
                "No bluetooth controller"
            },
        );
        self.bluetooth_tile.set_enabled(bluetooth.present);
    }

    /// The power tile. A profile the cycle does not know is shown by its own
    /// name rather than hidden: the tile is a reading as well as a switch.
    pub fn render_power_tile(&self, profile: Option<&str>) {
        match profile {
            None => {
                self.power_tile.set(
                    names::POWER_MODE,
                    "No daemon",
                    TileState::Off,
                    "No power profile daemon",
                );
                self.power_tile.set_enabled(false);
            }
            Some(profile) => {
                let word = match profile {
                    "power-saver" => "Saver".to_string(),
                    "balanced" => "Balanced".to_string(),
                    "performance" => "Performance".to_string(),
                    other => other.to_string(),
                };
                self.power_tile.set(
                    names::POWER_MODE,
                    &word,
                    if profile == "performance" {
                        TileState::Warn
                    } else {
                        TileState::On
                    },
                    "Cycle the power profile",
                );
                self.power_tile.set_enabled(true);
            }
        }
    }

    /// The machine's load, in the same three readings the system popup draws.
    pub fn render_system(&self, reading: &SystemReading) {
        self.cpu_value.set_text(&format!("{:.0}%", reading.cpu));
        self.cpu_bar
            .set_fraction(f64::from(reading.cpu).clamp(0.0, 100.0) / 100.0);
        self.memory_value
            .set_text(&format!("{:.0}%", reading.memory));
        self.memory_bar
            .set_fraction(f64::from(reading.memory).clamp(0.0, 100.0) / 100.0);
        match reading.temperature {
            Some(temperature) => {
                self.temperature_value
                    .set_text(&format!("{temperature:.0}°"));
                self.temperature_bar
                    .set_fraction(f64::from(temperature).clamp(0.0, 100.0) / 100.0);
                // Amber at the first threshold and red at the second - the
                // collection's own idea of hot, from `core::system`.
                set_class(
                    &self.temperature_value,
                    "warn",
                    (TEMP_WARN..TEMP_CRIT).contains(&temperature),
                );
                set_class(&self.temperature_value, "crit", temperature >= TEMP_CRIT);
            }
            // No sensor is not zero degrees.
            None => {
                self.temperature_value.set_text("—");
                self.temperature_bar.set_fraction(0.0);
                set_class(&self.temperature_value, "warn", false);
                set_class(&self.temperature_value, "crit", false);
            }
        }
    }

    // ---- the media tile ----------------------------------------------------

    /// Read the player and paint the tile.
    ///
    /// This is the one place `main` does not decide *when* to read, and for a
    /// reason: two of the tile's controls change what it shows from the inside - a
    /// click on the progress bar and a click on a player chip - so the tile reads
    /// its own state. `main`'s heartbeat calls this for everything else: every
    /// `media_every_ms`, and once before the panel appears.
    ///
    /// `read_players` also re-reads the list of players, which `main` asks for on
    /// its slower clock: listing them forks `playerctl` a second time, and the list
    /// only changes when a player comes or goes.
    pub fn refresh_media(self: &Rc<Self>, read_players: bool) {
        if read_players {
            *self.players.borrow_mut() = mpris::players();
        }
        let playback = mpris::playback(&self.target.borrow());
        self.render_media(playback.as_ref());
        // After the tile, not before: the chips mark the player that is *on
        // screen*, and that is what the tile has just stored.
        self.render_players();
    }

    /// What is on the tile: the snapshot [`IslandView::refresh_media`] last read.
    /// The header chips and the `status` verb are painted from this, so neither
    /// can disagree with the tile about what is playing.
    pub fn playback(&self) -> Option<Playback> {
        self.playback.borrow().clone()
    }

    /// The player the tile is following, and the players it could follow instead -
    /// what the `status` verb prints.
    pub fn target(&self) -> Player {
        self.target.borrow().clone()
    }

    pub fn players_list(&self) -> Vec<String> {
        self.players.borrow().clone()
    }

    /// What is playing, and everything that follows from it: the cover, the two
    /// lines of text beside it, the progress bar, the five transport buttons, the
    /// player's own volume, and the chips that say which player this is.
    pub fn render_media(self: &Rc<Self>, playback: Option<&Playback>) {
        *self.playback.borrow_mut() = playback.cloned();

        // The tile, and then the page - the same player twice, painted from one
        // snapshot so the two can never disagree about what is playing.
        let Some(playback) = playback else {
            self.title.set_text("Nothing playing");
            self.subtitle.set_visible(false);
            self.seek.set(None);
            self.volume.root.set_visible(false);
            // Nothing loaded: the cover goes back to the stand-in, exactly as it
            // does for artwork that cannot be read.
            self.render_cover("");
            self.transport.set(None);
            self.render_media_page(None);
            return;
        };

        self.title.set_text(&playback.track.title);
        let subtitle = playback.track.subtitle();
        self.subtitle.set_text(&subtitle);
        self.subtitle.set_visible(!subtitle.is_empty());
        self.render_cover(&playback.track.art);
        self.seek.set(Some(playback));
        self.transport.set(Some(playback));
        self.volume.set(Some(playback), self.settling.get());
        self.render_media_page(Some(playback));

        // The history. `note` answers whether the list changed, so a poll every
        // 700ms neither rewrites the file nor rebuilds the cards.
        let noted = self.recent.borrow_mut().note(media::Entry::of(playback));
        if noted {
            self.render_recent();
        }
    }

    /// The media page: the record, the words beside it, the same controls at the
    /// size a page has room for - and whether the record turns.
    fn render_media_page(self: &Rc<Self>, playback: Option<&Playback>) {
        let Some(playback) = playback else {
            self.page_title.set_text("Nothing playing");
            self.page_artist
                .set_text("Pick a track below, or start a player");
            self.page_artist.set_visible(true);
            self.page_album.set_visible(false);
            self.page_seek.set(None);
            self.page_transport.set(None);
            self.page_volume.root.set_visible(false);
            self.page_state.set_text("idle");
            set_class(&self.page_state, "accent", false);
            set_class(&self.page_state, "dim", true);
            self.spin();
            return;
        };

        self.page_title.set_text(&playback.track.title);
        // The player's name stands in for an artist a browser usually does not
        // report, which is what the tile's second line does too.
        let artist = if playback.track.artist.is_empty() {
            &playback.track.player
        } else {
            &playback.track.artist
        };
        self.page_artist.set_text(artist);
        self.page_artist.set_visible(!artist.is_empty());
        self.page_album.set_text(&playback.track.album);
        self.page_album
            .set_visible(!playback.track.album.is_empty());

        self.page_seek.set(Some(playback));
        self.page_transport.set(Some(playback));
        self.page_volume.set(Some(playback), self.settling.get());

        // One chip, three states: the same words the header's chip uses, so the
        // page and the homescreen do not describe the player differently.
        self.page_state.set_text(if playback.playing {
            "playing"
        } else {
            "paused"
        });
        set_class(&self.page_state, "accent", playback.playing);
        set_class(&self.page_state, "dim", !playback.playing);
        self.spin();
    }

    /// Turn the record while there is music playing *and* the media page is the
    /// one showing. Called wherever either of those two can change: a repaint, a
    /// page change, and the fold.
    fn spin(&self) {
        let playing = self.page() == Page::Media
            && self
                .playback
                .borrow()
                .as_ref()
                .is_some_and(|playback| playback.playing);
        self.disc.set_playing(playing);
    }

    /// The cover: the previous one stays until the new one is readable, and the
    /// stand-in shows while the player reports no artwork - or artwork this cannot
    /// read (a `blob:` URL, a picture that fails to decode).
    fn render_cover(self: &Rc<Self>, url: &str) {
        if *self.art_url.borrow() == url {
            return;
        }
        *self.art_url.borrow_mut() = url.to_owned();
        // A new track starts on the stand-in rather than on the last track's
        // cover, which would misrepresent what is playing - on the tile, and on
        // the record in the middle of the media page.
        self.art.set_visible_child_name("fallback");
        self.disc.set_cover(None);
        if url.is_empty() {
            return;
        }

        let me = Rc::downgrade(self);
        let expected = url.to_owned();
        art::load(url, move |texture| {
            let Some(me) = me.upgrade() else {
                return;
            };
            // The cover only lands if it is still the track on the tile.
            if *me.art_url.borrow() != expected {
                return;
            }
            match texture {
                Some(texture) => {
                    me.cover.set_paintable(Some(&texture));
                    me.art.set_visible_child_name("cover");
                    // The record is painted from a cairo copy of the same
                    // texture: a drawing cannot take a `Paintable`, and this is
                    // the one place the cover is read, so the copy is made once
                    // per track rather than once per frame.
                    me.disc.set_cover(Some(&texture));
                }
                None => me.disc.set_cover(None),
            }
        });
    }

    /// The chips that choose which player the tile follows, and the healing that
    /// goes with them: a player this tile was switched to can go away (a browser
    /// tab closing), and then it is back to whichever playerctl picks.
    ///
    /// The row is hidden unless there is a choice to make - a list of one is not a
    /// choice, it is a label pretending to be a button.
    fn render_players(self: &Rc<Self>) {
        let players = self.players.borrow().clone();

        // A player that has gone cannot stay chosen. An *empty* list is not a
        // judgement about the chosen one - it is what a failed listing looks like -
        // so nothing is reset then.
        let gone = match self.target.borrow().name() {
            Some(name) => !players.is_empty() && !players.iter().any(|player| player == name),
            None => false,
        };
        if gone {
            *self.target.borrow_mut() = Player::Active;
        }
        // Which chip the tile is showing: a chosen player by name, or - while it is
        // following playerctl's own choice - the one the track on screen came from.
        // `{{playerName}}` is the plain name, which is exactly what a chip is
        // labelled with, so the two match without a lookup.
        let chosen = match self.target.borrow().name() {
            Some(name) => Some(name.to_owned()),
            None => {
                let playback = self.playback.borrow();
                let player = playback
                    .as_ref()
                    .map(|it| it.track.player.clone())
                    .unwrap_or_default();
                (!player.is_empty()).then_some(player)
            }
        };

        while let Some(child) = self.players_row.first_child() {
            self.players_row.remove(&child);
        }
        while let Some(child) = self.page_players_row.first_child() {
            self.page_players_row.remove(&child);
        }
        for row in [&self.players_row, &self.page_players_row] {
            row.set_visible(players.len() > 1);
        }
        for name in players {
            // The tile and the page each get their own chip: a `gtk::Button`
            // clone *is* the same widget, and one widget cannot sit in two rows.
            let chip = self.player_chip(&name, chosen.as_deref());
            let twin = self.player_chip(&name, chosen.as_deref());
            self.players_row.append(&chip);
            self.page_players_row.append(&twin);
        }
    }

    /// One "follow this player" chip, wired to the tile it belongs to.
    fn player_chip(self: &Rc<Self>, name: &str, chosen: Option<&str>) -> gtk::Button {
        let label = gtk::Label::new(Some(name));
        label.add_css_class("player-name");
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&label, PLAYER_CHIP);
        let chip = gtk::Button::new();
        chip.add_css_class("player-chip");
        chip.set_child(Some(&label));
        chip.set_tooltip_text(Some(&format!("Follow {name}")));
        chip.set_focus_on_click(false);
        chip.set_can_focus(false);
        set_class(&chip, "selected", chosen == Some(name));

        let weak = Rc::downgrade(self);
        let target = self.target.clone();
        let chosen_name = name.to_owned();
        chip.connect_clicked(move |_| {
            *target.borrow_mut() = Player::named(chosen_name.clone());
            // Read straight away rather than waiting for the heartbeat: the whole
            // point of the chip is that the *other* player is on the tile now, and
            // a poll's worth of the old track would be a lie. Only the accent
            // moves by hand, and only the two players are painted - rebuilding
            // the row this button belongs to, from inside its own click handler,
            // is a risk with nothing to gain: the next heartbeat paints it from
            // the truth anyway.
            if let Some(view) = weak.upgrade() {
                view.select_player(&chosen_name);
                let playback = mpris::playback(&target.borrow());
                view.render_media(playback.as_ref());
            }
        });
        chip
    }

    /// Move the accent to the chip that was clicked, without rebuilding the row.
    fn select_player(&self, chosen: &str) {
        for row in [&self.players_row, &self.page_players_row] {
            let mut child = row.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                let Some(button) = widget.downcast_ref::<gtk::Button>() else {
                    continue;
                };
                let label = button.child().and_downcast::<gtk::Label>();
                let mine = label.is_some_and(|label| label.text() == chosen);
                set_class(button, "selected", mine);
            }
        }
    }

    /// The tracks the panel has heard, newest first - what the `status` and
    /// `recent` verbs print.
    pub fn recent_tracks(&self) -> Vec<media::Entry> {
        self.recent.borrow().items().to_vec()
    }

    /// Forget the history, and paint the empty line that follows from it.
    pub fn clear_recent(self: &Rc<Self>) {
        if self.recent.borrow_mut().clear() {
            self.render_recent();
        }
    }

    /// The recently-played cards.
    ///
    /// Rebuilt only when the list they draw changed: a card holds a button under
    /// a pointer that may be resting on it, and a poll every 700ms that replaced
    /// five buttons would be a click that lands on nothing.
    fn render_recent(self: &Rc<Self>) {
        let items = self.recent.borrow().items().to_vec();
        let keys: Vec<String> = items
            .iter()
            .map(|item| format!("{}\u{1f}{}\u{1f}{}", item.title, item.artist, item.url))
            .collect();
        if *self.recent_keys.borrow() == keys {
            return;
        }
        *self.recent_keys.borrow_mut() = keys;

        while let Some(child) = self.recent_row.first_child() {
            self.recent_row.remove(&child);
        }
        self.recent_empty.set_visible(items.is_empty());
        self.recent_row.set_visible(!items.is_empty());

        // How many cards fit, from the same arithmetic the row lays them out
        // with - so a wide card (a tablet) shows more of the history than a
        // narrow one, and no card is ever squeezed below its own text.
        let inner = (self.page_width - 2 * TILE_PAD_X).max(RECENT_MIN);
        let columns = (((inner + 8) / (RECENT_MIN + 8)).clamp(1, RECENT_MAX as i32)) as usize;
        let width = ((inner - (columns as i32 - 1) * 8) / columns as i32).max(RECENT_MIN);
        for item in items.iter().take(columns) {
            let card = self.recent_card(item, width);
            self.recent_row.append(&card);
        }
    }

    /// One card: its cover, the title and the second line, and a click that asks
    /// the player to open the track again.
    fn recent_card(self: &Rc<Self>, item: &media::Entry, width: i32) -> gtk::Button {
        let cover = gtk::Image::new();
        cover.set_pixel_size(RECENT_ART - 6);
        // With the CSS radius this is what keeps the picture inside its rounded
        // tile - the same pair the homescreen's cover uses.
        cover.set_overflow(gtk::Overflow::Hidden);
        let stand_in = icons::lucide(names::MUSIC, 16);
        stand_in.add_css_class("recent-mark");
        let art = gtk::Stack::new();
        art.add_css_class("recent-art");
        art.set_size_request(RECENT_ART, RECENT_ART);
        art.set_valign(gtk::Align::Center);
        art.add_named(&cover, Some("cover"));
        art.add_named(&stand_in, Some("fallback"));
        art.set_visible_child_name("fallback");
        if !item.art.is_empty() {
            // The callback may fire after the row has been rebuilt (the history
            // changed underneath it); painting a detached widget is harmless, and
            // the row that replaced this one loads its own cover.
            let (cover, art) = (cover.clone(), art.clone());
            art::load(&item.art, move |texture| {
                if let Some(texture) = texture {
                    cover.set_paintable(Some(&texture));
                    art.set_visible_child_name("cover");
                }
            });
        }

        let text_width = (width - 2 * RECENT_PAD - RECENT_ART - RECENT_GAP).max(40);
        let title = gtk::Label::new(Some(&item.title));
        title.add_css_class("recent-title");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&title, text_width);
        let under = gtk::Label::new(Some(&item.subtitle()));
        under.add_css_class("recent-sub");
        under.set_xalign(0.0);
        under.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&under, text_width);

        let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        words.append(&title);
        words.append(&under);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, RECENT_GAP);
        row.append(&art);
        row.append(&words);

        let button = gtk::Button::new();
        button.add_css_class("recent-card");
        button.set_child(Some(&row));
        button.set_focus_on_click(false);
        button.set_can_focus(false);
        button.set_size_request(width, -1);

        // The locator is what makes a row playable. A player that will not name
        // the location of a track - Spotify often does not - still gets its row;
        // the tooltip is what explains why a click on it does nothing.
        if item.url.is_empty() {
            button.set_tooltip_text(Some(&format!(
                "{} - the player recorded no location for it",
                item.title
            )));
        } else {
            button.set_tooltip_text(Some(&format!("Play {} again", item.title)));
            let target = self.target.clone();
            let url = item.url.clone();
            button.connect_clicked(move |_| {
                player_command(mpris::open(&target.borrow(), &url));
            });
        }
        button
    }

    /// The notification tile: the count, the newest rows, and the buttons that
    /// only make sense when there is something to act on.
    ///
    /// `state` is the daemon's whole answer - the same snapshot the centre draws
    /// and the bar's badge counts - so the tile can never disagree with either.
    pub fn render_notifications(self: &Rc<Self>, state: &State) {
        *self.notifications.borrow_mut() = state.clone();
        let count = state.count();
        self.notif_count.set_text(&match count {
            0 => "All caught up".to_string(),
            1 => "1 unread notification".to_string(),
            count => format!("{count} unread notifications"),
        });
        // Nothing waiting is good news, and good news need not be the brightest
        // thing in the tile.
        set_class(&self.notif_count, "quiet", count == 0);

        label_of(&self.dnd).set_text(if state.dnd { "DND on" } else { "DND off" });
        set_chip_icon(
            &self.dnd,
            if state.dnd {
                names::BELL_OFF
            } else {
                names::BELL
            },
        );
        set_class(&self.dnd, "on", state.dnd);

        // The quick tile says the same thing as the button above, from the same
        // snapshot - one fact, two places, never two opinions.
        self.dnd_tile.set(
            if state.dnd {
                names::BELL_OFF
            } else {
                names::BELL
            },
            if state.dnd { "On" } else { "Off" },
            if state.dnd {
                TileState::Warn
            } else {
                TileState::Off
            },
            "Toggle do not disturb",
        );

        // Clearing nothing is not a thing to offer.
        self.clear.set_sensitive(count > 0);
        self.notif_actions.set_visible(true);

        self.render_rows(state);
        self.centre.render(state);
    }

    /// The rows: the newest few notifications, made again for a new list.
    ///
    /// Made again rather than reconciled, because the list changes when a
    /// notification arrives - a handful of times an hour - and working out which
    /// row moved would be more code than building them over. The ages are the
    /// part that changes *without* a new list, and they are kept in `ages` for
    /// [`IslandView::render_ages`] to touch while the panel is up.
    ///
    /// A click on a row opens the centre: the tile is a glance, and the page is
    /// where a notification's own buttons live.
    fn render_rows(self: &Rc<Self>, state: &State) {
        while let Some(child) = self.notif_rows.first_child() {
            self.notif_rows.remove(&child);
        }
        self.ages.borrow_mut().clear();

        let now = notify::now_seconds();
        let shown: Vec<&Item> = state.items.iter().take(self.rows).collect();
        for (position, item) in shown.iter().enumerate() {
            if position > 0 {
                // A hairline between two notifications rather than a box around
                // each: the tile is a surface already, and a box inside a box
                // inside a box is where a panel starts to look noisy.
                let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
                separator.add_css_class("notif-sep");
                self.notif_rows.append(&separator);
            }
            let (row, age) = notification_row(item, self.text_width(), now);
            {
                let view = self.clone();
                let click = gtk::GestureClick::new();
                click.connect_released(move |_, _, _, _| view.show_notify());
                row.add_controller(click);
                row.set_cursor_from_name(Some("pointer"));
            }
            self.notif_rows.append(&row);
            self.ages.borrow_mut().push((age, (*item).clone()));
        }

        // What the tile cannot show, admitted rather than hidden: it is the
        // daemon's count, and the page is one click away.
        let hidden = state.count().saturating_sub(shown.len());
        if hidden > 0 && !shown.is_empty() {
            let more = gtk::Label::new(Some(&format!("+{hidden} more")));
            more.add_css_class("notif-more");
            more.set_xalign(0.0);
            self.notif_rows.append(&more);
        }
    }

    /// Keep the ages honest: a row that says `5 min` has to become `6 min` with
    /// nothing having arrived in between. Called on the heartbeat, and only while
    /// the panel is up.
    pub fn render_ages(&self) {
        let now = notify::now_seconds();
        for (label, item) in self.ages.borrow().iter() {
            label.set_text(&item.age(now));
        }
        self.centre.render_ages();
        // The clipboard rows have the same problem for the same reason.
        self.clipboard_page.render_ages();
    }

    /// How wide a row's text column is: the panel's left column, less the padding
    /// the tile and the row put around it, less the icon badge and the gap beside
    /// it.
    fn text_width(&self) -> i32 {
        (self.column_width - 2 * TILE_PAD_X - 2 * ROW_PAD_X - ROW_ART).max(40)
    }

    /// The state chips in the header: what is playing and what is waiting.
    pub fn render_chips(&self, playback: Option<&Playback>, state: &State) {
        let mut wanted: Vec<(String, &str)> = Vec::new();
        if let Some(playback) = playback {
            wanted.push((
                if playback.playing {
                    "playing".to_string()
                } else {
                    "paused".to_string()
                },
                if playback.playing { "playing" } else { "dim" },
            ));
        }
        if state.count() > 0 {
            wanted.push((format!("{} unread", state.count()), "warn"));
        }
        if state.dnd {
            wanted.push(("DND".to_string(), "warn"));
        }

        // Rebuilding a few labels on every repaint is cheaper than working out
        // which of them changed, and the repaints are once a second.
        while let Some(child) = self.chips.first_child() {
            self.chips.remove(&child);
        }
        for (text, class) in wanted {
            let chip = gtk::Label::new(Some(&text));
            chip.add_css_class("chip");
            chip.add_css_class(class);
            self.chips.append(&chip);
        }
    }

    /// Page the calendar by whole months.
    pub fn shift_month(self: &Rc<Self>, delta: i32) {
        let next = self.month.borrow().shift(delta);
        *self.month.borrow_mut() = next;
        self.render_calendar();
    }

    /// Draw the month grid.
    ///
    /// The grid is a glance, not the calendar: a day that has entries is marked,
    /// and clicking any day opens the full page on it. The summary line under
    /// the grid is what makes that discoverable at all.
    pub fn render_calendar(self: &Rc<Self>) {
        let month = *self.month.borrow();
        self.calendar_title.set_text(&month.title());

        while let Some(child) = self.calendar_grid.first_child() {
            self.calendar_grid.remove(&child);
        }

        let today = Stamp::today();
        let today_month = Month::new(today.year_month().0, today.year_month().1 as i32);
        let today_day = today.day_of_month();

        // The weekday headings, then the six weeks of the month.
        for (column, name) in WEEKDAYS.iter().enumerate() {
            let label = gtk::Label::new(Some(name));
            label.add_css_class("cal-head");
            self.calendar_grid.attach(&label, column as i32, 0, 1, 1);
        }
        for (row, week) in month.weeks().iter().enumerate() {
            for (column, day) in week.iter().enumerate() {
                let label = gtk::Label::new(None);
                label.add_css_class("cal-day");
                if *day > 0 {
                    label.set_text(&day.to_string());
                }
                // Saturday and Sunday sit at the right of a Monday-first week.
                if column >= 5 {
                    label.add_css_class("weekend");
                }
                let stamp = Stamp::from_ymd(month.year, month.month as u32, (*day).max(1) as u32)
                    .filter(|_| *day > 0);
                if let Some(stamp) = stamp {
                    if self.calendar.borrow().count_on(stamp.day) > 0 {
                        label.add_css_class("has-entries");
                    }
                    if *day == today_day as i32 && today_month == Some(month) {
                        label.add_css_class("today");
                    }
                    // A click on a day is what "the calendar is clickable" means
                    // on the homescreen; it opens the page on that day rather
                    // than on whatever day the page last showed.
                    let weak = Rc::downgrade(self);
                    let click = gtk::GestureClick::new();
                    click.connect_released(move |_, _, _, _| {
                        if let Some(view) = weak.upgrade() {
                            view.show_calendar_on(stamp.day);
                        }
                    });
                    label.add_controller(click);
                    label.set_tooltip_text(Some("Open the full calendar"));
                    label.set_cursor_from_name(Some("pointer"));
                }
                self.calendar_grid
                    .attach(&label, column as i32, row as i32 + 1, 1, 1);
            }
        }

        let count = self.calendar.borrow().count_on(today.day);
        self.calendar_summary.set_text(&match count {
            0 => "Nothing today · click a day".to_string(),
            1 => "1 entry today".to_string(),
            count => format!("{count} entries today"),
        });

        // Today's small agenda: the first three, time first, reminders in their
        // own colour, and an honest "+N more" rather than a silent cut. The
        // rows are what the tile is for; the count above is the heading.
        while let Some(child) = self.calendar_list.first_child() {
            self.calendar_list.remove(&child);
        }
        let entries: Vec<Entry> = self
            .calendar
            .borrow()
            .entries_on(today.day)
            .into_iter()
            .cloned()
            .collect();
        for entry in entries.iter().take(MINI_ROWS) {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.add_css_class("cal-mini-row");
            if entry.kind == Kind::Reminder {
                row.add_css_class("reminder");
            }
            if entry.done {
                row.add_css_class("done");
            }
            let time = gtk::Label::new(Some(&entry.stamp_on(today.day).time_label()));
            time.add_css_class("cal-mini-time");
            time.set_xalign(0.0);
            time.set_size_request(MINI_TIME, -1);
            row.append(&time);
            let title = gtk::Label::new(Some(&entry.title));
            title.add_css_class("cal-mini-title");
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&title, self.calendar_width - MINI_TIME - 6);
            row.append(&title);
            self.calendar_list.append(&row);
        }
        if entries.len() > MINI_ROWS {
            let more = gtk::Label::new(Some(&format!("+{} more", entries.len() - MINI_ROWS)));
            more.add_css_class("cal-mini-more");
            more.set_xalign(0.0);
            self.calendar_list.append(&more);
        }
    }
}

// ---------------------------------------------------------------------------
// Small building blocks
// ---------------------------------------------------------------------------

/// One section heading: the mark and the 10px word beside it. Shared by the
/// tiles and by the rail-free headings, so a section reads the same wherever it
/// is.
pub(crate) fn section_row(title: &str, icon: &str) -> gtk::Box {
    let heading = icons::lucide(icon, SMALL_ICON);
    heading.add_css_class("section-icon");
    let name = gtk::Label::new(Some(title));
    name.add_css_class("section");
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.add_css_class("section-row");
    line.append(&heading);
    line.append(&name);
    line
}

/// A tile: the nested surface inside the card, with its section heading.
pub(crate) fn tile(title: &str, icon: &str) -> gtk::Box {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tile.add_css_class("tile");
    tile.append(&section_row(title, icon));
    tile
}

/// A tile whose heading carries a tool at its right end (the calendar tile's
/// "open the full calendar" mark), answering with the heading row so the caller
/// can put it there.
pub(crate) fn tile_with_head(title: &str, icon: &str) -> (gtk::Box, gtk::Box) {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tile.add_css_class("tile");
    let head = section_row(title, icon);
    tile.append(&head);
    (tile, head)
}

/// A rail button: a mark over its word, the shape a page switch has. It is
/// deliberately taller than it is wide, so the word is not what decides how much
/// room the rail takes from the card.
fn rail_button(icon: &str, label: &str, current: bool) -> gtk::Button {
    let mark = icons::lucide(icon, RAIL_ICON);
    mark.add_css_class("rail-icon");
    let word = gtk::Label::new(Some(label));
    word.add_css_class("rail-label");
    word.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    column.set_halign(gtk::Align::Center);
    column.set_valign(gtk::Align::Center);
    column.append(&mark);
    column.append(&word);

    let button = gtk::Button::new();
    button.add_css_class("rail-button");
    if current {
        // The accent marks the page that is showing. It starts on Home because
        // that is what the card opens on; `set_current` moves it afterwards.
        button.add_css_class("current");
    }
    button.set_child(Some(&column));
    button.set_tooltip_text(Some(label));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

/// A system tile's reading: one fixed-width number, so the three bars start and
/// end on the same column however the numbers are spelled.
fn metric_value() -> gtk::Label {
    let label = gtk::Label::new(Some("—"));
    label.add_css_class("metric-value");
    label.set_xalign(1.0);
    label.set_size_request(METRIC_VALUE, -1);
    label
}

fn metric_bar() -> gtk::ProgressBar {
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("metric-bar");
    bar.set_show_text(false);
    bar.set_valign(gtk::Align::Center);
    bar.set_hexpand(true);
    bar
}

/// One row of the system tile: the mark and the name on the left, the number and
/// its meter on the right. The meter is what makes the row a glance rather than
/// a number.
fn metric_row(icon: &str, name: &str, value: &gtk::Label, bar: &gtk::ProgressBar) -> gtk::Box {
    let mark = icons::lucide(icon, METRIC_ICON);
    mark.add_css_class("metric-icon");
    let label = gtk::Label::new(Some(name));
    label.add_css_class("metric-name");
    label.set_xalign(0.0);
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    left.set_size_request(METRIC_MARK, -1);
    left.append(&mark);
    left.append(&label);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("metric-row");
    row.append(&left);
    row.append(value);
    row.append(bar);
    row
}

/// One notification row: the application's badge, what it said, and how long ago.
///
/// The age label comes back with the row because it is the one part of a row that
/// changes while nothing else does - see [`IslandView::render_ages`].
fn notification_row(item: &Item, text_width: i32, now: u64) -> (gtk::Box, gtk::Label) {
    // The badge the icon sits on. It is drawn whether or not there is a picture,
    // so every row has the same shape: the icon theme's answer decides what sits
    // inside it, not the box.
    const ART: i32 = 24;
    let art = gtk::Stack::new();
    art.add_css_class("notif-art");
    art.set_size_request(ART, ART);
    art.set_halign(gtk::Align::Start);
    art.set_valign(gtk::Align::Center);
    let image = gtk::Image::new();
    image.set_pixel_size(ART - 8);
    let letter = gtk::Label::new(Some(&text::initial(&item.app)));
    letter.add_css_class("notif-letter");
    art.add_named(&image, Some("icon"));
    art.add_named(&letter, Some("letter"));
    art.set_visible_child_name("letter");
    // The hint is an icon name or the path of a file the sender attached, and
    // `by_name` answers both. With no hint at all the application's own name is
    // the best guess - and that one goes through the desktop entries, because a
    // name is not an icon name until it has been looked up (`Telegram` is the
    // application, `telegram` the icon). An application the theme has nothing for
    // stands on its first letter, which still says which one it is.
    let paintable = if item.icon.is_empty() {
        icons::paintable(&item.app, ART - 8)
    } else {
        icons::by_name(&item.icon, ART - 8)
    };
    if let Some(paintable) = paintable {
        image.set_paintable(Some(&paintable));
        art.set_visible_child_name("icon");
    }

    // The application and the age on one line, with the age pushed to the end.
    // A sender that names no application gets its summary up there instead - and
    // then there is nothing left for a second line.
    let named = !item.app.is_empty();
    let app = gtk::Label::new(Some(if named { &item.app } else { item.title() }));
    app.add_css_class("notif-app");
    app.set_xalign(0.0);
    app.set_ellipsize(gtk::pango::EllipsizeMode::End);
    app.set_hexpand(true);
    let age = gtk::Label::new(Some(&item.age(now)));
    age.add_css_class("notif-age");
    age.set_xalign(1.0);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    head.append(&app);
    head.append(&age);

    let title = gtk::Label::new(Some(item.title()));
    title.add_css_class("notif-text");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
    words.set_hexpand(true);
    words.append(&head);
    if named {
        words.append(&title);
    }

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("notif-row");
    if item.urgency >= 2 {
        // What swaync holds on screen until it is dealt with, so it is worth
        // noticing at a glance in the list as well.
        row.add_css_class("critical");
    }
    // What the sender wrote, in full: the row has room for one line of it.
    row.set_tooltip_text(Some(&item.tooltip()));
    row.append(&art);
    row.append(&words);

    // Capped, both of them: an ellipsised label still asks for its whole text when
    // it is measured, and a row that asked for too much would widen the column -
    // and with it the card, whose width is what the panel's hover zone is
    // measured against.
    text::cap_width(&app, text_width - ROW_AGE - 6);
    text::cap_width(&title, text_width);

    (row, age)
}

/// A button with an icon and a word, the way every control in this panel is
/// built: the icon carries the meaning, the word removes the doubt.
pub(crate) fn chip_button(icon: &str, label: &str, action: impl Fn() + 'static) -> gtk::Button {
    let icon = icons::lucide(icon, SMALL_ICON);
    let text = gtk::Label::new(Some(label));
    text.add_css_class("chip-text");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.append(&icon);
    row.append(&text);

    let button = gtk::Button::new();
    button.add_css_class("chipbtn");
    button.set_child(Some(&row));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button.connect_clicked(move |_| action());
    button
}

/// A button that is only an icon, for the transport and the calendar paging.
pub(crate) fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    icon_button_sized(icon, tooltip, BUTTON_ICON)
}

/// The same, at the size a *player page's* buttons draw at - the calendar's
/// paging marks and the media page's transport are not the same control.
fn icon_button_sized(icon: &str, tooltip: &str, size: i32) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icons::lucide(icon, size)));
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

/// The text label inside a [`chip_button`] - the half that changes wording while
/// the icon stays.
pub(crate) fn label_of(button: &gtk::Button) -> gtk::Label {
    button
        .child()
        .and_downcast::<gtk::Box>()
        .and_then(|row| row.last_child())
        .and_downcast::<gtk::Label>()
        .expect("a chip button's second child is its label")
}

/// The icon inside a [`chip_button`] - the half that stays while the word
/// beside it changes.
fn icon_of(button: &gtk::Button) -> gtk::Image {
    button
        .child()
        .and_downcast::<gtk::Box>()
        .and_then(|row| row.first_child())
        .and_downcast::<gtk::Image>()
        .expect("a chip button's first child is its icon")
}

/// Re-point a chip's icon at another drawing, which is how the DND switch says
/// which way it is switched without the button being rebuilt.
pub(crate) fn set_chip_icon(button: &gtk::Button, icon: &str) {
    icons::set_lucide(&icon_of(button), icon, SMALL_ICON);
}

/// A button that is *only* an icon (see [`icon_button_sized`]), re-pointed at
/// another drawing: the play button becomes a pause in place, because rebuilding
/// it would take the button out from under the pointer that is resting on it.
fn paint_button_icon(button: &gtk::Button, icon: &str, size: i32) {
    if let Some(image) = button.child().and_downcast::<gtk::Image>() {
        icons::set_lucide(&image, icon, size);
    }
}

pub(crate) fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Run one of the player's commands. Fire and forget: what the player did comes
/// back through the next poll, so the tile never guesses - and a player that
/// refuses a command (a browser asked to shuffle, a stream with no length to seek
/// in) is worth a line on stderr, not a dialog inside a popup.
fn player_command(result: Result<(), String>) {
    if let Err(error) = result {
        eprintln!("hypr-osd-island: {error}");
    }
}

// ---------------------------------------------------------------------------
// The player's controls, once
// ---------------------------------------------------------------------------

/// How a player control is drawn: at the size of the homescreen's tile, or at
/// the size of the media page. The two surfaces show the same player, so they
/// are built by the same three blocks below - only the class and the icon size
/// differ.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scale {
    Tile,
    Page,
}

impl Scale {
    /// The size an icon-only control draws its mark at.
    fn icon(self) -> i32 {
        match self {
            Scale::Tile => BUTTON_ICON,
            Scale::Page => PAGE_ICON,
        }
    }

    /// The extra class the control wears at this scale (`button.transport-button.page`
    /// and friends in `island.css`), or `None` for the tile's own size.
    fn class(self) -> Option<&'static str> {
        match self {
            Scale::Tile => None,
            Scale::Page => Some("page"),
        }
    }
}

/// The progress read-out: the bar, the two times, and the click that seeks.
///
/// One builder for the tile and the page, because a seek is a seek: the bar and
/// the times are one click target (three pixels of bar is not something to aim
/// at), and the arithmetic that turns where the pointer landed into a second of
/// the track lives in exactly one place.
struct SeekBlock {
    root: gtk::Box,
    bar: gtk::ProgressBar,
    elapsed: gtk::Label,
    total: gtk::Label,
}

impl SeekBlock {
    fn new(
        target: &Rc<RefCell<Player>>,
        playback: &Rc<RefCell<Option<Playback>>>,
        scale: Scale,
    ) -> SeekBlock {
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(false);
        bar.set_valign(gtk::Align::Center);
        let elapsed = gtk::Label::new(Some("0:00"));
        elapsed.add_css_class("time");
        elapsed.set_xalign(0.0);
        let total = gtk::Label::new(Some("0:00"));
        total.add_css_class("time");
        total.set_xalign(1.0);
        let times = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        times.append(&elapsed);
        times.append(&total);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
        root.add_css_class("seek");
        if let Some(class) = scale.class() {
            root.add_css_class(class);
        }
        root.set_tooltip_text(Some("Click to seek"));
        root.append(&bar);
        root.append(&times);
        {
            let target = target.clone();
            let playback = playback.clone();
            // The width the fraction is measured against is the widget's own,
            // read when the click lands - the block can have been re-laid out
            // since (the card grows when a track arrives).
            let gesture = gtk::GestureClick::new();
            gesture.connect_released(move |gesture, _, x, _| {
                let (Some(widget), Some(current)) = (gesture.widget(), playback.borrow().clone())
                else {
                    return;
                };
                let width = f64::from(widget.width());
                if width <= 0.0 || current.length == 0 {
                    return;
                }
                let seconds = current.second_at((x / width).clamp(0.0, 1.0));
                player_command(mpris::seek(&target.borrow(), seconds));
                // Paint where the track now is rather than where it was: waiting
                // for the next poll would show the old position for as long as the
                // poll takes. The poll reads the truth back anyway, so a seek the
                // player refuses corrects itself on the next tick.
                if let Some(current) = playback.borrow_mut().as_mut() {
                    current.position = seconds * 1_000_000;
                }
            });
            root.add_controller(gesture);
        }
        SeekBlock {
            root,
            bar,
            elapsed,
            total,
        }
    }

    /// A stream with no length has no progress to draw; a bar stuck at zero would
    /// claim it had just started - and there would be nothing to seek in either.
    /// `None` is a player that is not running at all.
    fn set(&self, playback: Option<&Playback>) {
        match playback {
            Some(playback) if playback.length > 0 => {
                self.bar.set_fraction(playback.fraction());
                self.elapsed.set_text(&playback.elapsed());
                self.total.set_text(&playback.total());
                self.root.set_visible(true);
            }
            _ => {
                self.bar.set_fraction(0.0);
                self.root.set_visible(false);
            }
        }
    }
}

/// The five transport buttons: shuffle, back, play, forward, repeat - the two on
/// the outside *states*, the three in the middle actions.
struct TransportRow {
    root: gtk::Box,
    play: gtk::Button,
    shuffle: gtk::Button,
    repeat: gtk::Button,
    icon: i32,
}

impl TransportRow {
    fn new(
        target: &Rc<RefCell<Player>>,
        playback: &Rc<RefCell<Option<Playback>>>,
        scale: Scale,
    ) -> TransportRow {
        let icon = scale.icon();
        // What is on both sides of the play button is the state of the player
        // rather than another action, and both read their state from what is on
        // screen - which the poll then reads back from the player.
        let shuffle = transport_button(names::SHUFFLE, "Shuffle is off", scale, {
            let target = target.clone();
            let playback = playback.clone();
            move || {
                let on = playback.borrow().as_ref().is_some_and(|it| it.shuffle);
                player_command(mpris::set_shuffle(&target.borrow(), !on));
            }
        });
        let previous = transport_button(names::SKIP_BACK, "Previous track", scale, {
            let target = target.clone();
            move || player_command(mpris::skip(Direction::Previous, &target.borrow()))
        });
        let play = transport_button(names::PLAY, "Play or pause", scale, {
            let target = target.clone();
            move || player_command(mpris::play_pause(&target.borrow()))
        });
        play.add_css_class("primary");
        let next = transport_button(names::SKIP_FORWARD, "Next track", scale, {
            let target = target.clone();
            move || player_command(mpris::skip(Direction::Next, &target.borrow()))
        });
        let repeat = transport_button(names::REPEAT, "Repeat is off", scale, {
            let target = target.clone();
            let playback = playback.clone();
            move || {
                let next = playback
                    .borrow()
                    .as_ref()
                    .map(|it| it.repeat.next())
                    .unwrap_or_default();
                player_command(mpris::set_repeat(&target.borrow(), next));
            }
        });

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.add_css_class("transport");
        if let Some(class) = scale.class() {
            root.add_css_class(class);
        }
        // The tile's row sits in the middle of its tile; the page's sits at the
        // start of the words it belongs to.
        root.set_halign(match scale {
            Scale::Tile => gtk::Align::Center,
            Scale::Page => gtk::Align::Start,
        });
        for button in [&shuffle, &previous, &play, &next, &repeat] {
            root.append(button);
        }

        TransportRow {
            root,
            play,
            shuffle,
            repeat,
            icon,
        }
    }

    /// `None` is a player that is not running: the row keeps its shape and loses
    /// its voice, the way every disabled control in this panel does.
    fn set(&self, playback: Option<&Playback>) {
        self.root.set_sensitive(playback.is_some());
        let playing = playback.is_some_and(|playback| playback.playing);
        paint_button_icon(
            &self.play,
            if playing { names::PAUSE } else { names::PLAY },
            self.icon,
        );
        // A playing player's play button wears the accent: it is the one control
        // in the row that says what is happening rather than what could.
        set_class(&self.play, "playing", playing);
        let Some(playback) = playback else {
            set_class(&self.shuffle, "on", false);
            set_class(&self.repeat, "on", false);
            return;
        };
        // The two toggles wear the accent while they are on, the way the DND
        // switch does - a state worth seeing without reading a tooltip. Which
        // *kind* of repeat it is has no drawing of its own, so it goes in the
        // tooltip, which is also the only place it fits.
        set_class(&self.shuffle, "on", playback.shuffle);
        set_class(&self.repeat, "on", playback.repeat != Repeat::Off);
        self.shuffle.set_tooltip_text(Some(if playback.shuffle {
            "Shuffle is on"
        } else {
            "Shuffle is off"
        }));
        self.repeat.set_tooltip_text(Some(match playback.repeat {
            Repeat::Off => "Repeat is off",
            Repeat::Track => "Repeating this track",
            Repeat::All => "Repeating the queue",
        }));
    }
}

/// The player's *own* volume - not the sink's: a player at 40% of a sink at 80%
/// is an ordinary state, and the sink's step belongs to the volume element.
struct VolumeRow {
    root: gtk::Box,
    slider: gtk::Scale,
    value: gtk::Label,
}

impl VolumeRow {
    fn new(
        target: &Rc<RefCell<Player>>,
        settle: &Rc<Timer>,
        settling: &Rc<Cell<bool>>,
        scale: Scale,
    ) -> VolumeRow {
        let mark = icons::lucide(names::VOLUME_HIGH, scale.icon());
        mark.add_css_class("volume-icon");
        mark.set_valign(gtk::Align::Center);
        // `change-value` is the *user's* intent - a drag, a scroll, an arrow key -
        // and is not emitted for a programmatic `set_value`, which is what lets
        // the poll paint a level without commanding the player.
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
        slider.add_css_class("volume");
        slider.set_hexpand(true);
        slider.set_valign(gtk::Align::Center);
        slider.set_draw_value(false);
        let value = gtk::Label::new(None);
        value.add_css_class("value");
        value.set_valign(gtk::Align::Center);
        value.set_xalign(1.0);
        value.set_width_chars(4);

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("volume-row");
        if let Some(class) = scale.class() {
            root.add_css_class(class);
        }
        root.append(&mark);
        root.append(&slider);
        root.append(&value);
        {
            let target = target.clone();
            let settle = settle.clone();
            let settling = settling.clone();
            let level = Rc::new(Cell::new(0.0_f64));
            slider.connect_change_value(move |_, _, value| {
                level.set(value);
                settling.set(true);
                let target = target.clone();
                let settling = settling.clone();
                let level = level.clone();
                settle.arm(VOLUME_SETTLE, move || {
                    player_command(mpris::set_volume(&target.borrow(), level.get()));
                    settling.set(false);
                });
                glib::Propagation::Proceed
            });
        }
        {
            // The number follows the fill while a drag is in flight, which the
            // poll cannot do: it is not allowed to touch the slider then.
            let value = value.clone();
            slider.connect_value_changed(move |slider| {
                value.set_text(&format!("{}%", (slider.value() * 100.0).round() as i32));
            });
        }

        VolumeRow {
            root,
            slider,
            value,
        }
    }

    fn set(&self, playback: Option<&Playback>, settling: bool) {
        match playback.and_then(|playback| playback.volume) {
            // While a drag is in flight the slider belongs to the pointer: the
            // poll may not pull it back under the finger, and the level the drag
            // settles on is what reaches the player a moment later.
            Some(_) if settling => self.root.set_visible(true),
            // A player that reports no volume of its own - a browser usually does
            // not - gets no row at all, rather than one that cannot do anything.
            Some(level) => {
                self.slider.set_value(level);
                self.value
                    .set_text(&format!("{}%", (level * 100.0).round() as i32));
                self.root.set_visible(true);
            }
            None => self.root.set_visible(false),
        }
    }
}

/// One transport button, at the size its surface draws.
fn transport_button(
    icon: &str,
    tooltip: &str,
    scale: Scale,
    action: impl Fn() + 'static,
) -> gtk::Button {
    let button = icon_button_sized(icon, tooltip, scale.icon());
    button.add_css_class("transport-button");
    if let Some(class) = scale.class() {
        button.add_css_class(class);
    }
    button.connect_clicked(move |_| action());
    button
}
