//! The notification centre: every notification the daemon holds, on one page of
//! the island.
//!
//! It is the page the bar's middle badge opens (and the homescreen's "Open"
//! chip), and it is a page rather than a card of its own for the same reason the
//! calendar is: it *is* the island, grown. The homescreen keeps the newest three
//! as a glance; this is where the rest live, with the buttons each sender
//! offered and a close mark per row.
//!
//! ```text
//!  ┌ Notifications · 3 waiting            [DND off] [Clear all]          ┐
//!  │ ┌ ◉ Firefox        now   ────────────────────┐ [Open] [Show folder] ✕│
//!  │ │ Download finished                          │                       │
//!  │ │ ubuntu.iso                                 │                       │
//!  │ └────────────────────────────────────────────┘                       │
//!  │ ┌ ◉ Telegram       5 min ──────────────────────────────────────────┐ ✕│
//!  └──────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! Two rules hold here exactly as on the homescreen: every label that carries
//! data is capped with [`text::cap_width`] (a label the sender wrote must not be
//! able to widen the card, whose width is the panel's hover zone), and a click
//! that rebuilds the rows is deferred one loop turn - a `GtkButton` destroyed
//! inside its own `clicked` handler is a crash waiting for the second click.
//!
//! The page does not own the list: it is handed a [`State`] and draws it, and
//! its buttons call [`hypr_osd_core::notify::Client`]. The daemon is the one
//! source of truth, so the badge in the bar, the three rows on the homescreen
//! and this page can never disagree.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::icons::{self, names};
use hypr_osd_core::notify::{self, Item, State};
use hypr_osd_core::text;

/// Marks in the page - the same sizes the calendar page uses.
const ICON: i32 = 14;
/// The sender's badge, and the drawing inside it.
const ART: i32 = 28;
const ART_ICON: i32 = 16;
/// The row's horizontal padding (`box.centre-row` in `island.css`).
const ROW_PAD: i32 = 10;
/// What the words may ask for once the badge, the gaps, the close mark and the
/// room for two action buttons are taken off the page's width. A cap, not a
/// promise: a sender's words never widen the card.
const ACTION_ROOM: i32 = 132;
/// How tall the list gets before it scrolls. The card follows the list until
/// this, so three notifications make a short page and thirty make a scroller -
/// never a card taller than the screen.
const LIST_MAX: i32 = 360;
/// The age column at the end of the first line - `59 min` is the longest.
const AGE: i32 = 44;

pub struct NotificationCentre {
    /// The page, for the island's stack.
    pub root: gtk::Box,
    /// The scroller's list, rebuilt whenever the state changes.
    list: gtk::Box,
    /// "3 notifications" beside the heading.
    heading: gtk::Label,
    dnd: gtk::Button,
    clear: gtk::Button,
    client: Rc<notify::Client>,
    /// The page's own width, for capping the words.
    width: i32,
    /// The age label of every row, with its notification - the one part of a row
    /// that changes with no new state arriving.
    ages: RefCell<Vec<(gtk::Label, Item)>>,
}

