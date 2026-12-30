//! The calendar's files.
//!
//! Three kinds of thing live under `~/.config/hypr-osd/calendar/`:
//!
//! - `events.ics` - the entries this machine wrote. It is a real iCalendar
//!   file, so it can be copied into any other calendar and read back by this
//!   one; there is no private format to learn or lose.
//! - `feeds.conf` - the subscribed calendars, as `Name = URL` lines (the same
//!   `key = value` shape every element's config uses, so the settings window's
//!   editor and a text editor both understand it).
//! - `feeds/<slug>.ics` - the last copy of each feed. A subscribed calendar is
//!   *cached* rather than read live: opening the panel must not wait for the
//!   network, and a feed that cannot be reached today still shows yesterday's
//!   copy.
//!
//! Imported entries are read-only here. Deleting one would only delete it until
//! the next refresh brought it back; the way to get rid of a whole calendar is
//! to remove its feed.
//!
//! Nothing in this module blocks: [`fetch`] runs `curl` through the core's
//! one-shot output reader and calls back on the main loop.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use hypr_osd_core::{config, output};

use super::entry::{self, Entry};
use super::ics;

/// A calendar somebody subscribed to.
#[derive(Clone, Debug)]
pub struct Feed {
    pub name: String,
    pub url: String,
    pub entries: Vec<Entry>,
    /// Why the last refresh failed, if it did - shown in the page, because a
    /// feed that quietly stops updating is worse than one that says so.
    pub error: Option<String>,
}

/// A reminder that is due, ready to be turned into a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    /// `uid@day:minute` - one notification per occurrence, not one per entry.
    pub key: String,
    pub title: String,
    /// The time it was due, for the notification body.
    pub when: String,
}

/// The calendar: the local entries and every feed's cached copy.
pub struct Calendar {
    root: PathBuf,
    entries: Vec<Entry>,
    feeds: Vec<Feed>,
}

impl Calendar {
    /// The calendar in the user's config directory.
    pub fn open() -> Calendar {
        Calendar::with_root(config::dir().join("calendar"))
    }

    /// A calendar rooted anywhere - what the tests use, so they never touch the
    /// real one.
    pub fn with_root(root: PathBuf) -> Calendar {
        let mut calendar = Calendar {
            root,
            entries: Vec::new(),
            feeds: Vec::new(),
        };
        calendar.load();
        calendar
    }

    fn events_path(&self) -> PathBuf {
        self.root.join("events.ics")
    }

    fn feeds_path(&self) -> PathBuf {
        self.root.join("feeds.conf")
    }

    fn feed_path(&self, feed: &Feed) -> PathBuf {
        self.root
            .join("feeds")
            .join(format!("{}.ics", slug(&feed.name, &feed.url)))
    }

    /// Read the local file and every cached feed.
    fn load(&mut self) {
        self.entries = fs::read_to_string(self.events_path())
            .map(|text| ics::parse(&text))
            .unwrap_or_default();
        sort(&mut self.entries);

        self.feeds.clear();
        let config = config::Config::load_from(self.feeds_path());
        for (name, url) in config.entries() {
            let mut feed = Feed {
                name,
                url,
                entries: Vec::new(),
                error: None,
            };
            let path = self.feed_path(&feed);
            if let Ok(text) = fs::read_to_string(&path) {
                let mut entries = ics::parse_origin(&text, &feed.name);
                for entry in &mut entries {
                    entry.feed = Some(feed.name.clone());
                }
                sort(&mut entries);
                feed.entries = entries;
            }
            self.feeds.push(feed);
        }
        self.feeds
            .sort_by_key(|feed| feed.name.to_ascii_lowercase());
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .chain(self.feeds.iter().flat_map(|feed| feed.entries.iter()))
    }

    #[cfg(test)]
    pub fn local(&self) -> &[Entry] {
        &self.entries
    }

    pub fn feeds(&self) -> &[Feed] {
        &self.feeds
    }

