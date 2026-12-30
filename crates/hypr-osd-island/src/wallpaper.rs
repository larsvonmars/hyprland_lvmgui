//! The island's wallpaper page: the desktop's background, chosen by looking at
//! it.
//!
//! It replaces the settings window's old Wallpaper page, and it replaces it
//! because of what that page could not do: a settings page is a list of keys, and
//! the one thing a wallpaper needs is to be **seen**. This page is a picture
//! first - a hero of what is on the screen now - and the keys are the few a
//! picture actually has.
//!
//! ```text
//!  ┌ wallpaper                                   [hyprpaper running] [⟳] ┐
//!  │ ┌──────────────┐ 1022522.jpg                                       │
//!  │ │              │ /home/lars/Bilder/Wallpapers · 3840 × 2160         │
//!  │ │   picture    │ on every screen · cover                           │
//!  │ └──────────────┘ [Lock] [Login] [Restart]                          │
//!  │ displays        [All screens] [DP-1] [eDP-1]                       │
//!  │                 fit [cover] [contain] [tile] [fill]                │
//!  │ library         14 pictures · 2 folders          [+ Folder] [⇄]    │
//!  │ ┌────┐┌────┐┌────┐┌────┐┌────┐┌────┐                               │
//!  │ │    ││    ││    ││    ││    ││    │                               │
//!  │ └────┘└────┘└────┘└────┘└────┘└────┘                               │
//!  │ slideshow       [folder] every [- 30s +] [random] [recursive]      │
//!  │ ~/Bilder/Wallpapers ✕   ~/Bilder/Walls ✕                           │
//!  └────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! Three dimensions the old rows had no room for:
//!
//! * **Pictures, many of them.** The library is every picture in the folders
//!   `~/.config/hypr-osd/wallpaper.conf` names (`library = a:b`), plus the folder
//!   of whatever is in force, drawn as a grid of thumbnails. One tap puts the
//!   picture on the chosen output through hyprpaper's IPC - the same request the
//!   settings page made, one picture at a time.
//! * **Outputs, one picture each.** The chips select the screen the *next* tap
//!   is for: `All screens` writes the fallback block, a connector writes
//!   `monitor.<connector>` (see [`hypr_osd_core::wallpaper`]), which the generator
//!   turns into a block of its own - so the laptop's panel and the monitor beside
//!   it can wear different pictures and different fit modes.
//! * **A slideshow, from the page.** Clicking a *folder* chip makes that folder
//!   the slideshow, and the knobs beside it edit hyprpaper's `timeout`, `order`
//!   and `recursive`.
//!
//! The picture a change puts on screen is the one this page also hands to the
//! lock screen and the greeter (the **Lock** and **Login** chips): both draw a
//! *still*, so a slideshow folder is shared as its first picture - a path neither
//! of them could read.
//!
//! Thumbnails are decoded one per idle turn ([`thumbnail`]): a folder of 4K
//! pictures would otherwise park the main loop - and with it the bar's hover - for
//! a second while the grid filled in. A half-drawn grid that fills in is the
//! better trade, and the placeholder is the card's own surface so it looks like a
//! tile that is loading rather than one that failed.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::icons::{self, names};
use hypr_osd_core::text;
use hypr_osd_core::{config, hardware, lock, login, monitors, wallpaper, Config};

use crate::media;
use crate::view;

/// How tall the hero is - a wide crop of the picture, not the whole of it: this
/// is "is this the one I meant", and a screen-tall picture would push the grid
/// off the page. 120px plus the tiles below it is what keeps the whole card
/// inside the laptop's own 912px screen.
const PREVIEW_HEIGHT: i32 = 120;
/// The radius the hero and the thumbnails are clipped to (`picture.wall-preview`
/// and `drawingarea.wall-thumb` in `island.css`).
const HERO_RADIUS: i32 = 12;
/// One thumbnail, and the gap between two of them (`box.wall-grid`).
const THUMB_W: i32 = 108;
const THUMB_H: i32 = 64;
/// The gap between two thumbnails, and the radius the picture is clipped to
/// (`drawingarea.wall-thumb` in `island.css`).
const THUMB_GAP: i32 = 8;
const THUMB_RADIUS: i32 = 7;
/// How many pictures the grid draws at most. A wallpaper folder can be an
/// archive; the picker offers the first ones (and the filter finds the rest).
const TILE_MAX: usize = 60;
/// How far one press of the slide-time marks moves the timeout.
const SLIDE_STEP: i32 = 5;
/// The page's horizontal inset - `box.page` and `box.tile` in `island.css`.
const PAGE_PAD: i32 = 12;

/// One thumbnail waiting to be decoded.
///
/// The generation is what a rebuilt grid checks against: a decode that was
/// queued for a grid that no longer exists must not paint into a widget that has
/// been thrown away (and a 4K decode is long enough for that to happen).
struct Job {
    path: PathBuf,
    area: gtk::DrawingArea,
    image: Rc<RefCell<Option<cairo::ImageSurface>>>,
    generation: u64,
}

pub struct WallpaperPage {
    /// The page, for the island's stack.
    pub root: gtk::Box,
    /// The daemon's state, beside the heading.
    state: gtk::Label,
    /// What the last action did, in one line.
    note: gtk::Label,
    /// The hero: the picture, or the stand-in when nothing is chosen. The
    /// picture is a *drawing* of a fixed size rather than a `GtkPicture`: the
    /// widget's natural size would otherwise be the paintable's own 3840px, and
    /// the card's width is what the panel's hover zone is measured against.
    hero: gtk::Stack,
    hero_area: gtk::DrawingArea,
    hero_image: Rc<RefCell<Option<cairo::ImageSurface>>>,
    /// The picture the hero was last painted with, so a repaint that changes a
    /// chip does not decode a 4K file again - and the source size it came at, for
    /// the caption under it.
    hero_path: RefCell<String>,
    hero_dims: RefCell<Option<(i32, i32)>>,
    /// The picture's name, its size (or slideshow), and where it is in force.
    name: gtk::Label,
    meta: gtk::Label,
    applied: gtk::Label,
    /// The output the next tap is for; empty is every screen.
    selected: RefCell<String>,
    display_row: gtk::Box,
    fit_row: gtk::Box,
    /// "give every screen this picture" and "let this screen follow the others".
    mirror: gtk::Button,
    unfollow: gtk::Button,
    /// The library's grid, the line above it, the field that filters it and the
    /// text in it.
    grid: gtk::Grid,
    grid_head: gtk::Label,
    search: gtk::SearchEntry,
    filter: RefCell<String>,
    folders: gtk::Box,
    pictures: RefCell<Vec<PathBuf>>,
    /// The slide-time reading, the two switches beside it, and the daemon's two
    /// read-at-start-up knobs.
    slide: gtk::Label,
    order: gtk::Button,
    recursive: gtk::Button,
    splash: gtk::Button,
    ipc: gtk::Button,
    offset: gtk::Label,
    opacity: gtk::Label,
    /// Bumped every time the grid is rebuilt, so a decode queued for the old one
    /// is dropped instead of painted.
    generation: Cell<u64>,
    pending: RefCell<Vec<Job>>,
    /// The page's own width, for capping every label it can be handed, and the
    /// hero's two numbers.
    width: i32,
    preview_width: i32,
    /// The scroller the body sits in: capped to the screen the card opens on, so
    /// the page can never be taller than the output it is drawn on.
    page_scroll: gtk::ScrolledWindow,
}

