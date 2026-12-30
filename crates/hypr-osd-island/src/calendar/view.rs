//! The full calendar: the page the island's small month grid opens.
//!
//! It is a page of the island rather than a card of its own, because it *is*
//! the island's calendar grown up - the same month, the same store, the same
//! card. The homescreen stays one click away (the **Home** chip, or Escape),
//! and the bar's player pill is still the way the panel came out.
//!
//! ```text
//!  ┌ [‹ Home]        Calendar            [‹] November 2026 [›] [Today]   ┐
//!  │                                        [+ Event] [+ Reminder] [⌁]   │
//!  ├──────────────────────────────────────┬─────────────────────────────┤
//!  │  Mo  Tu  We  Th  Fr  Sa  Su          │  Monday, 16 November 2026   │
//!  │  …the month, one button a day, up    │  ┌ 09:00  Stand-up     ─┐   │
//!  │  to two titles and a "+N more"…      │  │ 18:00  Water plants  │   │
//!  │                                      │  └                      ┘   │
//!  └──────────────────────────────────────┴─────────────────────────────┘
//! ```
//!
//! The right-hand column is a `GtkStack`: the day's agenda, the editor a
//! toolbar chip opens, or the feed manager. Anything that changes what is
//! stored goes through the same [`Calendar`] the homescreen reads, and then
//! calls [`CalendarPage::on_changed`]'s callback so the small grid's count
//! follows without a restart.
//!
//! Two rules from the rest of this panel hold here as well, and for the same
//! reason - the card's width is what the panel's hover zone was measured
//! against: **every label that carries data is capped** with
//! [`hypr_osd_core::text::cap_width`], and a click that rebuilds the widget it
//! came from is deferred one loop turn (`later`). The second one is not
//! cosmetic: rebuilding a `GtkButton` inside its own `clicked` handler destroys
//! the button before it has finished emitting, which is how a calendar starts
//! crashing on its second click.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::icons::{self, names};
use hypr_osd_core::text;

use crate::calendar::entry::{self, Entry, Freq, Kind, Rule, Stamp};
use crate::calendar::store::{self, Calendar};
use crate::calendar::Month;

/// Marks in the page.
const ICON: i32 = 14;
/// One day cell, and the whole month grid it makes: seven 104px cells and six
/// 3px gaps come to 746px, which leaves the agenda its 330 and the card inside
/// the laptop's 1368px screen.
const CELL_W: i32 = 104;
const CELL_H: i32 = 62;
const CELL_GAP: i32 = 3;
/// The right-hand column: agenda, editor and feeds all share it, so switching
/// between them cannot resize the card.
const SIDE_W: i32 = 330;
const SIDE_H: i32 = 462;
/// The sidebar's pages are a smaller change than the homescreen/calendar swap,
/// so they crossfade faster than the card takes to travel.
const SIDE_FADE_MS: u32 = 140;
/// Where the words in an agenda row may run: the column, less the time, the
/// gaps and the two buttons at the row's end.
const ROW_WORDS: i32 = SIDE_W - 52 - 8 - 2 * 26;

/// The weekdays, Monday first - the order [`Month::weeks`] lays the grid out in.
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub struct CalendarPage {
    pub root: gtk::Box,
    calendar: Rc<RefCell<Calendar>>,
    /// The month the grid shows, and the day whose agenda is beside it.
    month: RefCell<Month>,
    selected: Cell<i32>,
    grid: gtk::Grid,
    month_label: gtk::Label,
    side: gtk::Stack,
    agenda_day: gtk::Label,
    agenda_rows: gtk::Box,
    feed_url: gtk::Entry,
    feed_name: gtk::Entry,
    feed_note: gtk::Label,
    feed_rows: gtk::Box,
    /// Where the current editor lives; its child is replaced when the editor is
    /// reopened, so abandoned forms cannot pile up.
    form_slot: gtk::Box,
    /// Told whenever an entry or a feed changed, so the homescreen's small grid
    /// can repaint its counts.
    on_changed: RefCell<Option<Rc<dyn Fn()>>>,
    /// Told when the page's own Home chip is pressed; the island owns what
    /// "home" means (it hands the pointer and the keyboard back).
    on_back: RefCell<Option<Rc<dyn Fn()>>>,
    /// How many minutes before its start a new entry should remind by default -
    /// the island's `reminder_lead_minutes`.
    lead_minutes: i32,
}