    /// Everything on one day, in the order it happens, imported entries
    /// included.
    pub fn entries_on(&self, day: i32) -> Vec<&Entry> {
        entry::sorted_for_day(self.entries(), day)
    }

    pub fn count_on(&self, day: i32) -> usize {
        self.entries().filter(|entry| entry.occurs_on(day)).count()
    }

    /// The next thing after a moment, for the `status` line.
    pub fn next(&self, from_day: i32, from_minute: u16) -> Option<String> {
        // A year of days is enough to find the next birthday and cheap enough to
        // walk on a verb that is typed by hand.
        for day in from_day..from_day + 400 {
            for entry in self.entries_on(day) {
                let stamp = entry.stamp_on(day);
                let passed =
                    day == from_day && stamp.minute.is_some_and(|minute| minute + 1 < from_minute);
                if passed {
                    continue;
                }
                return Some(format!("{} {}", stamp.short_label(), entry.summary()));
            }
        }
        None
    }

    /// The reminders that should raise a notification now.
    ///
    /// A window rather than an exact minute, because the heartbeat is not a
    /// metronome and a machine that was asleep must still say something when it
    /// wakes - but a bounded one, so a machine that was asleep for a day does
    /// not wake to a pile of yesterday's reminders.
    pub fn due(&self, today: i32, now_minute: u16, window_minutes: i32) -> Vec<Due> {
        let mut due = Vec::new();
        for day in [today - 1, today, today + 1] {
            for entry in self.entries_on(day) {
                let Some(fire) = entry.notify_stamp(day) else {
                    continue;
                };
                if fire.day != today {
                    continue;
                }
                let minute = i32::from(fire.minute.unwrap_or(0));
                let late = i32::from(now_minute) - minute;
                if late < 0 || late > window_minutes {
                    continue;
                }
                due.push(Due {
                    key: format!("{}@{}:{}", entry.uid, fire.day, minute),
                    title: entry.title.clone(),
                    when: fire.time_label(),
                });
            }
        }
        due.sort_by(|a, b| a.key.cmp(&b.key));
        due.dedup_by(|a, b| a.key == b.key);
        due
    }

    /// Write the local entries back out. A failure is reported rather than
    /// swallowed: a calendar that cannot be saved must not look saved.
    fn save(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::write(self.events_path(), ics::write(&self.entries))
    }

    /// Add an entry to the local calendar (or replace one with the same UID),
    /// answering the UID it ended up with.
    pub fn add(&mut self, mut entry: Entry) -> std::io::Result<String> {
        if entry.uid.trim().is_empty() {
            entry.uid = new_uid();
        }
        entry.feed = None;
        match self
            .entries
            .iter_mut()
            .find(|existing| existing.uid == entry.uid)
        {
            Some(existing) => *existing = entry.clone(),
            None => self.entries.push(entry.clone()),
        }
        sort(&mut self.entries);
        self.save()?;
        Ok(entry.uid)
    }