impl WallpaperPage {
    pub fn new(width: i32) -> Rc<WallpaperPage> {
        let inner = width - 2 * PAGE_PAD;
        let preview_width = ((inner * 2) / 5).max(220);
        let words_width = (inner - preview_width - 16).max(160);

        // ---- the heading ---------------------------------------------------
        let head = view::section_row("wallpaper", names::DISPLAY);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let state = gtk::Label::new(None);
        state.add_css_class("chip");
        state.add_css_class("dim");
        state.set_valign(gtk::Align::Center);
        let refresh = view::icon_button(names::ROTATE_CW, "Read the folders again");
        head.append(&spacer);
        head.append(&state);
        head.append(&refresh);

        // ---- the hero ------------------------------------------------------
        // The canvas the picture is painted on: the same size the picture is
        // cropped to, and never any wider - the hero is as wide as the page says
        // and no picture gets a vote.
        let hero_image: Rc<RefCell<Option<cairo::ImageSurface>>> = Rc::new(RefCell::new(None));
        let hero_area = gtk::DrawingArea::new();
        hero_area.add_css_class("wall-preview");
        hero_area.set_size_request(preview_width, PREVIEW_HEIGHT);
        {
            let hero_image = hero_image.clone();
            hero_area.set_draw_func(move |_, cr, width, height| {
                round_rect(
                    cr,
                    f64::from(width),
                    f64::from(height),
                    f64::from(HERO_RADIUS),
                );
                cr.clip();
                match hero_image.borrow().as_ref() {
                    Some(surface) => {
                        cr.set_source_surface(surface, 0.0, 0.0).ok();
                        cr.paint().ok();
                    }
                    None => {
                        let (r, g, b, _) = media::colour("card_top");
                        cr.set_source_rgba(r, g, b, 1.0);
                        cr.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
                        cr.fill().ok();
                    }
                }
            });
        }

        // What the hero says before anything is chosen. A picture picker with an
        // empty black rectangle in it looks broken; this says what to do.
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 4);
        empty.add_css_class("wall-empty");
        empty.set_size_request(preview_width, PREVIEW_HEIGHT);
        empty.set_halign(gtk::Align::Fill);
        empty.set_valign(gtk::Align::Fill);
        let empty_mark = icons::lucide(names::DISPLAY, 26);
        empty_mark.add_css_class("wall-empty-mark");
        empty_mark.set_halign(gtk::Align::Center);
        empty_mark.set_valign(gtk::Align::End);
        empty_mark.set_vexpand(true);
        let empty_word = gtk::Label::new(Some("No picture yet"));
        empty_word.add_css_class("wall-empty-word");
        empty_word.set_valign(gtk::Align::Start);
        empty_word.set_vexpand(true);
        empty.append(&empty_mark);
        empty.append(&empty_word);

        let hero = gtk::Stack::new();
        hero.add_css_class("wall-hero-picture");
        hero.set_hhomogeneous(false);
        hero.set_vhomogeneous(false);
        hero.set_transition_type(gtk::StackTransitionType::Crossfade);
        hero.add_named(&hero_area, Some("picture"));
        hero.add_named(&empty, Some("empty"));
        hero.set_visible_child_name("empty");