impl CalendarPage {
    pub fn new(calendar: Rc<RefCell<Calendar>>, lead_minutes: i32) -> Rc<CalendarPage> {
        // ---- the toolbar ---------------------------------------------------
        let back = chip(names::CHEVRON_LEFT, "Home");
        let previous = icon_button(names::CHEVRON_LEFT, "Previous month");
        let next = icon_button(names::CHEVRON_RIGHT, "Next month");
        let today = chip(names::CLOCK, "Today");
        let add_event = chip(names::PLUS, "Event");
        let add_reminder = chip(names::BELL, "Reminder");
        let subscribe = chip(names::LINK, "Feeds");

        let heading = gtk::Label::new(Some("Calendar"));
        heading.add_css_class("cal-heading");
        heading.set_xalign(0.0);
        let month_label = gtk::Label::new(None);
        month_label.add_css_class("cal-month");

        let spacer = |hexpand: bool| {
            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            spacer.set_hexpand(hexpand);
            spacer
        };

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        toolbar.add_css_class("cal-toolbar");
        toolbar.append(&back);
        toolbar.append(&heading);
        toolbar.append(&spacer(true));
        toolbar.append(&previous);
        toolbar.append(&month_label);
        toolbar.append(&next);
        toolbar.append(&today);
        toolbar.append(&spacer(true));
        toolbar.append(&add_event);
        toolbar.append(&add_reminder);
        toolbar.append(&subscribe);

        // ---- the month -----------------------------------------------------
        let grid = gtk::Grid::new();
        grid.add_css_class("cal-month-grid");
        grid.set_row_spacing(CELL_GAP as u32);
        grid.set_column_spacing(CELL_GAP as u32);
        grid.set_column_homogeneous(true);
        grid.set_halign(gtk::Align::Center);

        let days = gtk::Box::new(gtk::Orientation::Vertical, 4);
        days.add_css_class("cal-month");
        days.append(&grid);

        // ---- the right-hand column -----------------------------------------
        let agenda_day = gtk::Label::new(None);
        agenda_day.add_css_class("cal-agenda-day");
        agenda_day.set_xalign(0.0);
        text::cap_width(&agenda_day, SIDE_W - 20);

        let agenda_rows = gtk::Box::new(gtk::Orientation::Vertical, 4);
        agenda_rows.add_css_class("cal-agenda-rows");
        let agenda_scroll = scroller(&agenda_rows, SIDE_H - 44);
        let agenda = gtk::Box::new(gtk::Orientation::Vertical, 6);
        agenda.add_css_class("cal-side-page");
        agenda.append(&agenda_day);
        agenda.append(&agenda_scroll);
        let feed_url = gtk::Entry::new();
        feed_url.add_css_class("cal-field");
        feed_url.set_placeholder_text(Some("https://example.com/calendar.ics"));
        feed_url.set_max_width_chars(38);
        feed_url.set_hexpand(true);
        let feed_name = gtk::Entry::new();
        feed_name.add_css_class("cal-field");
        feed_name.set_placeholder_text(Some("Name (optional)"));
        feed_name.set_max_width_chars(26);
        feed_name.set_hexpand(true);
        let subscribe_button = chip(names::LINK, "Subscribe");
        let refresh_all = chip(names::ROTATE_CW, "Refresh all");
        let feed_note = gtk::Label::new(None);
        feed_note.add_css_class("cal-note");
        feed_note.set_xalign(0.0);
        feed_note.set_wrap(true);
        feed_note.set_max_width_chars(44);
        let feed_rows = gtk::Box::new(gtk::Orientation::Vertical, 4);
        feed_rows.add_css_class("cal-feed-rows");
        let feed_scroll = scroller(&feed_rows, SIDE_H - 130);
        let feeds = gtk::Box::new(gtk::Orientation::Vertical, 6);
        feeds.add_css_class("cal-side-page");
        let feed_heading = gtk::Label::new(Some("Subscribed calendars"));
        feed_heading.add_css_class("cal-agenda-day");
        feed_heading.set_xalign(0.0);
        feeds.append(&feed_heading);
        feeds.append(&feed_url);
        feeds.append(&feed_name);
        let feed_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        feed_buttons.append(&subscribe_button);
        feed_buttons.append(&refresh_all);
        feeds.append(&feed_buttons);
        feeds.append(&feed_note);
        feeds.append(&feed_scroll);

        let side = gtk::Stack::new();
        side.add_css_class("cal-side");
        let animations =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
        side.set_transition_type(if animations {
            gtk::StackTransitionType::Crossfade
        } else {
            gtk::StackTransitionType::None
        });
        side.set_transition_duration(SIDE_FADE_MS);
        // The editor is shorter than the agenda and the feed list is taller;
        // the card follows whichever page is showing, not their maximum.
        side.set_hhomogeneous(false);
        side.set_vhomogeneous(false);
        side.set_size_request(SIDE_W, SIDE_H);
        side.add_named(&agenda, Some("agenda"));
        side.add_named(&feeds, Some("feeds"));
        // One editor slot, however many times the editor is opened: a form is
        // rebuilt each time (it is prefilled from the day selected *now*), and
        // a stack that collected an abandoned one per Escape would grow for no
        // reason.
        let form_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        form_slot.add_css_class("cal-side-page");
        side.add_named(&form_slot, Some("form"));
        side.set_visible_child_name("agenda");

        let columns = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        columns.add_css_class("cal-columns");
        columns.append(&days);
        columns.append(&side);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("cal-page");
        root.append(&toolbar);
        root.append(&columns);

        let page = Rc::new(CalendarPage {
            root,
            calendar,
            month: RefCell::new(Month::today()),
            selected: Cell::new(Stamp::today().day),
            grid,
            month_label,
            side,
            agenda_day,
            agenda_rows,
            feed_url,
            feed_name,
            feed_note,
            feed_rows,
            form_slot,
            on_changed: RefCell::new(None),
            on_back: RefCell::new(None),
            lead_minutes,
        });

        page.connect_toolbar(
            back,
            previous,
            next,
            today,
            add_event,
            add_reminder,
            subscribe,
        );
        page.connect_feeds(subscribe_button, refresh_all);
        page.refresh();
        page
    }