    /// Delete a local entry. Imported entries cannot be deleted one by one -
    /// see the module comment - so this answers `false` for them.
    pub fn remove(&mut self, uid: &str) -> std::io::Result<bool> {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.uid != uid);
        if self.entries.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    /// Tick a reminder off (or put it back).
    pub fn set_done(&mut self, uid: &str, done: bool) -> std::io::Result<bool> {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.uid == uid) else {
            return Ok(false);
        };
        entry.done = done;
        self.save()?;
        Ok(true)
    }

    /// Subscribe to a calendar. The name is made unique (and safe for the
    /// `key = value` file) rather than refused: two feeds called "Work" are a
    /// thing people do.
    pub fn add_feed(&mut self, name: &str, url: &str) -> std::io::Result<String> {
        let mut name = clean_name(name);
        while self
            .feeds
            .iter()
            .any(|feed| feed.name.eq_ignore_ascii_case(&name))
        {
            name.push('*');
        }
        fs::create_dir_all(&self.root)?;
        config::edit_value(&self.feeds_path(), &name, Some(url))?;
        self.feeds.push(Feed {
            name: name.clone(),
            url: url.to_string(),
            entries: Vec::new(),
            error: None,
        });
        self.feeds
            .sort_by_key(|feed| feed.name.to_ascii_lowercase());
        Ok(name)
    }

    /// Forget a feed, its cache and its URL.
    pub fn remove_feed(&mut self, name: &str) -> std::io::Result<()> {
        if let Some(feed) = self.feeds.iter().find(|feed| feed.name == name).cloned() {
            config::edit_value(&self.feeds_path(), &feed.name, None)?;
            let _ = fs::remove_file(self.feed_path(&feed));
        }
        self.feeds.retain(|feed| feed.name != name);
        Ok(())
    }

    /// Take a downloaded feed, keep a copy and make it the one on screen.
    /// Answers how many entries arrived.
    pub fn store_feed(&mut self, name: &str, text: &str) -> Result<usize, String> {
        if !looks_like_calendar(text) {
            return Err("the answer is not an iCalendar file".to_string());
        }
        let Some(index) = self.feeds.iter().position(|feed| feed.name == name) else {
            return Err(format!("no feed called `{name}`"));
        };
        let mut entries = ics::parse_origin(text, name);
        for entry in &mut entries {
            entry.feed = Some(name.to_string());
        }
        sort(&mut entries);
        let path = self.feed_path(&self.feeds[index]);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot write the feed: {error}"))?;
        }
        fs::write(&path, text).map_err(|error| format!("cannot write the feed: {error}"))?;
        let count = entries.len();
        self.feeds[index].entries = entries;
        self.feeds[index].error = None;
        Ok(count)
    }

    /// Remember why a feed could not be refreshed. The old copy stays.
    pub fn store_feed_error(&mut self, name: &str, message: impl Into<String>) {
        if let Some(feed) = self.feeds.iter_mut().find(|feed| feed.name == name) {
            feed.error = Some(message.into());
        }
    }
}

/// How wide a due reminder may be from its moment and still be announced.
pub const DUE_WINDOW_MINUTES: i32 = 5;

/// Download one feed. The answer is delivered on the main loop, like every
/// other command the collection runs.
pub fn fetch(url: &str, on_done: impl FnOnce(Result<String, String>) + 'static) {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
        on_done(Err(format!("`{url}` is not an http(s) or file URL")));
        return;
    }
    let args: Vec<String> = [
        "-fsSL",
        "--max-time",
        "20",
        "-A",
        "hypr-osd-calendar/1.0",
        url,
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    // The message is built here rather than in the callback: the callback must
    // be `'static`, and formatting `url` inside it would borrow the argument for
    // as long as the download runs.
    let failure = format!("could not fetch {url}");
    output::read("curl", &args, move |bytes| match bytes {
        Some(bytes) => on_done(Ok(String::from_utf8_lossy(&bytes).into_owned())),
        None => on_done(Err(failure)),
    });
}

/// Whether a string is an iCalendar body rather than an HTML error page that
/// happened to come back with a `200`.
pub fn looks_like_calendar(text: &str) -> bool {
    text.contains("BEGIN:VCALENDAR")
}

/// The name a feed gets when the form's name field is left empty: the address's
/// host, which is what people call a calendar when they cannot think of a better
/// name for it.
pub fn default_name(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("file://"))
        .unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    if host.is_empty() {
        "Calendar".to_string()
    } else {
        host.trim_start_matches("www.").to_string()
    }
}

fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.uid.cmp(&b.uid))
    });
}