        let name = gtk::Label::new(Some("No wallpaper yet"));
        name.add_css_class("wall-name");
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&name, words_width);
        let meta = gtk::Label::new(None);
        meta.add_css_class("wall-meta");
        meta.set_xalign(0.0);
        meta.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&meta, words_width);
        let applied = gtk::Label::new(None);
        applied.add_css_class("chip");
        applied.add_css_class("accent");
        applied.set_xalign(0.0);
        applied.set_halign(gtk::Align::Start);
        applied.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&applied, words_width / 2);

        // The two faces this picture can be handed to, and the daemon restart
        // the splash and `ipc` knobs need - the same three the settings page
        // carried, moved to where the picture is.
        let use_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        use_row.add_css_class("wall-uses");
        let use_lock = view::chip_button(names::LOCK, "Lock", || {});
        use_lock.set_tooltip_text(Some("Draw this picture behind the lock screen"));
        let use_login = view::chip_button(names::MONITOR, "Login", || {});
        use_login.set_tooltip_text(Some("Render this picture into the login screen"));
        let restart = view::icon_button(names::ROTATE_CW, "Restart hyprpaper");
        use_row.append(&use_lock);
        use_row.append(&use_login);
        let use_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        use_spacer.set_hexpand(true);
        use_row.append(&use_spacer);
        use_row.append(&restart);

        let words = gtk::Box::new(gtk::Orientation::Vertical, 4);
        words.add_css_class("wall-words");
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        words.append(&name);
        words.append(&meta);
        words.append(&applied);
        words.append(&use_row);

        let hero_row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        hero_row.add_css_class("wall-hero");
        hero_row.append(&hero);
        hero_row.append(&words);

        // ---- displays ------------------------------------------------------
        let (displays, displays_head) = view::tile_with_head("displays", names::MONITOR);
        let display_hint = gtk::Label::new(Some("the next tap is for"));
        display_hint.add_css_class("wall-hint");
        display_hint.set_xalign(1.0);
        display_hint.set_hexpand(true);
        display_hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
        displays_head.append(&display_hint);
        // Two ways to relate one screen to the others: copy its picture to all of
        // them, or drop its own so it follows the fallback again. Both are marks
        // rather than chips, because neither is the thing this page is for - they
        // are the corrections you reach for after the picture is right.
        let mirror = view::icon_button(names::LINK, "Give every screen this picture");
        let unfollow = view::icon_button(names::UNLINK, "Let this screen follow the others again");
        displays_head.append(&mirror);
        displays_head.append(&unfollow);

        let display_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        display_row.add_css_class("wall-row");
        let fit_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        fit_row.add_css_class("wall-row");
        displays.append(&display_row);
        displays.append(&fit_row);

        // ---- the library ---------------------------------------------------
        let (library, library_head) = view::tile_with_head("library", names::GRID);
        let grid_head = gtk::Label::new(None);
        grid_head.add_css_class("wall-hint");
        grid_head.set_xalign(1.0);
        grid_head.set_hexpand(true);
        grid_head.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let add_folder = view::icon_button(names::PLUS, "Add a folder to the library");
        let shuffle = view::icon_button(names::SHUFFLE, "Put a random picture on the screen");
        library_head.append(&grid_head);
        library_head.append(&add_folder);
        library_head.append(&shuffle);

        // The filter. A library of sixty pictures is a list to search rather than
        // a grid to scan, and the name is what a person remembers ("the forest
        // one"). The page takes the keyboard while it is up (see `main`), so this
        // field is typed into like the clipboard tray's.
        let search = gtk::SearchEntry::new();
        search.add_css_class("wall-search");
        search.set_placeholder_text(Some("Filter the library…"));
        search.set_hexpand(true);

        let grid = gtk::Grid::new();
        grid.add_css_class("wall-grid");
        grid.set_row_spacing(THUMB_GAP as u32);
        grid.set_column_spacing(THUMB_GAP as u32);
        grid.set_halign(gtk::Align::Start);
        library.append(&search);
        library.append(&grid);

        // ---- the slideshow, and hyprpaper's own knobs ------------------------
        // One tile, because they are one question: everything the daemon reads
        // once, at start-up - the pace and order of a slideshow folder, the splash
        // it draws over a fresh wallpaper, and the `ipc` socket this page talks
        // to. They were rows on the settings page; they belong beside the picture
        // they are about, and the note says when a change needs the restart.
        let (daemon, daemon_head) = view::tile_with_head("hyprpaper", names::SETTINGS);
        let daemon_hint = gtk::Label::new(Some("read at start-up"));
        daemon_hint.add_css_class("wall-hint");
        daemon_hint.set_xalign(1.0);
        daemon_hint.set_hexpand(true);
        daemon_hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
        daemon_head.append(&daemon_hint);

        let slide = gtk::Label::new(None);
        slide.add_css_class("chip");
        let shorter = view::icon_button(names::CHEVRON_LEFT, "Five seconds shorter");
        let longer = view::icon_button(names::CHEVRON_RIGHT, "Five seconds longer");
        let order = view::chip_button(names::SHUFFLE, "In order", || {});
        order.set_tooltip_text(Some("Walk the folder in file order, or at random"));
        let recursive = view::chip_button(names::FOLDER, "One folder", || {});
        recursive.set_tooltip_text(Some("Include the pictures in subfolders"));

        let slide_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        slide_row.add_css_class("wall-row");
        let every = gtk::Label::new(Some("every"));
        every.add_css_class("wall-hint");
        slide_row.append(&every);
        slide_row.append(&shorter);
        slide_row.append(&slide);
        slide_row.append(&longer);
        let slide_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        slide_spacer.set_hexpand(true);
        slide_row.append(&slide_spacer);
        slide_row.append(&order);
        slide_row.append(&recursive);
        daemon.append(&slide_row);

        // The folders the library is made of. A click makes that folder the
        // slideshow; the mark beside it leaves the library.
        let folders = gtk::Box::new(gtk::Orientation::Vertical, 3);
        folders.add_css_class("wall-folders");
        daemon.append(&folders);

        let splash = view::chip_button(names::PRESENTATION, "splash", || {});
        splash.set_tooltip_text(Some(
            "Draw Hyprland's splash over a freshly loaded wallpaper",
        ));
        let ipc = view::chip_button(names::LINK, "ipc", || {});
        ipc.set_tooltip_text(Some(
            "Let `hyprctl hyprpaper` reach the daemon - how a picture is applied",
        ));
        let offset = gtk::Label::new(None);
        offset.add_css_class("chip");
        let offset_down = view::icon_button(names::CHEVRON_LEFT, "Ten pixels lower");
        let offset_up = view::icon_button(names::CHEVRON_RIGHT, "Ten pixels higher");
        let opacity = gtk::Label::new(None);
        opacity.add_css_class("chip");
        let opacity_down = view::icon_button(names::CHEVRON_LEFT, "Less opaque");
        let opacity_up = view::icon_button(names::CHEVRON_RIGHT, "More opaque");

        let daemon_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        daemon_row.add_css_class("wall-row");
        daemon_row.append(&splash);
        daemon_row.append(&ipc);
        let daemon_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        daemon_spacer.set_hexpand(true);
        daemon_row.append(&daemon_spacer);
        let offset_word = gtk::Label::new(Some("offset"));
        offset_word.add_css_class("wall-hint");
        daemon_row.append(&offset_word);
        daemon_row.append(&offset_down);
        daemon_row.append(&offset);
        daemon_row.append(&offset_up);
        let opacity_word = gtk::Label::new(Some("opacity"));
        opacity_word.add_css_class("wall-hint");
        daemon_row.append(&opacity_word);
        daemon_row.append(&opacity_down);
        daemon_row.append(&opacity);
        daemon_row.append(&opacity_up);
        daemon.append(&daemon_row);

        // ---- the note ------------------------------------------------------
        let note = gtk::Label::new(None);
        note.add_css_class("wall-note");
        note.set_xalign(0.0);
        note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&note, inner);

        // Everything under the heading, in one scroller: this is the tallest page
        // of the island, and the card has to fit the *smallest* screen it can open
        // on (the laptop's panel is 912px of logical height, the bar takes 52 of
        // them). A page that outgrew the screen would be clipped by the
        // compositor - a layer surface cannot be taller than its output - so it
        // scrolls instead, with the heading and the note kept out of the scroll.
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.add_css_class("wall-body");
        body.append(&hero_row);
        body.append(&displays);
        body.append(&library);
        body.append(&daemon);

        let page_scroll = gtk::ScrolledWindow::new();
        page_scroll.add_css_class("wall-page-scroll");
        page_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        page_scroll.set_propagate_natural_width(false);
        page_scroll.set_propagate_natural_height(true);
        page_scroll.set_max_content_height(page_budget(smallest_screen()));
        page_scroll.set_child(Some(&body));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("page");
        root.add_css_class("wall-page");
        root.set_size_request(width, -1);
        root.append(&head);
        root.append(&page_scroll);
        root.append(&note);

        let page = Rc::new(WallpaperPage {
            root,
            state,
            note,
            hero,
            hero_area,
            hero_image,
            hero_path: RefCell::new(String::new()),
            hero_dims: RefCell::new(None),
            name,
            meta,
            applied,
            selected: RefCell::new(String::new()),
            display_row,
            fit_row,
            mirror,
            unfollow,
            grid,
            grid_head,
            search,
            filter: RefCell::new(String::new()),
            folders,
            pictures: RefCell::new(Vec::new()),
            slide,
            order,
            recursive,
            splash,
            ipc,
            offset,
            opacity,
            generation: Cell::new(0),
            pending: RefCell::new(Vec::new()),
            width,
            preview_width,
            page_scroll,
        });

        // ---- the buttons that are built once -------------------------------
        // Everything that is *rebuilt* - the display chips, the thumbnails, the
        // folder rows - wires itself where it is built, because it is a
        // different button every time.
        {
            let me = Rc::clone(&page);
            use_lock.connect_clicked(move |_| me.use_for(Face::Lock));
        }
        {
            let me = Rc::clone(&page);
            use_login.connect_clicked(move |_| me.use_for(Face::Login));
        }
        {
            let me = Rc::clone(&page);
            restart.connect_clicked(move |_| me.restart());
        }
        {
            let me = Rc::clone(&page);
            refresh.connect_clicked(move |_| me.reload());
        }
        {
            let me = Rc::clone(&page);
            add_folder.connect_clicked(move |_| me.pick_folder());
        }
        {
            let me = Rc::clone(&page);
            shuffle.connect_clicked(move |_| {
                if let Err(error) = me.shuffle() {
                    me.say(&error, true);
                }
            });
        }
        for (button, delta) in [(&shorter, -SLIDE_STEP), (&longer, SLIDE_STEP)] {
            let me = Rc::clone(&page);
            button.connect_clicked(move |_| me.step_number("timeout", 30, delta, 5, 86_400));
        }
        {
            let me = Rc::clone(&page);
            page.order
                .connect_clicked(move |_| me.toggle_flag("order", "random", None));
        }
        {
            let me = Rc::clone(&page);
            page.recursive
                .connect_clicked(move |_| me.toggle_flag("recursive", "true", None));
        }
        {
            let me = Rc::clone(&page);
            page.splash
                .connect_clicked(move |_| me.toggle_flag("splash", "true", None));
        }
        {
            let me = Rc::clone(&page);
            // `ipc` defaults to *on*, so its off state has to be written: an
            // absent key would mean "on" again.
            page.ipc
                .connect_clicked(move |_| me.toggle_flag("ipc", "on", Some("off")));
        }
        for (button, delta) in [(&offset_down, -10), (&offset_up, 10)] {
            let me = Rc::clone(&page);
            button.connect_clicked(move |_| me.step_number("splash_offset", 20, delta, 0, 500));
        }
        for (button, delta) in [(&opacity_down, -5), (&opacity_up, 5)] {
            let me = Rc::clone(&page);
            button.connect_clicked(move |_| me.step_fraction("splash_opacity", 0.80, delta));
        }
        {
            let me = Rc::clone(&page);
            page.mirror.connect_clicked(move |_| {
                if let Err(error) = me.copy_to_all() {
                    me.say(&error, true);
                }
            });
        }
        {
            let me = Rc::clone(&page);
            page.unfollow.connect_clicked(move |_| {
                if let Err(error) = me.follow_fallback() {
                    me.say(&error, true);
                }
            });
        }
        {
            // The filter rebuilds the grid, never the entry that is emitting, so
            // this one needs no deferral (the clipboard tray's does the same).
            let me = Rc::clone(&page);
            page.search.connect_search_changed(move |entry| {
                *me.filter.borrow_mut() = entry.text().to_string();
                let cfg = Config::load(wallpaper::FILE);
                me.render_grid(&cfg, &me.selected.borrow());
            });
        }

        page.reload();
        page
    }

    // -- reading -----------------------------------------------------------

    /// Read the file and the folders again, then repaint everything.
    pub fn reload(self: &Rc<Self>) {
        let cfg = Config::load(wallpaper::FILE);
        *self.pictures.borrow_mut() = wallpaper::pictures(&cfg);
        self.render_grid(&cfg, &self.selected.borrow());
        self.repaint();
    }

    /// The island's `show_wallpaper` entry: the same reload, named for what it
    /// is doing at that moment (a picture may have landed while the panel was
    /// down).
    pub fn reload_on_show(self: &Rc<Self>) {
        self.reload();
    }

    /// Paint the readings. Split from [`reload`] because a *selection* change
    /// repaints the same picture on another output without re-walking the
    /// folders.
    fn repaint(self: &Rc<Self>) {
        let cfg = Config::load(wallpaper::FILE);
        self.render_state();
        let selected = self.selected.borrow().clone();
        self.render_displays(&cfg);
        self.render_fit(&cfg, &selected);
        self.render_hero(&cfg, &selected);
        self.render_slideshow(&cfg);
        self.render_daemon(&cfg);
        self.render_folders(&cfg, &selected);
    }

    fn render_state(&self) {
        let (word, quiet) = if wallpaper::running() {
            ("hyprpaper running", false)
        } else if wallpaper::installed() {
            ("hyprpaper stopped", true)
        } else {
            ("hyprpaper missing", true)
        };
        self.state.set_text(word);
        view::set_class(&self.state, "dim", quiet);
        view::set_class(&self.state, "accent", !quiet);
    }

    /// The chips that choose which output the next tap is for. Rebuilt rather
    /// than repainted: the list of outputs is the compositor's, and a screen
    /// plugged in mid-session is exactly the case this page exists for.
    fn render_displays(self: &Rc<Self>, cfg: &Config) {
        while let Some(child) = self.display_row.first_child() {
            self.display_row.remove(&child);
        }
        let selected = self.selected.borrow().clone();
        let mut choices: Vec<(String, String)> = vec![(String::new(), "All screens".to_string())];
        for monitor in monitors::all() {
            if let Some(connector) = monitor.connector() {
                let name = connector.to_string();
                choices.push((name.clone(), name));
            }
        }
        // A selection that is no longer plugged in stays in the row: it is still
        // a picture in the file, and dropping it from the row would hide a key
        // nobody could then see.
        for assignment in wallpaper::assignments(cfg) {
            if !choices
                .iter()
                .any(|(value, _)| *value == assignment.monitor)
            {
                choices.push((assignment.monitor.clone(), assignment.monitor.clone()));
            }
        }

        for (value, label) in choices {
            let current = value == selected;
            let monitor = value.clone();
            let me = Rc::clone(self);
            let button = view::chip_button(names::MONITOR, &label, move || {
                me.select(monitor.clone());
            });
            view::set_class(&button, "current", current);
            // What this screen is showing, in the tooltip: the chip selects the
            // target, so the row doubles as a reading of every output.
            let picture = wallpaper::effective(cfg, &value).map(|assignment| {
                if value.is_empty() || assignment.monitor.is_empty() {
                    format!("{} (the fallback)", short_name(&assignment.path))
                } else {
                    short_name(&assignment.path)
                }
            });
            button.set_tooltip_text(Some(&match picture {
                Some(picture) => format!("{label}: {picture}"),
                None => format!("{label}: nothing chosen"),
            }));
            self.display_row.append(&button);
        }

        // The two corrections are only meaningful for *one* screen: there is
        // nothing to copy from "all of them", and nothing to un-pin either.
        self.mirror
            .set_sensitive(!selected.is_empty() && wallpaper::effective(cfg, &selected).is_some());
        self.unfollow.set_sensitive(
            !selected.is_empty()
                && wallpaper::assignments(cfg)
                    .iter()
                    .any(|assignment| assignment.monitor == selected),
        );
    }

    /// The fit modes, for the picture the selection is showing.
    fn render_fit(self: &Rc<Self>, cfg: &Config, selected: &str) {
        while let Some(child) = self.fit_row.first_child() {
            self.fit_row.remove(&child);
        }
        let word = gtk::Label::new(Some("fit"));
        word.add_css_class("wall-hint");
        self.fit_row.append(&word);

        let effective = wallpaper::effective(cfg, selected);
        let current = effective
            .as_ref()
            .map(|assignment| assignment.fit_mode.clone())
            .unwrap_or_else(|| wallpaper::DEFAULT_FIT_MODE.to_string());
        for fit in wallpaper::FIT_MODES {
            let chosen = *fit == current.as_str();
            let mode = fit.to_string();
            let me = Rc::clone(self);
            let button = view::chip_button(names::DISPLAY, fit, move || {
                if let Err(error) = me.set_fit(&mode) {
                    me.say(&error, true);
                }
            });
            view::set_class(&button, "current", chosen);
            button.set_tooltip_text(Some(&format!("How the picture fills the screen: {fit}")));
            self.fit_row.append(&button);
        }
    }

    /// The hero: the picture in force for the selection, what it is, and where it
    /// is showing.
    fn render_hero(self: &Rc<Self>, cfg: &Config, selected: &str) {
        let Some(assignment) = wallpaper::effective(cfg, selected) else {
            self.hero.set_visible_child_name("empty");
            self.name.set_text("No wallpaper yet");
            self.meta
                .set_text("Pick a picture below, or add a folder of them.");
            self.applied.set_text("");
            return;
        };
        let picture = Path::new(&assignment.path);
        self.name.set_text(&short_name(&assignment.path));

        // A slideshow is shown by its first picture, captioned as what it is: the
        // hero must not imply the screen will look like that for long. The decode
        // is skipped while the same picture is already painted - a repaint follows
        // every chip, and a 4K decode per chip would make the page feel heavy.
        let file = wallpaper::first_picture(&assignment.path);
        let key = file
            .as_ref()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_default();
        let painted = self.hero_path.borrow().clone();
        if key.is_empty() || key != painted {
            let decoded = file
                .as_ref()
                .and_then(|file| thumbnail(file, self.preview_width, PREVIEW_HEIGHT));
            *self.hero_image.borrow_mut() = decoded.as_ref().map(|(surface, _)| surface.clone());
            *self.hero_dims.borrow_mut() = decoded.map(|(_, dims)| dims);
            *self.hero_path.borrow_mut() = key.clone();
            self.hero_area.queue_draw();
        }

        if self.hero_image.borrow().is_some() {
            self.hero.set_visible_child_name("picture");
            let dims = *self.hero_dims.borrow();
            // One picture gets its size ("this is the 4K one"); a folder gets the
            // count, because its first picture is only that - the first.
            match dims {
                Some((width, height)) if !picture.is_dir() => {
                    self.meta.set_text(&format!(
                        "{width} × {height} · {}",
                        pretty(picture.parent().unwrap_or(picture)),
                    ));
                }
                _ => self.meta.set_text(&format!(
                    "slideshow · {} pictures · {}",
                    wallpaper::picture_count(&assignment.path),
                    pretty(picture),
                )),
            }
        } else {
            // A path that names nothing (a picture that was moved) is worth
            // saying out loud - a silent empty hero is the one state that
            // makes this page look broken.
            self.hero.set_visible_child_name("empty");
            self.meta
                .set_text(&format!("nothing to draw at {}", pretty(picture)));
        }

        let where_ = if selected.is_empty() || assignment.monitor.is_empty() {
            "on every screen".to_string()
        } else {
            format!("on {}", assignment.monitor)
        };
        self.applied
            .set_text(&format!("{where_} · {}", assignment.fit_mode));
    }

    /// The slide-time reading and the two switches.
    fn render_slideshow(&self, cfg: &Config) {
        let timeout = cfg.i32("timeout", 30).max(1);
        self.slide.set_text(&format!("{timeout}s"));
        let random = cfg.get("order").map(str::trim) == Some("random");
        self.order.set_tooltip_text(Some(if random {
            "Walking the folder at random"
        } else {
            "Walking the folder in file order"
        }));
        view::set_chip_icon(
            &self.order,
            if random { names::SHUFFLE } else { names::LIST },
        );
        view::label_of(&self.order).set_text(if random { "random" } else { "in order" });
        view::set_class(&self.order, "active", random);

        let recursive = cfg.bool("recursive", false);
        view::label_of(&self.recursive).set_text(if recursive {
            "subfolders"
        } else {
            "one folder"
        });
        view::set_class(&self.recursive, "active", recursive);
    }

    /// The knobs hyprpaper reads once, at start-up: the splash (with the offset it
    /// sits at and how opaque it is) and the `ipc` socket this page talks to.
    fn render_daemon(&self, cfg: &Config) {
        let splash = cfg.bool("splash", false);
        view::label_of(&self.splash).set_text(if splash { "splash on" } else { "splash off" });
        view::set_class(&self.splash, "active", splash);
        let ipc = cfg.get("ipc").map(str::trim) != Some("off");
        view::label_of(&self.ipc).set_text(if ipc { "ipc on" } else { "ipc off" });
        view::set_class(&self.ipc, "active", ipc);
        self.offset
            .set_text(&cfg.i32("splash_offset", 20).to_string());
        self.opacity
            .set_text(&format!("{:.2}", cfg.float("splash_opacity", 0.80)));
    }

    /// The folders the library is made of, each a slideshow button and a mark
    /// that takes it out of the library.
    fn render_folders(self: &Rc<Self>, cfg: &Config, selected: &str) {
        while let Some(child) = self.folders.first_child() {
            self.folders.remove(&child);
        }
        let showing = wallpaper::effective(cfg, selected).map(|assignment| assignment.path);
        for folder in wallpaper::library(cfg) {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.add_css_class("wall-folder-row");

            let label = folder_name(&folder);
            let path = folder.clone();
            let me = Rc::clone(self);
            let choose = view::chip_button(names::FOLDER, &label, move || {
                // A folder *is* a slideshow to hyprpaper: this is the one way the
                // page turns many pictures into the one path the config holds.
                if let Err(error) = me.apply(&path) {
                    me.say(&error, true);
                }
            });
            // The folder the selection is showing *is* a slideshow to hyprpaper:
            // say so on the chip, the way the grid marks the picture in force.
            view::set_class(
                &choose,
                "current",
                showing.as_deref() == Some(folder.as_str()),
            );
            choose.set_tooltip_text(Some(&format!("Draw {folder} as a slideshow")));

            let forget = view::icon_button(names::CLOSE, "Take this folder out of the library");
            {
                let me = Rc::clone(self);
                let folder = folder.clone();
                forget.connect_clicked(move |_| me.forget_folder(&folder));
            }

            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            spacer.set_hexpand(true);
            row.append(&choose);
            row.append(&spacer);
            row.append(&forget);
            self.folders.append(&row);
        }
    }

    /// The grid of thumbnails, one per picture in the library.
    fn render_grid(self: &Rc<Self>, cfg: &Config, selected: &str) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        // Everything queued for the old grid is dropped: its widgets are about to
        // be gone, and a 4K decode outlives a repaint.
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.pending.borrow_mut().clear();

        let pictures: Vec<PathBuf> = self.pictures.borrow().clone();
        let folders = wallpaper::library(cfg).len();
        // The filter is matched against the file's own name *and* its folder's,
        // so "bbox" finds a themed set.
        let needle = self.filter.borrow().trim().to_lowercase();
        let shown: Vec<PathBuf> = pictures
            .iter()
            .filter(|picture| {
                needle.is_empty() || {
                    let name = picture.to_string_lossy().to_lowercase();
                    name.contains(&needle)
                }
            })
            .cloned()
            .collect();
        self.grid_head.set_text(&if needle.is_empty() {
            format!(
                "{} picture{} · {folders} folder{}",
                pictures.len(),
                if pictures.len() == 1 { "" } else { "s" },
                if folders == 1 { "" } else { "s" },
            )
        } else {
            format!("{} of {} pictures", shown.len(), pictures.len())
        });

        if shown.is_empty() {
            let message = if pictures.is_empty() {
                "No pictures here - add a folder, or name one in wallpaper.conf's library."
            } else {
                "No picture matches that filter."
            };
            let empty = gtk::Label::new(Some(message));
            empty.add_css_class("wall-empty-line");
            empty.set_xalign(0.0);
            empty.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&empty, self.width - 2 * PAGE_PAD - 24);
            self.grid.attach(&empty, 0, 0, 1, 1);
            return;
        }

        let current = wallpaper::effective(cfg, selected).map(|assignment| assignment.path);
        let columns =
            (((self.width - 2 * PAGE_PAD - 20) + THUMB_GAP) / (THUMB_W + THUMB_GAP)).clamp(2, 8);
        for (index, picture) in shown.iter().take(TILE_MAX).enumerate() {
            let area = gtk::DrawingArea::new();
            area.add_css_class("wall-thumb");
            area.set_size_request(THUMB_W, THUMB_H);
            let image: Rc<RefCell<Option<cairo::ImageSurface>>> = Rc::new(RefCell::new(None));
            {
                let image = image.clone();
                area.set_draw_func(move |_, cr, width, height| {
                    // The tile's radius, drawn with the picture: a CSS
                    // border-radius rounds a background but does not clip a
                    // cairo paint, so the corners are cut here.
                    round_rect(cr, f64::from(width), f64::from(height), THUMB_RADIUS as f64);
                    cr.clip();
                    match image.borrow().as_ref() {
                        Some(surface) => {
                            cr.set_source_surface(surface, 0.0, 0.0).ok();
                            cr.paint().ok();
                        }
                        None => {
                            // The placeholder: the card's own surface, so a tile
                            // waiting for its decode looks like a picture on its
                            // way rather than one that failed.
                            let (r, g, b, _) = media::colour("card_top");
                            cr.set_source_rgba(r, g, b, 1.0);
                            cr.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
                            cr.fill().ok();
                        }
                    }
                });
            }

            let label = gtk::Label::new(Some(&short_name(&picture.to_string_lossy())));
            label.add_css_class("wall-thumb-name");
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&label, THUMB_W - 4);

            let inside = gtk::Box::new(gtk::Orientation::Vertical, 3);
            inside.append(&area);
            inside.append(&label);

            let path = picture.clone();
            let me = Rc::clone(self);
            let button = gtk::Button::new();
            button.add_css_class("wall-tile");
            button.set_child(Some(&inside));
            button.set_focus_on_click(false);
            button.set_can_focus(false);
            button.set_tooltip_text(Some(&picture.to_string_lossy()));
            button.connect_clicked(move |_| {
                if let Err(error) = me.apply(&path.to_string_lossy()) {
                    me.say(&error, true);
                }
            });
            view::set_class(
                &button,
                "current",
                current.as_deref() == Some(picture.to_string_lossy().as_ref()),
            );

            self.grid.attach(
                &button,
                index as i32 % columns,
                index as i32 / columns,
                1,
                1,
            );
            self.pending.borrow_mut().push(Job {
                path: picture.clone(),
                area,
                image,
                generation,
            });
        }
        self.pump();
    }

    /// Decode one thumbnail per turn of the loop.
    ///
    /// `gdk::Texture::from_filename` decodes at the picture's own size, and a
    /// wallpaper folder is full of 4K files; twelve in a row would park the main
    /// loop long enough to make the panel feel stuck. One per turn is fast enough
    /// to watch and slow enough to keep the pointer responsive.
    fn pump(self: &Rc<Self>) {
        let job = self.pending.borrow_mut().pop();
        let Some(job) = job else {
            return;
        };
        let me = Rc::clone(self);
        glib::timeout_add_local_once(Duration::from_millis(16), move || {
            if job.generation == me.generation.get() {
                match thumbnail(&job.path, THUMB_W, THUMB_H) {
                    Some((surface, _)) => {
                        *job.image.borrow_mut() = Some(surface);
                        job.area.queue_draw();
                    }
                    // A picture hyprpaper can draw and GDK cannot decode is worth
                    // a line: the tile stays a placeholder, and "why is that one
                    // blank" is otherwise unanswerable from the outside.
                    None => eprintln!(
                        "hypr-osd-island: cannot decode {} for a thumbnail",
                        job.path.display()
                    ),
                }
            }
            me.pump();
        });
    }

    // -- acting ------------------------------------------------------------

    /// Choose which output the next tap is for. Empty is every screen.
    fn select(self: &Rc<Self>, monitor: String) {
        *self.selected.borrow_mut() = monitor;
        self.later();
    }

    /// The same, for a verb: no repaint is needed when the call is followed by an
    /// apply (which repaints anyway), but a selection set on its own has to be
    /// visible.
    pub fn select_monitor(&self, monitor: &str) {
        *self.selected.borrow_mut() = monitor.to_string();
    }

    /// Put `path` (a picture or a folder of them) on the selected output.
    pub fn apply(self: &Rc<Self>, path: &str) -> Result<(), String> {
        // One spelling for the config, the IPC request and the grid: `~` spelled
        // out and absolute, because hyprpaper reads a path literally.
        let path = wallpaper::absolute(path);
        if path.is_empty() {
            return Err("no picture named".to_string());
        }
        let picture = Path::new(&path);
        if !picture.is_dir() && wallpaper::first_picture(&path).is_none() {
            return Err(format!("{} is not a picture", short_name(&path)));
        }
        let monitor = self.selected.borrow().clone();
        let file = Config::load(wallpaper::FILE).path;
        let key = if monitor.is_empty() {
            "path".to_string()
        } else {
            wallpaper::assignment_key(&monitor)
        };
        config::edit_value(&file, &key, Some(&path))
            .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
        // An output that has just been given a picture of its own takes the fit
        // mode it was being shown at, so the two rows cannot silently disagree
        // about how the new picture fills the screen.
        if !monitor.is_empty() {
            let cfg = Config::load(wallpaper::FILE);
            if cfg.get(&wallpaper::fit_key(&monitor)).is_none() {
                let fit = cfg
                    .get("fit_mode")
                    .map(str::trim)
                    .filter(|fit| !fit.is_empty())
                    .unwrap_or(wallpaper::DEFAULT_FIT_MODE)
                    .to_string();
                if let Err(error) =
                    config::edit_value(&file, &wallpaper::fit_key(&monitor), Some(&fit))
                {
                    eprintln!("hypr-osd-island: cannot write {}: {error}", file.display());
                }
            }
        }
        let outcome = self.flush();
        let target = if monitor.is_empty() {
            "every screen".to_string()
        } else {
            monitor
        };
        match &outcome {
            Ok(()) => self.say(&format!("{} → {target}", short_name(&path)), false),
            Err(error) => self.say(error, true),
        }
        self.later();
        outcome
    }

    /// Give every screen the picture the selection is showing, and drop the
    /// per-output overrides - the one click that turns "this one" into "all of
    /// them".
    pub fn copy_to_all(self: &Rc<Self>) -> Result<(), String> {
        let monitor = self.selected.borrow().clone();
        if monitor.is_empty() {
            return Err("choose a screen first - its picture is what gets copied".to_string());
        }
        let cfg = Config::load(wallpaper::FILE);
        let Some(picture) = wallpaper::effective(&cfg, &monitor) else {
            return Err(format!("{monitor} has no picture to copy"));
        };
        let file = cfg.path.clone();
        config::edit_value(&file, "path", Some(&picture.path))
            .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
        for assignment in wallpaper::assignments(&cfg) {
            for key in [
                wallpaper::assignment_key(&assignment.monitor),
                wallpaper::fit_key(&assignment.monitor),
            ] {
                if let Err(error) = config::edit_value(&file, &key, None) {
                    eprintln!("hypr-osd-island: cannot write {}: {error}", file.display());
                }
            }
        }
        *self.selected.borrow_mut() = String::new();
        let outcome = self.flush();
        match &outcome {
            Ok(()) => self.say(
                &format!("{} is on every screen now", short_name(&picture.path)),
                false,
            ),
            Err(error) => self.say(error, true),
        }
        self.later();
        outcome
    }

    /// Drop one screen's own picture, so it follows the fallback again.
    pub fn follow_fallback(self: &Rc<Self>) -> Result<(), String> {
        let monitor = self.selected.borrow().clone();
        if monitor.is_empty() {
            return Err("choose a screen to un-pin".to_string());
        }
        let file = Config::load(wallpaper::FILE).path;
        for key in [
            wallpaper::assignment_key(&monitor),
            wallpaper::fit_key(&monitor),
        ] {
            config::edit_value(&file, &key, None)
                .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
        }
        let outcome = self.flush();
        match &outcome {
            Ok(()) => self.say(&format!("{monitor} follows the others again"), false),
            Err(error) => self.say(error, true),
        }
        self.later();
        outcome
    }

    /// Empty the library's filter - what leaving the page does, so the next visit
    /// shows the whole library rather than last time's search.
    pub fn clear_filter(&self) {
        self.search.set_text("");
        self.filter.borrow_mut().clear();
    }

    /// Tell the page how tall the screen it is opening on is. `main` calls this
    /// when the page is entered: the card hangs under the bar and a layer surface
    /// cannot be taller than its output, so the body's cap is the screen's own
    /// height rather than a guess from the smallest one the machine has.
    pub fn set_screen_height(&self, height: i32) {
        self.page_scroll.set_max_content_height(page_budget(height));
    }

    /// Set the fit mode of the picture the selection is showing.
    pub fn set_fit(self: &Rc<Self>, fit: &str) -> Result<(), String> {
        if !wallpaper::FIT_MODES.contains(&fit) {
            return Err(format!(
                "no fit mode `{fit}` - try {}",
                wallpaper::FIT_MODES.join(", ")
            ));
        }
        let monitor = self.selected.borrow().clone();
        let cfg = Config::load(wallpaper::FILE);
        // What the row shows is what the chips edit: an output with no picture of
        // its own is showing the fallback, so this edits the fallback's fit.
        let own = !monitor.is_empty()
            && wallpaper::assignments(&cfg)
                .iter()
                .any(|assignment| assignment.monitor == monitor);
        let key = if own {
            wallpaper::fit_key(&monitor)
        } else {
            "fit_mode".to_string()
        };
        let file = cfg.path;
        config::edit_value(&file, &key, Some(fit))
            .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
        let outcome = self.flush();
        match &outcome {
            Ok(()) => self.say(&format!("filled `{fit}`"), false),
            Err(error) => self.say(error, true),
        }
        self.later();
        outcome
    }

    /// Put a random picture from the library on the selected output - the shuffle
    /// mark, and the `wallpaper-next` verb.
    pub fn shuffle(self: &Rc<Self>) -> Result<String, String> {
        let pictures = self.pictures.borrow().clone();
        if pictures.is_empty() {
            let message = "the library is empty - add a folder first".to_string();
            self.say(&message, true);
            return Err(message);
        }
        let tick = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos() as usize)
            .unwrap_or(0);
        let choice = &pictures[tick % pictures.len()];
        let text = choice.to_string_lossy().into_owned();
        self.apply(&text)?;
        Ok(format!("{} → the screen", short_name(&text)))
    }

    /// Move a whole-number knob by `delta`, clamped, and repaint what reads it.
    ///
    /// hyprpaper reads `timeout`, `splash_offset` and the rest once, with its
    /// config, so the file is written but the daemon has to be restarted to pick
    /// it up - which the note says, because a knob that silently does nothing for
    /// the rest of the session is worse than one that says why.
    fn step_number(
        self: &Rc<Self>,
        key: &'static str,
        default: i32,
        delta: i32,
        min: i32,
        max: i32,
    ) {
        let cfg = Config::load(wallpaper::FILE);
        let current = cfg.i32(key, default);
        let next = (current + delta).clamp(min, max);
        match config::edit_value(&cfg.path, key, Some(&next.to_string())) {
            Ok(()) => {
                self.say(
                    &format!("{key} is {next} now - Restart hyprpaper to use it"),
                    false,
                );
                self.reload();
            }
            Err(error) => self.say(
                &format!("cannot write {}: {error}", cfg.path.display()),
                true,
            ),
        }
    }

    /// Move a fraction knob (the splash's opacity) by `delta` hundredths.
    fn step_fraction(self: &Rc<Self>, key: &'static str, default: f64, delta: i32) {
        let cfg = Config::load(wallpaper::FILE);
        let current = cfg.float(key, default);
        let next = (current + f64::from(delta) / 100.0).clamp(0.0, 1.0);
        match config::edit_value(&cfg.path, key, Some(&format!("{next:.2}"))) {
            Ok(()) => {
                self.say(
                    &format!("{key} is {next:.2} now - Restart hyprpaper to use it"),
                    false,
                );
                self.reload();
            }
            Err(error) => self.say(
                &format!("cannot write {}: {error}", cfg.path.display()),
                true,
            ),
        }
    }

    /// Flip a two-state key: `order` between `random` and unset, `recursive`
    /// between `true` and false, `splash` likewise, and `ipc` between `on` and
    /// `off` - which is the one that has to write its off state, because an
    /// absent `ipc` means *on* (see [`hypr_osd_core::wallpaper`]'s defaults).
    /// Unset is "the built-in default", which is why everything else removes the
    /// line rather than writing the other value down.
    fn toggle_flag(
        self: &Rc<Self>,
        key: &'static str,
        on: &'static str,
        off: Option<&'static str>,
    ) {
        let cfg = Config::load(wallpaper::FILE);
        let current = match key {
            // `order` is a word, not a switch: `random` or nothing at all.
            "order" => cfg.get(key).map(str::trim) == Some(on),
            // `ipc` is on unless the file says `off`; the rest are on only when
            // the file says so.
            "ipc" => cfg.get(key).map(str::trim) != Some("off"),
            _ => cfg.bool(key, false),
        };
        let value = if current { off } else { Some(on) };
        match config::edit_value(&cfg.path, key, value) {
            Ok(()) => {
                self.say(
                    &format!(
                        "{key} is {} now - Restart hyprpaper to use it",
                        if current { off.unwrap_or("off") } else { on }
                    ),
                    false,
                );
                self.reload();
            }
            Err(error) => self.say(
                &format!("cannot write {}: {error}", cfg.path.display()),
                true,
            ),
        }
    }

    /// Add a folder to the library, picked with GTK's folder chooser.
    ///
    /// The dialog is a normal window (through the portal) and this card is a layer
    /// surface on the overlay layer, so nothing hides it - but it is opened without
    /// a parent, which is what a layer surface has to do. The library is written
    /// as the list that is in force plus the new folder, so the defaults a machine
    /// had by implication become explicit the moment somebody edits them.
    fn pick_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Add a wallpaper folder");
        let me = Rc::clone(self);
        dialog.select_folder(
            None::<&gtk::Window>,
            None::<&gtk::gio::Cancellable>,
            move |result| {
                let Ok(folder) = result else {
                    return;
                };
                let Some(path) = folder.path() else {
                    return;
                };
                let text = path.to_string_lossy().into_owned();
                me.add_folder(&text);
            },
        );
    }

    fn add_folder(self: &Rc<Self>, folder: &str) {
        let cfg = Config::load(wallpaper::FILE);
        let mut folders = wallpaper::library(&cfg);
        if folders.iter().any(|existing| existing == folder) {
            self.say("that folder is already in the library", true);
            return;
        }
        folders.push(folder.to_string());
        match config::edit_value(&cfg.path, "library", Some(&folders.join(":"))) {
            Ok(()) => {
                self.reload();
                self.say(&format!("{folder} is in the library now"), false);
            }
            Err(error) => self.say(
                &format!("cannot write {}: {error}", cfg.path.display()),
                true,
            ),
        }
    }

    /// Take a folder out of the library. A picture already on the screen is left
    /// alone - the library is where pictures are *found*, not where the one in
    /// force has to live.
    fn forget_folder(self: &Rc<Self>, folder: &str) {
        let cfg = Config::load(wallpaper::FILE);
        let folders: Vec<String> = wallpaper::library(&cfg)
            .into_iter()
            .filter(|existing| existing != folder)
            .collect();
        let value = if folders.is_empty() {
            None
        } else {
            Some(folders.join(":"))
        };
        match config::edit_value(&cfg.path, "library", value.as_deref()) {
            Ok(()) => {
                self.reload();
                self.say(&format!("{folder} is no longer browsed"), false);
            }
            Err(error) => self.say(
                &format!("cannot write {}: {error}", cfg.path.display()),
                true,
            ),
        }
    }

    /// Hand the picture in force to the lock screen or the login screen.
    ///
    /// Both draw a *still*: a slideshow folder is shared as its first picture,
    /// because a path neither program can read is worse than one picture of the
    /// many. The island's own page is the only place this is offered now - the
    /// settings window keeps the *undo* (its Lock screen page can hand the
    /// wallpaper back to hyprpaper).
    fn use_for(self: &Rc<Self>, face: Face) {
        let cfg = Config::load(wallpaper::FILE);
        let Some(assignment) = wallpaper::effective(&cfg, &self.selected.borrow()) else {
            self.say("no picture to share - choose one first", true);
            return;
        };
        let Some(still) = wallpaper::first_picture(&assignment.path) else {
            self.say(&format!("{} is not a picture", assignment.path), true);
            return;
        };
        let still = still.to_string_lossy().into_owned();
        match face {
            Face::Lock => {
                let path = Config::load(lock::FILE).path;
                if let Err(error) = config::edit_value(&path, "wallpaper", Some(&still)) {
                    self.say(&format!("cannot write {}: {error}", path.display()), true);
                    return;
                }
                match lock::write() {
                    Ok(file) => self.say(
                        &format!(
                            "{} is now behind the lock screen ({})",
                            short_name(&still),
                            file.display()
                        ),
                        false,
                    ),
                    Err(error) => self.say(&error, true),
                }
            }
            Face::Login => {
                let path = Config::load(login::FILE).path;
                if let Err(error) = config::edit_value(&path, "background", Some(&still)) {
                    self.say(&format!("cannot write {}: {error}", path.display()), true);
                    return;
                }
                match login::write() {
                    Ok((file, note)) => {
                        // The rendering is a `magick` child: launched, never
                        // waited for - a 4K blur outlives the click.
                        if let Some((program, args)) =
                            login::render_command(&Config::load(login::FILE))
                        {
                            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                            hardware::launch(&program, &refs);
                        }
                        self.say(&format!("{} - {note}", file.display()), false);
                    }
                    Err(error) => self.say(&error, true),
                }
            }
        }
    }

    /// Stop hyprpaper and start it again, which is what the splash and `ipc`
    /// knobs (and `timeout`/`order`/`recursive`) need to be read at all.
    fn restart(self: &Rc<Self>) {
        // `-x` matches the exact name; the sleep lets the name and the output
        // device go before the replacement asks for them (a second hyprpaper
        // started while the first still runs is a second daemon, not a
        // replacement).
        hardware::launch(
            "sh",
            &[
                "-c",
                "pkill -x hyprpaper >/dev/null 2>&1; sleep 0.3; \
                 setsid hyprpaper >/dev/null 2>&1 &",
            ],
        );
        self.say("restarting hyprpaper", false);
    }

    /// Write hyprpaper's config and hand every picture of it to the daemon. The
    /// write makes the file right for the next start; the IPC makes the screen
    /// right now.
    fn flush(&self) -> Result<(), String> {
        wallpaper::write()?;
        if !wallpaper::running() {
            return Err(
                "wrote the config, but hyprpaper is not running - Restart starts it".to_string(),
            );
        }
        let mut missed = 0;
        for argument in wallpaper::ipc_arguments(&Config::load(wallpaper::FILE)) {
            if !hardware::run("hyprctl", &["hyprpaper", "wallpaper", &argument]) {
                missed += 1;
            }
        }
        if missed > 0 {
            return Err(format!(
                "{missed} hyprpaper request{} unanswered",
                if missed == 1 { " went" } else { "s went" }
            ));
        }
        Ok(())
    }

    /// Put the note line up, in the error colour when something did not stick.
    fn say(&self, text: &str, error: bool) {
        self.note.set_text(text);
        view::set_class(&self.note, "error", error);
    }

    /// Repaint one turn of the loop later: every caller is a click handler whose
    /// own button is about to be rebuilt, and a `GtkButton` destroyed inside its
    /// `clicked` handler is a crash waiting for the second click.
    fn later(self: &Rc<Self>) {
        let me = Rc::clone(self);
        glib::timeout_add_local_once(Duration::ZERO, move || me.reload());
    }

    /// What `wallpapers` prints, and what a verb answers with after a change.
    pub fn status(&self) -> String {
        let cfg = Config::load(wallpaper::FILE);
        let daemon = if wallpaper::running() {
            "running"
        } else if wallpaper::installed() {
            "installed, not running"
        } else {
            "not installed"
        };
        let fallback = wallpaper::effective(&cfg, "");
        let mut lines = vec![
            format!("daemon     {daemon}"),
            match &fallback {
                Some(assignment) => {
                    format!("fallback   {} ({})", assignment.path, assignment.fit_mode)
                }
                None => "fallback   nothing chosen".to_string(),
            },
        ];
        let own = wallpaper::assignments(&cfg);
        if own.is_empty() {
            lines.push("outputs    every screen follows the fallback".to_string());
        } else {
            for assignment in &own {
                lines.push(format!(
                    "{:<10} {} ({})",
                    assignment.monitor, assignment.path, assignment.fit_mode
                ));
            }
        }
        let folders = wallpaper::library(&cfg);
        lines.push(format!(
            "library    {} folder{} · {} picture{}",
            folders.len(),
            if folders.len() == 1 { "" } else { "s" },
            wallpaper::pictures(&cfg).len(),
            if wallpaper::pictures(&cfg).len() == 1 {
                ""
            } else {
                "s"
            },
        ));
        for folder in &folders {
            lines.push(format!("           {folder}"));
        }
        lines.push(format!(
            "slideshow  every {}s · {} · {}",
            cfg.i32("timeout", 30),
            if cfg.get("order").map(str::trim) == Some("random") {
                "random"
            } else {
                "in order"
            },
            if cfg.bool("recursive", false) {
                "subfolders"
            } else {
                "one folder"
            },
        ));
        lines.join("\n")
    }
}