impl NotificationCentre {
    pub fn new(client: Rc<notify::Client>, width: i32) -> Rc<NotificationCentre> {
        let heading = gtk::Label::new(Some("All caught up"));
        heading.add_css_class("centre-heading");
        heading.set_xalign(0.0);

        let dnd = chip(names::BELL, "DND off");
        {
            let client = client.clone();
            dnd.connect_clicked(move |button| {
                // The button shows what it will do *from* the state it is in;
                // the state comes back through `Changed`, which repaints this
                // chip with the truth.
                let on = button.has_css_class("on");
                client.set_dnd(!on);
            });
        }
        let clear = chip(names::TRASH, "Clear all");
        clear.add_css_class("danger");
        {
            let client = client.clone();
            clear.connect_clicked(move |_| client.dismiss_all());
        }

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.add_css_class("centre-head");
        head.append(&heading);
        head.append(&spacer);
        head.append(&dnd);
        head.append(&clear);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("centre-list");

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("centre-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_width(false);
        // The list is as tall as its rows until it reaches the cap, then it
        // scrolls: a page sized by content (the island morphs to it) must not
        // grow with how many notifications a chatty afternoon produced.
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(LIST_MAX);
        scroller.set_child(Some(&list));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("centre-page");
        root.set_size_request(width, -1);
        root.append(&head);
        root.append(&scroller);

        Rc::new(NotificationCentre {
            root,
            list,
            heading,
            dnd,
            clear,
            client,
            width,
            ages: RefCell::new(Vec::new()),
        })
    }

    /// Draw the daemon's list. The heading, the DND chip and the Clear chip are
    /// part of the same snapshot, so the page never shows two opinions.
    pub fn render(&self, state: &State) {
        let count = state.count();
        self.heading.set_text(&match count {
            0 => "All caught up".to_string(),
            1 => "1 notification".to_string(),
            count => format!("{count} notifications"),
        });
        set_class(&self.heading, "quiet", count == 0);
        set_chip(
            &self.dnd,
            if state.dnd {
                names::BELL_OFF
            } else {
                names::BELL
            },
            if state.dnd { "DND on" } else { "DND off" },
            state.dnd,
        );
        self.clear.set_sensitive(count > 0);

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.ages.borrow_mut().clear();

        if state.items.is_empty() {
            let empty = gtk::Label::new(Some("Nothing waiting - the tray is clear"));
            empty.add_css_class("centre-empty");
            empty.set_xalign(0.0);
            self.list.append(&empty);
            return;
        }

        let now = notify::now_seconds();
        let words = (self.width - 2 * ROW_PAD - ART - 3 * 8 - 22 - ACTION_ROOM).max(120);
        for (position, item) in state.items.iter().enumerate() {
            if position > 0 {
                let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
                separator.add_css_class("centre-sep");
                self.list.append(&separator);
            }
            let (row, age) = self.row(item, now, words);
            self.list.append(&row);
            self.ages.borrow_mut().push((age, item.clone()));
        }
    }

    /// Keep the ages honest while the page is up and nothing is arriving.
    pub fn render_ages(&self) {
        let now = notify::now_seconds();
        for (label, item) in self.ages.borrow().iter() {
            label.set_text(&item.age(now));
        }
    }

    /// One notification: badge, sender and age, what it said, its buttons, and a
    /// close mark.
    fn row(&self, item: &Item, now: u64, words: i32) -> (gtk::Box, gtk::Label) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("centre-row");
        if item.is_critical() {
            row.add_css_class("critical");
        }

        let art = gtk::Stack::new();
        art.add_css_class("centre-art");
        art.set_size_request(ART, ART);
        art.set_valign(gtk::Align::Start);
        let image = gtk::Image::new();
        image.set_pixel_size(ART_ICON);
        let letter = gtk::Label::new(Some(&text::initial(&item.app)));
        letter.add_css_class("centre-letter");
        art.add_named(&image, Some("icon"));
        art.add_named(&letter, Some("letter"));
        art.set_visible_child_name("letter");
        let paintable = if item.icon.is_empty() {
            icons::paintable(&item.app, ART_ICON)
        } else {
            icons::by_name(&item.icon, ART_ICON)
        };
        if let Some(paintable) = paintable {
            image.set_paintable(Some(&paintable));
            art.set_visible_child_name("icon");
        }

        let app = gtk::Label::new(Some(if item.app.is_empty() {
            item.title()
        } else {
            &item.app
        }));
        app.add_css_class("centre-app");
        app.set_xalign(0.0);
        app.set_ellipsize(gtk::pango::EllipsizeMode::End);
        app.set_hexpand(true);
        let age = gtk::Label::new(Some(&item.age(now)));
        age.add_css_class("centre-age");
        age.set_xalign(1.0);
        age.set_size_request(AGE, -1);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.append(&app);
        head.append(&age);

        let title = gtk::Label::new(Some(item.title()));
        title.add_css_class("centre-title");
        title.set_xalign(0.0);
        title.set_single_line_mode(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 1);
        body.set_hexpand(true);
        body.append(&head);
        if !item.app.is_empty() {
            body.append(&title);
        }
        if !item.detail().is_empty() {
            let detail = gtk::Label::new(Some(item.detail()));
            detail.add_css_class("centre-body");
            detail.set_xalign(0.0);
            detail.set_single_line_mode(true);
            detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&detail, words);
            body.append(&detail);
        }
        text::cap_width(&app, words - AGE);
        text::cap_width(&title, words);
        body.set_tooltip_text(Some(&item.tooltip()));

        // A click on the words means what the sender says a click means; a
        // notification with no `default` action has nowhere further to go.
        if item.default_action().is_some() {
            let client = self.client.clone();
            let id = item.id;
            let gesture = gtk::GestureClick::new();
            gesture.connect_released(move |_, _, _, _| client.invoke(id, notify::Action::DEFAULT));
            body.add_controller(gesture);
            body.set_cursor_from_name(Some("pointer"));
        }

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_valign(gtk::Align::Center);
        let mut has_actions = false;
        for action in item.buttons().take(2) {
            has_actions = true;
            let button = gtk::Button::with_label(&action.label);
            button.add_css_class("centre-action");
            button.set_focus_on_click(false);
            button.set_can_focus(false);
            let client = self.client.clone();
            let id = item.id;
            let key = action.key.clone();
            button.connect_clicked(move |_| client.invoke(id, &key));
            actions.append(&button);
        }

        let close = gtk::Button::new();
        close.add_css_class("centre-close");
        close.add_css_class("flat");
        close.set_child(Some(&icons::lucide(names::CLOSE, ICON)));
        close.set_valign(gtk::Align::Start);
        close.set_tooltip_text(Some("Dismiss"));
        close.set_focus_on_click(false);
        close.set_can_focus(false);
        {
            let client = self.client.clone();
            let id = item.id;
            // The row rebuilds itself when the daemon answers, which happens
            // while this button is still emitting - so the call is deferred one
            // loop turn. (The daemon's `Changed` is asynchronous, but the
            // client can also answer from a cached state in a test.)
            close.connect_clicked(move |_| {
                let client = client.clone();
                later(move || client.dismiss(id));
            });
        }

        row.append(&art);
        row.append(&body);
        if has_actions {
            row.append(&actions);
        }
        row.append(&close);
        (row, age)
    }
}

/// A chip: a mark and a word in one button, the same shape the homescreen's
/// chips use (`button.chipbtn` in `island.css`).
fn chip(icon: &str, label: &str) -> gtk::Button {
    let mark = icons::lucide(icon, ICON);
    let words = gtk::Label::new(Some(label));
    words.add_css_class("chip-text");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.append(&mark);
    row.append(&words);
    let button = gtk::Button::new();
    button.add_css_class("chipbtn");
    button.set_child(Some(&row));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

/// Re-point a chip's mark and word, and light it while it is on.
fn set_chip(button: &gtk::Button, icon: &str, label: &str, on: bool) {
    if let Some(row) = button.child().and_downcast::<gtk::Box>() {
        if let Some(image) = row.first_child().and_downcast::<gtk::Image>() {
            icons::set_lucide(&image, icon, ICON);
        }
        if let Some(words) = row.last_child().and_downcast::<gtk::Label>() {
            words.set_text(label);
        }
    }
    set_class(button, "on", on);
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