fn new_uid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    format!(
        "{now:x}-{:x}@hypr-osd",
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// A feed name that is safe as a config key and as a file name.
fn clean_name(name: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.' | '&' | '+')
            {
                character
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim().to_string();
    if name.is_empty() {
        "Calendar".to_string()
    } else {
        name.chars().take(40).collect()
    }
}

/// The cache file for a feed: its name, and a hash of its URL so two feeds with
/// the same name cannot share one file.
fn slug(name: &str, url: &str) -> String {
    let mut slug = String::new();
    for character in name.to_ascii_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "feed" } else { slug };
    format!("{slug}-{:08x}", hash(url))
}

/// FNV-1a: a hash that needs no dependency and is stable between runs, which
/// is all a cache file name needs.
fn hash(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::entry::{Freq, Kind, Rule, Stamp};
    use std::rc::Rc;

    /// A root of its own per test: the tests run in parallel, and one deleting
    /// another's files is a failure nobody would believe the second time.
    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "hypr-osd-calendar-store-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn day(year: i32, month: u32, day: u32) -> Stamp {
        Stamp::from_ymd(year, month, day).unwrap()
    }

    #[test]
    fn an_entry_survives_the_file_it_was_written_to() {
        let root = scratch("roundtrip");
        let mut calendar = Calendar::with_root(root.clone());
        let uid = calendar
            .add(Entry::event(
                "Stand-up",
                day(2026, 11, 16).with_time(9, 0),
                None,
            ))
            .unwrap();
        assert!(!uid.is_empty());
        assert!(root.join("events.ics").exists());

        let reloaded = Calendar::with_root(root.clone());
        assert_eq!(reloaded.local().len(), 1);
        assert_eq!(reloaded.local()[0].title, "Stand-up");
        assert_eq!(reloaded.local()[0].start.time_label(), "09:00");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_entry_can_be_ticked_off_and_deleted() {
        let root = scratch("done");
        let mut calendar = Calendar::with_root(root.clone());
        let uid = calendar
            .add(Entry::reminder(
                "Water the plants",
                day(2026, 11, 16).with_time(18, 0),
            ))
            .unwrap();
        assert!(calendar.set_done(&uid, true).unwrap());
        assert!(calendar.local()[0].done);
        assert!(calendar.remove(&uid).unwrap());
        assert!(calendar.local().is_empty());
        assert!(!calendar.remove("never-existed").unwrap());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_second_entry_with_the_same_uid_replaces_the_first() {
        let root = scratch("replace");
        let mut calendar = Calendar::with_root(root.clone());
        let mut entry = Entry::event("Old", day(2026, 11, 16).with_time(9, 0), None);
        entry.uid = "one@local".to_string();
        calendar.add(entry.clone()).unwrap();
        entry.title = "New".to_string();
        calendar.add(entry).unwrap();
        assert_eq!(calendar.local().len(), 1);
        assert_eq!(calendar.local()[0].title, "New");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_feed_is_cached_and_loaded_from_its_cache() {
        let root = scratch("feed");
        let mut calendar = Calendar::with_root(root.clone());
        let name = calendar
            .add_feed("Work", "https://example.invalid/work.ics")
            .unwrap();
        assert_eq!(name, "Work");
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:w1@feed\r\n\
                    DTSTART:20261116T100000\r\nSUMMARY:Review\r\n\
                    END:VEVENT\r\nEND:VCALENDAR\r\n";
        assert_eq!(calendar.store_feed(&name, text).unwrap(), 1);
        assert_eq!(calendar.feeds()[0].entries.len(), 1);
        assert_eq!(calendar.feeds()[0].entries[0].feed.as_deref(), Some("Work"));

        let reloaded = Calendar::with_root(root.clone());
        assert_eq!(reloaded.feeds().len(), 1);
        assert_eq!(reloaded.feeds()[0].entries[0].title, "Review");
        assert_eq!(reloaded.count_on(day(2026, 11, 16).day), 1);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn two_feeds_with_one_name_are_two_feeds() {
        let root = scratch("names");
        let mut calendar = Calendar::with_root(root.clone());
        let first = calendar
            .add_feed("Work", "https://a.invalid/a.ics")
            .unwrap();
        let second = calendar
            .add_feed("Work", "https://b.invalid/b.ics")
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(calendar.feeds().len(), 2);
        // …and they do not share a cache file.
        let a = &calendar.feeds()[0];
        let b = &calendar.feeds()[1];
        assert_ne!(calendar.feed_path(a), calendar.feed_path(b));
        assert!(calendar.remove_feed(&first).is_ok());
        assert_eq!(calendar.feeds().len(), 1);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_reminder_that_would_have_fired_before_the_lead_is_due_once() {
        let root = scratch("due");
        let mut calendar = Calendar::with_root(root.clone());
        let mut entry = Entry::reminder("Stretch", day(2026, 11, 16).with_time(9, 0));
        entry.lead_minutes = Some(10);
        calendar.add(entry).unwrap();
        let due = calendar.due(day(2026, 11, 16).day, 8 * 60 + 50, DUE_WINDOW_MINUTES);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].title, "Stretch");
        assert_eq!(due[0].when, "08:50");
        // Two minutes earlier there is nothing to say.
        assert!(calendar
            .due(day(2026, 11, 16).day, 8 * 60 + 47, DUE_WINDOW_MINUTES)
            .is_empty());
        // …and much later the window has passed.
        assert!(calendar
            .due(day(2026, 11, 16).day, 11 * 60, DUE_WINDOW_MINUTES)
            .is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_repeating_entry_is_one_notification_per_occurrence() {
        let root = scratch("due-repeat");
        let mut calendar = Calendar::with_root(root.clone());
        let mut entry = Entry::reminder("Daily pill", day(2026, 11, 16).with_time(9, 0));
        entry.rule = Some(Rule::every(Freq::Daily));
        calendar.add(entry).unwrap();
        let first = calendar.due(day(2026, 11, 16).day, 9 * 60, DUE_WINDOW_MINUTES);
        assert_eq!(first.len(), 1);
        let second = calendar.due(day(2026, 11, 17).day, 9 * 60, DUE_WINDOW_MINUTES);
        assert_eq!(second.len(), 1);
        assert_ne!(first[0].key, second[0].key);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_next_line_names_the_things_after_now() {
        let root = scratch("next");
        let mut calendar = Calendar::with_root(root.clone());
        calendar
            .add(Entry::event(
                "Review",
                day(2026, 11, 16).with_time(14, 0),
                None,
            ))
            .unwrap();
        let next = calendar.next(day(2026, 11, 16).day, 12 * 60).unwrap();
        assert!(next.contains("Review"), "{next}");
        // After the event there is nothing for months.
        assert!(calendar.next(day(2026, 11, 16).day, 15 * 60).is_none());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_feed_url_must_be_something_curl_can_fetch() {
        let called = Rc::new(std::cell::Cell::new(false));
        let flag = called.clone();
        fetch("ftp://example.invalid/calendar.ics", move |result| {
            assert!(result.is_err());
            flag.set(true);
        });
        assert!(called.get());
    }

    #[test]
    fn a_feed_name_is_safe_as_a_key_and_a_file_name() {
        assert_eq!(clean_name("Work = private"), "Work - private");
        assert_eq!(clean_name("  "), "Calendar");
        assert_eq!(clean_name("Team #1"), "Team -1");
        assert_ne!(
            slug("Work", "https://a/x.ics"),
            slug("Work", "https://b/x.ics")
        );
        assert!(slug("Work", "https://a/x.ics").starts_with("work-"));
    }

    #[test]
    fn entry_keys_are_distinct_and_stable_enough_to_be_keys() {
        let a = new_uid();
        let b = new_uid();
        assert_ne!(a, b);
        assert!(a.ends_with("@hypr-osd"));
    }

    #[test]
    fn an_imported_entry_kind_is_kept() {
        let root = scratch("kind");
        let mut calendar = Calendar::with_root(root.clone());
        let name = calendar
            .add_feed("Home", "https://x.invalid/x.ics")
            .unwrap();
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t1@feed\r\n\
                    DUE:20261116T180000\r\nSTATUS:COMPLETED\r\nSUMMARY:Trash\r\n\
                    END:VTODO\r\nEND:VCALENDAR\r\n";
        calendar.store_feed(&name, text).unwrap();
        let entry = &calendar.feeds()[0].entries[0];
        assert_eq!(entry.kind, Kind::Reminder);
        assert!(entry.done);
        fs::remove_dir_all(&root).ok();
    }
}
