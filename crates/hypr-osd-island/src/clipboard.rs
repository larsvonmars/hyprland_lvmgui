//! The clipboard tray: everything copied this session, on one page of the island.
//!
//! It is the island's fifth page, next to the notification centre and for the
//! same reason: what a desktop keeps of the clipboard *is* the island grown up -
//! the same card, the same type, one more thing to look at. The history itself is
//! `core::clipboard`'s (a `wl-paste --watch` follower appends to a file, and the
//! island reads it); this is the view, and the only place a copy is chosen.
//!
//! ```text
//!  ┌ Clipboard · 12 copied · 3 pinned            [Clear]                ┐
//!  │ [ filter…                                                          ] │
//!  │ ┌ ⧉ https://lucide.dev/icons ───────────────────────────────────────┐ │
//!  │ │ link · 41 characters · 2 min          [Open]      [pin] [trash]  │ │
//!  └────────────────────────────────────────────────────────────────────┘ │
//! ```
//!
//! Three rules, the same three the notification centre keeps:
//!
//! * every label that carries data is capped with [`text::cap_width`], because
//!   the card's width is what the panel's hover zone is measured against - a
//!   copied paragraph must not be able to widen it;
//! * a click that rebuilds the rows is deferred one loop turn (`later`): a
//!   `GtkButton` destroyed inside its own `clicked` handler is a crash waiting
//!   for the second click;
//! * the page does not own the list. It draws the [`Store`] it is handed and
//!   calls its methods; the store is the one source of truth, and the watcher's
//!   appends reach the page through the file monitor `main` keeps.
//!
//! Clicking a row puts that copy back on the clipboard - which is the whole
//! point of a tray - and the row then says so, because a card that silently did
//! something is a card that did nothing.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::clipboard::{Kind, Store};
use hypr_osd_core::hardware;
use hypr_osd_core::icons::{self, names};
use hypr_osd_core::notify::now_seconds;
use hypr_osd_core::text;
use hypr_osd_core::timer::Timer;

/// Marks in the page - the sizes the calendar and centre pages use.
const ICON: i32 = 14;
/// The kind badge, and the drawing inside it. A square rather than a letter
/// tile: the badge *is* the classification, so it holds one drawing.
const BADGE: i32 = 30;
const BADGE_ICON: i32 = 16;
/// The row's horizontal padding (`box.clip-row` in `island.css`).
const ROW_PAD: i32 = 10;
/// How tall the list gets before it scrolls. The card follows the list until
/// this, so five copies make a short page and fifty make a scroller - never a
/// card taller than the screen.
const LIST_MAX: i32 = 360;
/// What the words may ask for once the badge, the gaps and the row's buttons
/// (a pin and a forget mark, plus the Open chip on a link row) are taken off the
/// page's width.
const ACTION_ROOM: i32 = 176;
/// How long the "Copied" note stays up. Long enough to be seen while the pointer
/// is still on the row, short enough not to become part of the page.
const NOTE_MS: u64 = 2400;

pub struct ClipboardPage {
    /// The page, for the island's stack.
    pub root: gtk::Box,
    /// "12 copied · 3 pinned" beside the heading.
    heading: gtk::Label,
    /// The filter field. Typed into, so this page takes the keyboard while it is
    /// up (see `main`'s page hook).
    search: gtk::SearchEntry,
    /// The transient line under the heading: what the last click did.
    note: gtk::Label,
    clear: gtk::Button,
    /// The scroller's list, rebuilt whenever the store or the filter changes.
    list: gtk::Box,
    store: Rc<RefCell<Store>>,
    /// The page's own width, for capping the words.
    width: i32,
    /// The copy this page last put back on the clipboard, so its row wears the
    /// accent - "that one" is worth seeing while the pointer moves away.
    copied: Cell<Option<u64>>,
    /// The age label of every row, with the copy's timestamp: the one part of a
    /// row that changes while nothing else does.
    ages: RefCell<Vec<(gtk::Label, u64)>>,
    /// Clears the note when it has been up long enough.
    note_timer: Rc<Timer>,
}