    /// Wire the toolbar. Separate from the constructor because every handler
    /// needs the finished `Rc<Self>`, which does not exist until the widgets have
    /// been moved into it.
    #[allow(clippy::too_many_arguments)]
    fn connect_toolbar(
        self: &Rc<Self>,
        back: gtk::Button,
        previous: gtk::Button,
        next: gtk::Button,
        today: gtk::Button,
        add_event: gtk::Button,
        add_reminder: gtk::Button,
        subscribe: gtk::Button,
    ) {
        {
            let page = self.clone();
            back.connect_clicked(move |_| page.leave());
        }
        {
            let page = self.clone();
            previous.connect_clicked(move |_| page.shift_month(-1));
        }
        {
            let page = self.clone();
            next.connect_clicked(move |_| page.shift_month(1));
        }
        {
            let page = self.clone();
            today.connect_clicked(move |_| {
                let day = Stamp::today().day;
                page.show_day(day);
            });
        }
        {
            let page = self.clone();
            add_event.connect_clicked(move |_| page.open_form(Kind::Event));
        }
        {
            let page = self.clone();
            add_reminder.connect_clicked(move |_| page.open_form(Kind::Reminder));
        }
        {
            let page = self.clone();
            subscribe.connect_clicked(move |_| page.open_feeds());
        }
    }

    fn connect_feeds(self: &Rc<Self>, subscribe: gtk::Button, refresh_all: gtk::Button) {
        {
            let page = self.clone();
            subscribe.connect_clicked(move |_| page.subscribe());
        }
        {
            let page = self.clone();
            refresh_all.connect_clicked(move |_| page.refresh_feeds());
        }
    }

    /// The homescreen's small grid repaints from this whenever an entry or a
    /// feed changed.
    pub fn set_on_changed(&self, callback: impl Fn() + 'static) {
        *self.on_changed.borrow_mut() = Some(Rc::new(callback));
    }

    /// What the page's Home chip does: the island decides, because going home
    /// means giving the pointer and the keyboard back.
    pub fn set_on_back(&self, callback: impl Fn() + 'static) {
        *self.on_back.borrow_mut() = Some(Rc::new(callback));
    }

    /// Show one day, selecting the month it belongs to as well.
    pub fn show_day(self: &Rc<Self>, day: i32) {
        let stamp = Stamp::new(day, None);
        *self.month.borrow_mut() =
            Month::new(stamp.year_month().0, stamp.year_month().1 as i32).unwrap_or(Month::today());
        self.selected.set(day);
        self.side.set_visible_child_name("agenda");
        self.refresh();
    }

    /// Leave the page for the homescreen. The island owns what "home" means (it
    /// pins the panel while the page is up and hands the keyboard back); the
    /// page only says the agenda is what it would show next time.
    fn leave(self: &Rc<Self>) {
        self.leave_silently();
        if let Some(callback) = self.on_back.borrow().as_ref() {
            callback();
        }
    }

    /// Put the agenda back as the visible side page without telling the island -
    /// the panel is closing, and the shell is already doing the handing back.
    pub fn leave_silently(&self) {
        self.side.set_visible_child_name("agenda");
    }

    fn clear_form(&self) {
        if let Some(child) = self.form_slot.first_child() {
            self.form_slot.remove(&child);
        }
    }

    fn shift_month(self: &Rc<Self>, delta: i32) {
        let next = self.month.borrow().shift(delta);
        *self.month.borrow_mut() = next;
        // The day you were on may not exist in the month you paged to, so the
        // selection moves to its first - never to a date that is not shown.
        if Stamp::new(self.selected.get(), None).year_month() != (next.year, next.month as u32) {
            self.selected.set(
                Stamp::from_ymd(next.year, next.month as u32, 1)
                    .map(|stamp| stamp.day)
                    .unwrap_or_else(|| Stamp::today().day),
            );
        }
        self.refresh();
    }