/// Which of the desktop's other two faces a picture is being handed to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Lock,
    Login,
}

/// A path's last part, for a label.
fn short_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_string()
}

/// A folder's last part, as the folder chip says it.
fn folder_name(path: &str) -> String {
    short_name(path.trim_end_matches('/'))
}

/// How tall the page's scrolling body may get on a screen of `screen_height`.
///
/// The card hangs under the bar, and a layer surface can never be taller than the
/// screen it is on. What is left after the bar and the card's own chrome (the
/// handle, the header, the footer row, the padding and the shadow margin -
/// measured at about 200px, and the bar and its gap at about 60) is the page's
/// budget; the body scrolls above it, so a library of sixty pictures is reachable
/// without the card growing past the panel.
fn page_budget(screen_height: i32) -> i32 {
    const CARD_FURNITURE: i32 = 280;
    (screen_height - CARD_FURNITURE).max(360)
}

/// The smallest screen this machine has - the budget a page gets before it knows
/// which output it opened on.
fn smallest_screen() -> i32 {
    monitors::all()
        .into_iter()
        .map(|monitor| monitor.geometry().height())
        .min()
        .unwrap_or(1000)
}

/// A path with `$HOME` written as `~` - what a person calls their own folder.
fn pretty(path: &Path) -> String {
    let text = path.to_string_lossy();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => match text.strip_prefix(&home) {
            Some(rest) => format!("~{rest}"),
            None => text.into_owned(),
        },
        _ => text.into_owned(),
    }
}