impl ClipboardPage {
    pub fn new(store: Rc<RefCell<Store>>, width: i32) -> Rc<ClipboardPage> {
        let heading = gtk::Label::new(None);
        heading.add_css_class("clip-heading");
        heading.set_xalign(0.0);

        let clear = chip(names::TRASH, "Clear");
        clear.add_css_class("danger");
        clear.set_tooltip_text(Some("Forget everything that is not pinned"));

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("clip-head");
        head.append(&heading);
        head.append(&spacer);
        head.append(&clear);

        // The filter. A `GtkSearchEntry` rather than an entry with a button: the
        // clear mark is what a pointer expects, and it costs nothing.
        let search = gtk::SearchEntry::new();
        search.add_css_class("clip-search");
        search.set_placeholder_text(Some("Filter the clipboard…"));
        search.set_hexpand(true);

        let note = gtk::Label::new(None);
        note.add_css_class("clip-note");
        note.set_xalign(0.0);
        note.set_visible(false);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("clip-list");

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("clip-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_width(false);
        // As tall as its rows until the cap, then it scrolls: the island morphs
        // to this page, and a card must not grow with how busy an afternoon was.
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(LIST_MAX);
        scroller.set_child(Some(&list));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("clip-page");
        root.set_size_request(width, -1);
        root.append(&head);
        root.append(&search);
        root.append(&note);
        root.append(&scroller);

        let page = Rc::new(ClipboardPage {
            root,
            heading,
            search,
            note,
            clear,
            list,
            store,
            width,
            copied: Cell::new(None),
            ages: RefCell::new(Vec::new()),
            note_timer: Rc::new(Timer::new()),
        });

        // The filter repaints the rows as it is typed. It rebuilds the *list*,
        // never the entry that is emitting, so this one needs no deferral.
        {
            let weak = Rc::downgrade(&page);
            page.search.connect_search_changed(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.render();
                }
            });
        }
        {
            let weak = Rc::downgrade(&page);
            let store = page.store.clone();
            page.clear.connect_clicked(move |_| {
                if !store.borrow_mut().clear() {
                    return;
                }
                if let Some(page) = weak.upgrade() {
                    later(move || {
                        page.copied.set(None);
                        page.say("Cleared - pinned copies stay");
                        page.render();
                    });
                }
            });
        }