    fn select(self: &Rc<Self>, day: i32) {
        self.selected.set(day);
        self.side.set_visible_child_name("agenda");
        self.refresh();
    }

    /// Repaint everything that reads the store. A click that changes the store
    /// goes through [`CalendarPage::changed`] instead, which also tells the
    /// homescreen.
    pub fn refresh(self: &Rc<Self>) {
        self.render_grid();
        self.render_agenda();
        self.render_feeds();
    }

    fn changed(self: &Rc<Self>) {
        self.refresh();
        if let Some(callback) = self.on_changed.borrow().as_ref() {
            callback();
        }
    }

    // -----------------------------------------------------------------
    // The month
    // -----------------------------------------------------------------

    fn render_grid(self: &Rc<Self>) {
        let month = *self.month.borrow();
        self.month_label.set_text(&month.title());
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }

        for (column, name) in WEEKDAYS.iter().enumerate() {
            let label = gtk::Label::new(Some(name));
            label.add_css_class("cal-weekday");
            if column >= 5 {
                label.add_css_class("weekend");
            }
            self.grid.attach(&label, column as i32, 0, 1, 1);
        }

        let today = Stamp::today().day;
        let selected = self.selected.get();
        let calendar = self.calendar.borrow();
        for (row, week) in month.weeks().iter().enumerate() {
            for (column, day) in week.iter().enumerate() {
                if *day <= 0 {
                    let blank = gtk::Label::new(None);
                    blank.add_css_class("cal-blank");
                    blank.set_size_request(CELL_W, CELL_H);
                    self.grid
                        .attach(&blank, column as i32, row as i32 + 1, 1, 1);
                    continue;
                }
                let stamp = Stamp::new(
                    Stamp::from_ymd(month.year, month.month as u32, *day as u32)
                        .map(|stamp| stamp.day)
                        .unwrap_or(0),
                    None,
                );
                let entries = calendar.entries_on(stamp.day);
                let button = day_cell(*day, &entries, stamp.day == today, stamp.day == selected);
                let page = self.clone();
                let day = stamp.day;
                button.connect_clicked(move |_| {
                    // Rebuilding the grid from a cell's own handler would take
                    // the button out from under the click that is still being
                    // delivered; one idle turn later it is nobody's widget.
                    let page = page.clone();
                    later(move || page.select(day));
                });
                self.grid
                    .attach(&button, column as i32, row as i32 + 1, 1, 1);
            }
        }