/// A texture as a cairo surface, in cairo's own `ARgb32` layout.
///
/// **The format has to be asked for.** `gdk::Texture::download` fills the buffer
/// in the *texture's* format, and a JPEG that GTK's loader decoded is
/// `r8g8b8` - three bytes a pixel, which a cairo `ARgb32` surface reads as
/// garbage (a whole picture came out black that way: measured, not guessed). A
/// [`gdk::TextureDownloader`] set to `B8g8r8a8Premultiplied` - cairo's own byte
/// order on a little-endian machine - makes the conversion GDK's job, and what
/// comes back is exactly cairo's layout - one 32-bit word per pixel, alpha in
/// the top byte.
fn full_surface(texture: &gdk::Texture) -> Option<cairo::ImageSurface> {
    let width = texture.width();
    let height = texture.height();
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::B8g8r8a8Premultiplied);
    let (bytes, stride) = downloader.download_bytes();
    let stride = stride.max(1);
    let source = bytes.as_ref();

    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    let row = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        // Row by row: GDK's stride and cairo's need not agree even after the
        // conversion, and a short buffer must not read past its end.
        let rows = (height as usize)
            .min(source.len() / stride)
            .min(data.len() / row);
        for y in 0..rows {
            let from = y * stride;
            data[y * row..y * row + row].copy_from_slice(&source[from..from + row]);
        }
    }
    surface.mark_dirty();
    Some(surface)
}