        page.render();
        page
    }

    /// Read the history file again and draw it - what the file monitor and the
    /// `clipboard` verb ask for, because a copy may have been appended by the
    /// watcher's store step (another process) since the last paint.
    pub fn refresh(self: &Rc<Self>) {
        self.store.borrow_mut().reload();
        self.render();
    }

    /// Put the caret in the filter - what entering the page does, because the
    /// page is opened to *find* a copy as often as to click one.
    pub fn focus_search(&self) {
        self.search.grab_focus();
    }

    /// Drop the filter, so the next visit starts on the whole history rather
    /// than on whatever was typed last time.
    pub fn clear_filter(&self) {
        self.search.set_text("");
    }

    /// Draw the store, filtered by what is in the field.
    ///
    /// Made again rather than reconciled: the list changes when something is
    /// copied, a few times a minute at most, and working out which row moved
    /// would be more code than building them over.
    pub fn render(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.ages.borrow_mut().clear();

        let store = self.store.borrow();
        let total = store.entries().len();
        let pinned = store.entries().iter().filter(|entry| entry.pinned).count();
        let needle = self.search.text().to_string();
        let rows = store.matches(&needle);

        self.heading.set_text(&match (total, pinned) {
            (0, _) => "Nothing copied yet".to_string(),
            (total, 0) => format!("{total} copied"),
            (total, 1) => format!("{total} copied · 1 pinned"),
            (total, pinned) => format!("{total} copied · {pinned} pinned"),
        });
        set_class(&self.heading, "quiet", total == 0);
        self.clear.set_sensitive(total > pinned);

        if total == 0 {
            let empty = gtk::Box::new(gtk::Orientation::Vertical, 4);
            empty.add_css_class("clip-empty");
            let title = gtk::Label::new(Some("Nothing copied yet"));
            title.add_css_class("empty-title");
            title.set_xalign(0.0);
            let hint = gtk::Label::new(Some(
                "Anything you copy lands here - the island watches the clipboard \
                 while it runs.",
            ));
            hint.add_css_class("empty-hint");
            hint.set_xalign(0.0);
            hint.set_wrap(true);
            hint.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            text::cap_width(&hint, self.width - 2 * ROW_PAD);
            empty.append(&title);
            empty.append(&hint);
            self.list.append(&empty);
            return;
        }
        if rows.is_empty() {
            let empty = gtk::Label::new(Some(&format!("Nothing matches “{}”", needle.trim())));
            empty.add_css_class("clip-empty-hint");
            empty.set_xalign(0.0);
            self.list.append(&empty);
            return;
        }

        let now = now_seconds();
        let words = (self.width - 2 * ROW_PAD - BADGE - 3 * 8 - 2 * 22 - ACTION_ROOM).max(120);
        let weak = Rc::downgrade(self);
        for (position, entry) in rows.iter().enumerate() {
            if position > 0 {
                let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
                separator.add_css_class("clip-sep");
                self.list.append(&separator);
            }
            let (row, age) = self.row(entry, now, words, &weak);
            self.list.append(&row);
            self.ages.borrow_mut().push((age, entry.at));
        }
    }

    /// Keep the ages honest: a row that says `5 min` has to become `6 min` with
    /// nothing having been copied in between.
    pub fn render_ages(&self) {
        let now = now_seconds();
        for (label, at) in self.ages.borrow().iter() {
            label.set_text(&hypr_osd_core::notify::age_text(now.saturating_sub(*at)));
        }
    }

    /// One copy: its kind, what it says, what it is, and the two marks that act
    /// on it. A click on the words puts it back on the clipboard.
    fn row(
        self: &Rc<Self>,
        entry: &hypr_osd_core::clipboard::Entry,
        now: u64,
        words: i32,
        weak: &Weak<ClipboardPage>,
    ) -> (gtk::Box, gtk::Label) {
        let kind = entry.kind();

        // The badge carries the classification. It is a box with one drawing, and
        // a link's badge wears the accent so a row that opens somewhere else is
        // visible at a glance in a list of text.
        let mark = icons::lucide(kind.icon(), BADGE_ICON);
        mark.add_css_class("clip-mark");
        let badge = gtk::Box::new(gtk::Orientation::Vertical, 0);
        badge.add_css_class("clip-kind");
        badge.set_size_request(BADGE, BADGE);
        badge.set_valign(gtk::Align::Start);
        badge.append(&mark);
        set_class(&badge, "link", kind == Kind::Link);

        let preview = gtk::Label::new(Some(&entry.preview()));
        preview.add_css_class("clip-text");
        preview.set_xalign(0.0);
        preview.set_single_line_mode(true);
        preview.set_ellipsize(gtk::pango::EllipsizeMode::End);

        // The meta line: what kind of thing this is, how big it is, and how long
        // ago - the same three facts for every row, in the same columns, so the
        // list can be read down. The age sits at the end, where the eye looks for
        // it on the notification rows as well.
        let age_meta = gtk::Label::new(Some(&format!("{} · {}", kind.word(), entry.size())));
        age_meta.add_css_class("clip-meta");
        age_meta.set_xalign(0.0);
        age_meta.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let age = gtk::Label::new(Some(&entry.age(now)));
        age.add_css_class("clip-age");
        age.set_xalign(1.0);
        let filler = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        filler.set_hexpand(true);
        let meta_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        meta_row.append(&age_meta);
        meta_row.append(&filler);
        meta_row.append(&age);

        let words_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words_box.set_hexpand(true);
        words_box.set_valign(gtk::Align::Center);
        words_box.append(&preview);
        words_box.append(&meta_row);
        text::cap_width(&preview, words);
        // The row's own hover is the only place the copy fits in full.
        words_box.set_tooltip_text(Some(&entry.tooltip()));

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("clip-row");
        set_class(&row, "pinned", entry.pinned);
        set_class(&row, "copied", self.copied.get() == Some(entry.id));

        // A click on the words copies. It is not a `GtkButton`: the row has
        // buttons of its own, and a button inside a button is a widget that eats
        // the other's clicks.
        {
            let weak = weak.clone();
            let store = self.store.clone();
            let id = entry.id;
            let gesture = gtk::GestureClick::new();
            gesture.connect_released(move |_, _, _, _| {
                let copied = store.borrow().copy(id);
                let Some(page) = weak.upgrade() else {
                    return;
                };
                later(move || {
                    page.copied.set(if copied { Some(id) } else { None });
                    if copied {
                        page.say("Copied to the clipboard");
                    } else {
                        page.say("The clipboard would not take it");
                    }
                    page.render();
                });
            });
            words_box.add_controller(gesture);
            words_box.set_cursor_from_name(Some("pointer"));
        }

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_valign(gtk::Align::Center);
        // A fixed column, so the pin and the forget mark sit at the same place on
        // every row - and so the age in front of them does not move when a link
        // row grows its Open chip. The filler is what keeps the two marks against
        // the row's right edge inside that column.
        actions.set_size_request(ACTION_ROOM, -1);
        let action_filler = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        action_filler.set_hexpand(true);
        actions.append(&action_filler);

        // A link is the one kind with somewhere to go: opening it is a second way
        // to use a copy, and it saves the copy-then-paste round trip. Only
        // offered when there is something to open it with.
        if kind == Kind::Link && hardware::installed("xdg-open") {
            let open = gtk::Button::new();
            open.add_css_class("clip-action");
            open.set_child(Some(&labelled(names::LINK, "Open")));
            open.set_tooltip_text(Some("Open the link"));
            open.set_focus_on_click(false);
            open.set_can_focus(false);
            let text = entry.text.clone();
            open.connect_clicked(move |_| hardware::launch("xdg-open", &[&text]));
            actions.append(&open);
        }

        let pin = icon_button(
            names::PIN,
            if entry.pinned {
                "Unpin"
            } else {
                "Pin - a pin is never cleared or pushed out"
            },
        );
        pin.add_css_class("clip-pin");
        set_class(&pin, "on", entry.pinned);
        {
            let weak = weak.clone();
            let store = self.store.clone();
            let id = entry.id;
            let pinned = entry.pinned;
            pin.connect_clicked(move |_| {
                store.borrow_mut().set_pinned(id, !pinned);
                if let Some(page) = weak.upgrade() {
                    later(move || page.render());
                }
            });
        }

        let forget = icon_button(names::TRASH, "Forget this copy");
        forget.add_css_class("clip-close");
        {
            let weak = weak.clone();
            let store = self.store.clone();
            let id = entry.id;
            forget.connect_clicked(move |_| {
                store.borrow_mut().remove(id);
                if let Some(page) = weak.upgrade() {
                    later(move || page.render());
                }
            });
        }

        actions.append(&pin);
        actions.append(&forget);

        row.append(&badge);
        row.append(&words_box);
        row.append(&actions);
        (row, age)
    }

    /// Say something under the heading for a moment. The note is the page's one
    /// feedback channel: a click that copied has to look different from a click
    /// that missed.
    fn say(self: &Rc<Self>, words: &str) {
        self.note.set_text(words);
        self.note.set_visible(true);
        let weak = Rc::downgrade(self);
        self.note_timer
            .arm(Duration::from_millis(NOTE_MS), move || {
                if let Some(page) = weak.upgrade() {
                    page.note.set_visible(false);
                }
            });
    }
}

/// A chip: a mark and a word in one button, the shape the centre page's chips
/// have (`button.chipbtn` in `island.css`).
fn chip(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("chipbtn");
    button.set_child(Some(&labelled(icon, label)));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

/// A mark and a word in a row - the inside of a chip or of a row's action.
fn labelled(icon: &str, label: &str) -> gtk::Box {
    let mark = icons::lucide(icon, ICON);
    let words = gtk::Label::new(Some(label));
    words.add_css_class("chip-text");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.append(&mark);
    row.append(&words);
    row
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icons::lucide(icon, ICON)));
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Run `action` one loop turn from now - the rule for a click that rebuilds the
/// widget it was delivered to.
fn later(action: impl FnOnce() + 'static) {
    glib::timeout_add_local_once(Duration::ZERO, action);
}