        // The agenda's heading names the day, so it is painted with the grid.
        let day = Stamp::new(selected, None);
        let count = calendar.entries_on(selected).len();
        self.agenda_day.set_text(&format!(
            "{} · {}",
            day.date_label(),
            if count == 1 {
                "1 entry".to_string()
            } else {
                format!("{count} entries")
            }
        ));
    }

    // -----------------------------------------------------------------
    // One day's agenda
    // -----------------------------------------------------------------

    fn render_agenda(self: &Rc<Self>) {
        while let Some(child) = self.agenda_rows.first_child() {
            self.agenda_rows.remove(&child);
        }
        let day = self.selected.get();
        let entries: Vec<Entry> = self
            .calendar
            .borrow()
            .entries_on(day)
            .into_iter()
            .cloned()
            .collect();
        if entries.is_empty() {
            let empty = gtk::Label::new(Some(
                "Nothing planned.\nPick a day, or add something above.",
            ));
            empty.add_css_class("cal-empty");
            empty.set_xalign(0.0);
            empty.set_wrap(true);
            empty.set_max_width_chars(44);
            self.agenda_rows.append(&empty);
            return;
        }
        for entry in entries {
            self.agenda_rows.append(&self.agenda_row(day, entry));
        }
    }

    fn agenda_row(self: &Rc<Self>, day: i32, entry: Entry) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("cal-row");
        if entry.kind == Kind::Reminder {
            row.add_css_class("reminder");
        }
        if entry.done {
            row.add_css_class("done");
        }

        let time = gtk::Label::new(Some(&entry.stamp_on(day).time_label()));
        time.add_css_class("cal-row-time");
        time.set_xalign(0.0);
        time.set_size_request(52, -1);
        row.append(&time);

        let title = gtk::Label::new(Some(&entry.title));
        title.add_css_class("cal-row-title");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&title, ROW_WORDS);
        let meta = gtk::Label::new(Some(&entry.meta()));
        meta.add_css_class("cal-row-meta");
        meta.set_xalign(0.0);
        meta.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&meta, ROW_WORDS);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        words.append(&title);
        words.append(&meta);
        // A rich tooltip: the row is one line of a possibly longer thing, and
        // the description is where the rest of it is.
        let tooltip = format!(
            "{}  {}\n{}",
            entry.stamp_on(day).time_label(),
            entry.title,
            entry.meta()
        );
        row.set_tooltip_text(Some(&tooltip));
        row.append(&words);

        if entry.kind == Kind::Reminder && entry.feed.is_none() {
            let check = gtk::Button::new();
            check.add_css_class("cal-check");
            check.set_child(Some(&icons::lucide(
                if entry.done {
                    names::WORKSPACE_ACTIVE
                } else {
                    names::WORKSPACE_IDLE
                },
                ICON,
            )));
            if entry.done {
                check.add_css_class("done");
            }
            check.set_tooltip_text(Some(if entry.done {
                "Put it back on the list"
            } else {
                "Mark it done"
            }));
            check.set_focus_on_click(false);
            check.set_can_focus(false);
            let page = self.clone();
            let uid = entry.uid.clone();
            let done = entry.done;
            check.connect_clicked(move |_| {
                let page = page.clone();
                let uid = uid.clone();
                later(move || {
                    if let Err(error) = page.calendar.borrow_mut().set_done(&uid, !done) {
                        eprintln!("hypr-osd-island: cannot save the reminder: {error}");
                    }
                    page.changed();
                });
            });
            row.append(&check);
        }

        if entry.feed.is_none() {
            let remove = icon_button(names::TRASH, "Delete this entry");
            remove.add_css_class("cal-remove");
            let page = self.clone();
            let uid = entry.uid.clone();
            remove.connect_clicked(move |_| {
                let page = page.clone();
                let uid = uid.clone();
                later(move || {
                    if let Err(error) = page.calendar.borrow_mut().remove(&uid) {
                        eprintln!("hypr-osd-island: cannot delete the entry: {error}");
                    }
                    page.changed();
                });
            });
            row.append(&remove);
        }
        row
    }

    // -----------------------------------------------------------------
    // The editor
    // -----------------------------------------------------------------

    fn open_form(self: &Rc<Self>, kind: Kind) {
        self.open_editor(kind);
    }

    /// Show the editor for a new event or reminder, prefilled from the selected
    /// day - the toolbar chips, and the `new-event`/`new-reminder` verbs.
    pub fn open_editor(self: &Rc<Self>, kind: Kind) {
        let selected = Stamp::new(self.selected.get(), None);
        let form = Form::new(kind, selected, self.lead_minutes);
        self.clear_form();
        self.form_slot.append(&form.root);
        self.side.set_visible_child_name("form");

        {
            let page = self.clone();
            let handle = form.clone();
            // Deferred: saving puts the editor away, and the editor *is* the
            // button that is still emitting this click.
            form.save.connect_clicked(move |_| {
                let page = page.clone();
                let form = handle.clone();
                later(move || page.save(&form));
            });
        }
        {
            let page = self.clone();
            form.cancel.connect_clicked(move |_| {
                let page = page.clone();
                later(move || {
                    page.side.set_visible_child_name("agenda");
                    page.clear_form();
                });
            });
        }
        // A title is typed first, so that is where the cursor goes - and Enter in
        // any field saves, which is the whole point of the page having taken the
        // keyboard.
        for field in [
            &form.title,
            &form.date,
            &form.time,
            &form.length,
            &form.repeat,
            &form.lead,
        ] {
            let page = self.clone();
            let handle = form.clone();
            field.connect_activate(move |_| {
                let page = page.clone();
                let form = handle.clone();
                later(move || page.save(&form));
            });
        }
        let title = form.title.clone();
        later(move || {
            title.grab_focus();
        });
    }

    fn save(self: &Rc<Self>, form: &Rc<Form>) {
        let title = form.title.text().to_string();
        if title.trim().is_empty() {
            form.note.set_text("A title, please.");
            return;
        }
        let Some(date) = entry::parse_date(&form.date.text()) else {
            form.note.set_text("The date wants the shape 2026-11-16.");
            return;
        };
        let time_text = form.time.text();
        let time = entry::parse_time(&time_text);
        if !time_text.trim().is_empty() && time.is_none() {
            form.note.set_text("The time wants the shape 09:30.");
            return;
        }
        if form.kind == Kind::Reminder && time.is_none() {
            form.note.set_text("A reminder needs a time to remind at.");
            return;
        }
        let start = match time {
            Some((hour, minute)) => date.with_time(hour, minute),
            None => date,
        };
        let repeat = match form.repeat.text().trim().to_ascii_lowercase().as_str() {
            "" | "none" => None,
            "daily" => Some(Freq::Daily),
            "weekly" => Some(Freq::Weekly),
            "monthly" => Some(Freq::Monthly),
            "yearly" => Some(Freq::Yearly),
            _ => {
                form.note
                    .set_text("The repeat is none, daily, weekly, monthly or yearly.");
                return;
            }
        };
        let rule = repeat.map(|freq| Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
        });
        let length = form
            .length
            .text()
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|minutes| (1..=7 * 24 * 60).contains(minutes));
        if form.kind == Kind::Event && start.minute.is_some() && length.is_none() {
            form.note
                .set_text("The length wants minutes (60 for an hour).");
            return;
        }
        let lead = match form.lead.text().trim() {
            "" => None,
            text => match text.parse::<i32>() {
                Ok(lead) if (0..=1440).contains(&lead) => Some(lead).filter(|lead| *lead > 0),
                _ => {
                    form.note
                        .set_text("The reminder lead wants minutes (0 means no notice).");
                    return;
                }
            },
        };
        let entry = match form.kind {
            Kind::Event => {
                // An hour unless it is a whole-day entry, which has no end
                // because it covers its one day.
                let end = start
                    .minute
                    .and(length)
                    .map(|minutes| start.at_minutes(minutes));
                let mut entry = Entry::event(title.trim(), start, end);
                entry.rule = rule;
                entry.lead_minutes = lead;
                entry
            }
            Kind::Reminder => {
                let mut entry = Entry::reminder(title.trim(), start);
                entry.rule = rule;
                entry.lead_minutes = lead;
                entry
            }
        };
        // The borrow has to end before `show_day`/`changed` repaint: a `match`
        // on `self.calendar.borrow_mut().add(…)` keeps the `RefMut` alive for
        // the whole statement, arms included, and the repaint's `borrow()` then
        // panics with "RefCell already mutably borrowed".
        let saved = self.calendar.borrow_mut().add(entry);
        match saved {
            Ok(_) => {
                self.side.set_visible_child_name("agenda");
                self.clear_form();
                self.show_day(start.day);
                self.changed();
            }
            Err(error) => form.note.set_text(&format!("Could not save: {error}")),
        }
    }

    // -----------------------------------------------------------------
    // The feeds
    // -----------------------------------------------------------------

    fn open_feeds(self: &Rc<Self>) {
        self.open_feeds_page();
    }

    /// Show the feed manager - the toolbar's Feeds chip, and the `feeds` verb.
    pub fn open_feeds_page(self: &Rc<Self>) {
        self.side.set_visible_child_name("feeds");
        self.feed_note.set_text("");
        self.render_feeds();
    }

    fn subscribe(self: &Rc<Self>) {
        let url = self.feed_url.text().trim().to_string();
        if !(url.starts_with("http://")
            || url.starts_with("https://")
            || url.starts_with("file://"))
        {
            self.feed_note
                .set_text("A feed address starts with http://, https:// or file://.");
            return;
        }
        let typed = self.feed_name.text().trim().to_string();
        let name = if typed.is_empty() {
            store::default_name(&url)
        } else {
            typed
        };
        match self.calendar.borrow_mut().add_feed(&name, &url) {
            Ok(name) => {
                self.feed_url.set_text("");
                self.feed_name.set_text("");
                self.feed_note.set_text(&format!("Fetching {name}…"));
                self.render_feeds();
                self.fetch(name);
            }
            Err(error) => self
                .feed_note
                .set_text(&format!("Could not subscribe: {error}")),
        }
    }

    fn refresh_feeds(self: &Rc<Self>) {
        let names: Vec<String> = self
            .calendar
            .borrow()
            .feeds()
            .iter()
            .map(|feed| feed.name.clone())
            .collect();
        if names.is_empty() {
            self.feed_note.set_text("There are no feeds to refresh.");
            return;
        }
        self.feed_note.set_text("Refreshing every feed…");
        for name in names {
            self.fetch(name);
        }
    }

    /// Download one feed and put it on the page when it answers.
    fn fetch(self: &Rc<Self>, name: String) {
        let url = self
            .calendar
            .borrow()
            .feeds()
            .iter()
            .find(|feed| feed.name == name)
            .map(|feed| feed.url.clone());
        let Some(url) = url else {
            return;
        };
        let weak = Rc::downgrade(self);
        store::fetch(&url, move |result| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(text) if !store::looks_like_calendar(&text) => {
                    page.calendar.borrow_mut().store_feed_error(
                        &name,
                        "the address answered with something that is not a calendar",
                    );
                    page.feed_note
                        .set_text(&format!("{name}: the answer is not an iCalendar file."));
                }
                Ok(text) => {
                    // The borrow has to end before `render_feeds` borrows it
                    // again - a `match` on the result keeps the `RefMut` alive
                    // for the whole statement.
                    let stored = page.calendar.borrow_mut().store_feed(&name, &text);
                    match stored {
                        Ok(count) => page.feed_note.set_text(&format!(
                            "{name}: {count} {}.",
                            if count == 1 { "entry" } else { "entries" }
                        )),
                        Err(error) => page.feed_note.set_text(&format!("{name}: {error}")),
                    }
                }
                Err(error) => {
                    page.calendar.borrow_mut().store_feed_error(&name, &error);
                    page.feed_note
                        .set_text(&format!("{name}: {error}. The old copy is kept."));
                }
            }
            page.render_feeds();
            page.changed();
        });
    }

    fn render_feeds(self: &Rc<Self>) {
        while let Some(child) = self.feed_rows.first_child() {
            self.feed_rows.remove(&child);
        }
        let feeds = self.calendar.borrow().feeds().to_vec();
        if feeds.is_empty() {
            let empty = gtk::Label::new(Some(
                "No feeds yet.\nA calendar `https://…/basic.ics` address goes above.",
            ));
            empty.add_css_class("cal-empty");
            empty.set_xalign(0.0);
            empty.set_wrap(true);
            empty.set_max_width_chars(44);
            self.feed_rows.append(&empty);
            return;
        }
        for feed in feeds {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.add_css_class("cal-feed-row");
            let icon = icons::lucide(names::LINK, ICON);
            icon.add_css_class("cal-feed-icon");
            icon.set_valign(gtk::Align::Center);
            row.append(&icon);

            let name = gtk::Label::new(Some(&feed.name));
            name.add_css_class("cal-feed-name");
            name.set_xalign(0.0);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&name, SIDE_W - 24 - 2 * 24);
            let detail = match &feed.error {
                Some(error) => format!("{error} · {}", feed.url),
                None => format!(
                    "{} {} · {}",
                    feed.entries.len(),
                    if feed.entries.len() == 1 {
                        "entry"
                    } else {
                        "entries"
                    },
                    feed.url
                ),
            };
            let url = gtk::Label::new(Some(detail.as_str()));
            url.add_css_class("cal-feed-url");
            if feed.error.is_some() {
                url.add_css_class("error");
            }
            url.set_xalign(0.0);
            url.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text::cap_width(&url, SIDE_W - 24 - 2 * 24);
            let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
            words.set_hexpand(true);
            words.set_valign(gtk::Align::Center);
            words.append(&name);
            words.append(&url);
            row.append(&words);

            let refresh = icon_button(names::ROTATE_CW, "Refresh this feed");
            let page = self.clone();
            let feed_name = feed.name.clone();
            refresh.connect_clicked(move |_| {
                let page = page.clone();
                let name = feed_name.clone();
                later(move || {
                    page.feed_note.set_text(&format!("Fetching {name}…"));
                    page.fetch(name);
                });
            });
            row.append(&refresh);

            let remove = icon_button(names::TRASH, "Forget this feed");
            remove.add_css_class("cal-remove");
            let page = self.clone();
            let feed_name = feed.name.clone();
            remove.connect_clicked(move |_| {
                let page = page.clone();
                let name = feed_name.clone();
                later(move || {
                    if let Err(error) = page.calendar.borrow_mut().remove_feed(&name) {
                        page.feed_note
                            .set_text(&format!("Could not remove {name}: {error}"));
                    } else {
                        page.feed_note.set_text(&format!("{name} removed."));
                    }
                    page.changed();
                });
            });
            row.append(&remove);

            self.feed_rows.append(&row);
        }
    }
}