/// A rounded rectangle as a cairo path - four arcs and the lines between them.
/// Used as a clip, so the picture's own corners are cut rather than painted
/// over.
fn round_rect(cr: &cairo::Context, width: f64, height: f64, radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(width - radius, radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(width - radius, height - radius, radius, 0.0, FRAC_PI_2);
    cr.arc(radius, height - radius, radius, FRAC_PI_2, PI);
    cr.arc(radius, radius, radius, PI, 1.5 * PI);
    cr.close_path();
}

/// A thumbnail: the picture scaled to *cover* a `width` × `height` tile, and the
/// size the picture really is (for the hero's caption).
///
/// The texture is dropped the moment the small surface exists - a wallpaper
/// folder's files are large, and keeping one 4K frame per tile is how a picker
/// turns into a memory leak with a scrollbar.
fn thumbnail(path: &Path, width: i32, height: i32) -> Option<(cairo::ImageSurface, (i32, i32))> {
    let texture = gdk::Texture::from_filename(path).ok()?;
    let dims = (texture.width(), texture.height());
    let full = full_surface(&texture)?;
    drop(texture);
    let full_width = f64::from(full.width());
    let full_height = f64::from(full.height());
    if full_width <= 0.0 || full_height <= 0.0 {
        return None;
    }

    let scaled = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    // Cover: the picture is scaled until both sides are filled, and the overflow
    // is cropped - which is what the hero does too, so the thumbnail and the
    // picture agree about what the wallpaper looks like.
    let scale = (f64::from(width) / full_width).max(f64::from(height) / full_height);
    {
        let cr = cairo::Context::new(&scaled).ok()?;
        // The rounded corners the tile's CSS asks for: a cairo paint ignores a
        // border-radius, so the shape is cut into the picture itself. Nothing
        // outside it is left unpainted - the surface starts transparent.
        round_rect(
            &cr,
            f64::from(width),
            f64::from(height),
            f64::from(THUMB_RADIUS),
        );
        cr.clip();
        // The context is scaled *before* the source is placed, so the offsets are
        // in the picture's own units - the tile's size divided by the scale is
        // what fits on it. (Leaving this out painted the picture at 1:1 and the
        // tile showed its top-left corner: measured, not guessed.)
        cr.scale(scale, scale);
        cr.set_source_surface(
            &full,
            (f64::from(width) / scale - full_width) / 2.0,
            (f64::from(height) / scale - full_height) / 2.0,
        )
        .ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
    }
    scaled.mark_dirty();
    Some((scaled, dims))
}