fn day_cell(day: i32, entries: &[&Entry], today: bool, selected: bool) -> gtk::Button {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 1);
    body.add_css_class("cal-cell-body");
    let number = gtk::Label::new(Some(&day.to_string()));
    number.add_css_class("cal-num");
    number.set_xalign(0.0);
    body.append(&number);
    for entry in entries.iter().take(2) {
        let text = if entry.start.minute.is_some() {
            format!("{} {}", entry.start.time_label(), entry.title)
        } else {
            entry.title.clone()
        };
        let line = gtk::Label::new(Some(text.as_str()));
        line.add_css_class("cal-cell-event");
        if entry.kind == Kind::Reminder {
            line.add_css_class("reminder");
        }
        line.set_xalign(0.0);
        line.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text::cap_width(&line, CELL_W - 12);
        body.append(&line);
    }
    if entries.len() > 2 {
        let more = gtk::Label::new(Some(&format!("+{} more", entries.len() - 2)));
        more.add_css_class("cal-cell-more");
        more.set_xalign(0.0);
        body.append(&more);
    }

    let button = gtk::Button::new();
    button.add_css_class("cal-cell");
    if !entries.is_empty() {
        button.add_css_class("has-entries");
    }
    if today {
        button.add_css_class("today");
    }
    if selected {
        button.add_css_class("selected");
    }
    button.set_size_request(CELL_W, CELL_H);
    button.set_child(Some(&body));
    button.set_focus_on_click(false);
    button
}

// ---------------------------------------------------------------------------
// The editor
// ---------------------------------------------------------------------------

/// One open editor: the fields, and what kind of thing it is making.
///
/// It is rebuilt each time rather than reused, because the fields are prefilled
/// from the day that is selected *now*; a reused form would quietly keep the
/// date of the day the last one was opened on.
struct Form {
    kind: Kind,
    root: gtk::Box,
    title: gtk::Entry,
    date: gtk::Entry,
    time: gtk::Entry,
    length: gtk::Entry,
    repeat: gtk::Entry,
    lead: gtk::Entry,
    note: gtk::Label,
    save: gtk::Button,
    cancel: gtk::Button,
}

impl Form {
    fn new(kind: Kind, selected: Stamp, lead_minutes: i32) -> Rc<Form> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("cal-side-page");
        root.add_css_class("cal-form");

        let heading = gtk::Label::new(Some(match kind {
            Kind::Event => "New event",
            Kind::Reminder => "New reminder",
        }));
        heading.add_css_class("cal-agenda-day");
        heading.set_xalign(0.0);
        root.append(&heading);

        let title = gtk::Entry::new();
        title.add_css_class("cal-field");
        title.set_placeholder_text(Some("What is it?"));
        title.set_max_width_chars(26);
        title.set_hexpand(true);
        root.append(&field_row("Title", &title));

        let date = gtk::Entry::new();
        date.add_css_class("cal-field");
        date.set_text(&selected.iso_date());
        date.set_max_width_chars(12);
        date.set_hexpand(true);
        root.append(&field_row("Date", &date));

        let time = gtk::Entry::new();
        time.add_css_class("cal-field");
        time.set_placeholder_text(Some(match kind {
            Kind::Event => "09:00 (empty for all day)",
            Kind::Reminder => "09:00",
        }));
        time.set_max_width_chars(24);
        if kind == Kind::Reminder {
            time.set_text("09:00");
        }
        time.set_hexpand(true);
        root.append(&field_row("Time", &time));

        // An event can be longer than the hour the calendar assumes; a reminder
        // is a moment and has no length.
        let length = gtk::Entry::new();
        length.add_css_class("cal-field");
        length.set_text("60");
        length.set_max_width_chars(8);
        length.set_hexpand(true);
        if kind == Kind::Event {
            root.append(&field_row("Length", &length));
        }

        // A repeat is the coarse kind (the four frequencies) rather than the
        // whole RRULE: enough for a stand-up or a birthday, and the imported
        // rules keep whatever their feed said.
        let repeat = gtk::Entry::new();
        repeat.add_css_class("cal-field");
        repeat.set_placeholder_text(Some("none · daily · weekly · monthly · yearly"));
        repeat.set_max_width_chars(30);
        repeat.set_hexpand(true);
        root.append(&field_row("Repeat", &repeat));

        let lead = gtk::Entry::new();
        lead.add_css_class("cal-field");
        lead.set_text(&lead_minutes.to_string());
        lead.set_max_width_chars(6);
        lead.set_hexpand(true);
        root.append(&field_row("Remind before", &lead));
        let lead_hint = gtk::Label::new(Some("minutes; 0 means no notice"));
        lead_hint.add_css_class("cal-hint");
        lead_hint.set_xalign(0.0);
        root.append(&lead_hint);

        let note = gtk::Label::new(None);
        note.add_css_class("cal-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.set_max_width_chars(44);
        root.append(&note);

        let save = chip(names::PLUS, "Save");
        save.add_css_class("accent");
        let cancel = chip(names::CLOSE, "Cancel");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        buttons.set_halign(gtk::Align::Start);
        buttons.append(&save);
        buttons.append(&cancel);
        root.append(&buttons);

        Rc::new(Form {
            kind,
            root,
            title,
            date,
            time,
            length,
            repeat,
            lead,
            note,
            save,
            cancel,
        })
    }
}

fn field_row(label: &str, field: &gtk::Entry) -> gtk::Box {
    let caption = gtk::Label::new(Some(label));
    caption.add_css_class("cal-field-label");
    caption.set_xalign(0.0);
    caption.set_size_request(84, -1);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("cal-form-row");
    row.append(&caption);
    row.append(field);
    row
}

// ---------------------------------------------------------------------------
// Small building blocks
// ---------------------------------------------------------------------------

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

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icons::lucide(icon, ICON)));
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

fn scroller(child: &gtk::Box, height: i32) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new();
    scroller.add_css_class("cal-scroll");
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_width(false);
    scroller.set_propagate_natural_height(false);
    scroller.set_min_content_height(height);
    scroller.set_child(Some(child));
    scroller
}

/// Run `action` one loop turn from now - the rule for a click that rebuilds the
/// widget it was delivered to.
fn later(action: impl FnOnce() + 'static) {
    glib::timeout_add_local_once(Duration::ZERO, action);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_name_defaults_to_its_host() {
        // The default lives in the store, so the verb and the page agree; the
        // page only has to use it.
        assert_eq!(
            store::default_name("https://www.example.com/work.ics"),
            "example.com"
        );
    }
}
