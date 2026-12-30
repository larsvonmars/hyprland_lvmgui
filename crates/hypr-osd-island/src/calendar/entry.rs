//! What the calendar knows: a date and an optional time, an entry (an event or
//! a reminder), and the rule that says when it comes round again.
//!
//! The date arithmetic is deliberately ours rather than `glib::DateTime`'s:
//! a calendar compares *days* - "is this the third Tuesday since the start" -
//! and a `DateTime` in local time makes that arithmetic a matter of offsets,
//! DST jumps and which midnight the clock lost. [`days_from_civil`] and
//! [`civil_from_days`] are the standard proleptic-Gregorian conversions, they
//! are integer arithmetic, and they are tested against known dates. `glib` is
//! only asked for the *names* of months and weekdays, so the calendar reads in
//! the session's language.
//!
//! Nothing in this module touches a file or a widget: the store and the view
//! build on it, and the tests do not need either.

use gtk::glib;

/// A day on the calendar, counted from 1970-01-01, with an optional time of
/// day in minutes past midnight.
///
/// `minute == None` is an all-day stamp. The derived ordering is the one a
/// calendar wants: by day, and an all-day entry before that day's timed ones,
/// because a birthday is not "at 00:00".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// Days since 1970-01-01, in the proleptic Gregorian calendar.
    pub day: i32,
    /// Minutes past midnight, or `None` for a whole-day stamp.
    pub minute: Option<u16>,
}

impl Stamp {
    pub const fn new(day: i32, minute: Option<u16>) -> Stamp {
        Stamp { day, minute }
    }

    /// A date, refusing one that does not exist - so a form cannot write
    /// February 30th into the store.
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<Stamp> {
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        Some(Stamp {
            day: days_from_civil(year, month, day),
            minute: None,
        })
    }

    /// Today, on the machine's own clock.
    pub fn today() -> Stamp {
        let (year, month, day) = match glib::DateTime::now_local() {
            Ok(now) => (now.year(), now.month() as u32, now.day_of_month() as u32),
            // 1970 is a poor calendar, but a panic on a broken clock would be
            // worse: the rest of the panel still works.
            Err(_) => (1970, 1, 1),
        };
        Stamp {
            day: days_from_civil(year, month, day),
            minute: None,
        }
    }

    /// Minutes past midnight on the machine's clock, for "what is due now".
    pub fn now_minute() -> u16 {
        glib::DateTime::now_local()
            .map(|now| (now.hour() as u16) * 60 + now.minute() as u16)
            .unwrap_or(0)
    }

    pub fn with_time(self, hour: u16, minute: u16) -> Stamp {
        Stamp {
            day: self.day,
            minute: Some((hour.min(23)) * 60 + minute.min(59)),
        }
    }

    pub fn at_minutes(self, minutes: i32) -> Stamp {
        let total =
            i64::from(self.day) * 1440 + i64::from(self.minute.unwrap_or(0)) + i64::from(minutes);
        let day = total.div_euclid(1440) as i32;
        let minute = total.rem_euclid(1440) as u16;
        Stamp {
            day,
            minute: Some(minute),
        }
    }

    pub fn hour_minute(&self) -> Option<(u16, u16)> {
        self.minute.map(|minute| (minute / 60, minute % 60))
    }

    pub fn time_label(&self) -> String {
        match self.hour_minute() {
            Some((hour, minute)) => format!("{hour:02}:{minute:02}"),
            None => "all day".to_string(),
        }
    }

    pub fn year_month(&self) -> (i32, u32) {
        let (year, month, _) = civil_from_days(self.day);
        (year, month)
    }

    pub fn day_of_month(&self) -> u32 {
        civil_from_days(self.day).2
    }

    /// Monday is 1 and Sunday is 7, the way the month grid is laid out.
    #[cfg(test)]
    pub fn weekday(&self) -> u32 {
        weekday_of(self.day)
    }

    /// `Monday, 16 November 2026` in the session's language, with an ISO
    /// fallback when GLib cannot be asked.
    pub fn date_label(&self) -> String {
        let (year, month, day) = civil_from_days(self.day);
        glib::DateTime::from_local(year, month as i32, day as i32, 0, 0, 0.0)
            .ok()
            .and_then(|date| date.format("%A, %d %B %Y").ok())
            .map(|text| text.to_string())
            .unwrap_or_else(|| format!("{year:04}-{month:02}-{day:02}"))
    }

    /// `Mon, 16 Nov` - the day heading in the agenda.
    pub fn short_label(&self) -> String {
        let (year, month, day) = civil_from_days(self.day);
        glib::DateTime::from_local(year, month as i32, day as i32, 0, 0, 0.0)
            .ok()
            .and_then(|date| date.format("%a, %d %b").ok())
            .map(|text| text.to_string())
            .unwrap_or_else(|| format!("{year:04}-{month:02}-{day:02}"))
    }

    /// `2026-11-16`, the spelling the forms show and accept.
    pub fn iso_date(&self) -> String {
        let (year, month, day) = civil_from_days(self.day);
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// `YYYY-MM-DD`, `YYYY.MM.DD`, `YYYY/MM/DD` or `YYYYMMDD`.
pub fn parse_date(text: &str) -> Option<Stamp> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() == 8 && text.chars().all(|character| character.is_ascii_digit()) {
        let year = text[0..4].parse().ok()?;
        let month = text[4..6].parse().ok()?;
        let day = text[6..8].parse().ok()?;
        return Stamp::from_ymd(year, month, day);
    }
    let separator = ['-', '.', '/']
        .into_iter()
        .find(|separator| text.contains(*separator))?;
    let parts: Vec<&str> = text.split(separator).collect();
    if parts.len() != 3 {
        return None;
    }
    let year: i32 = parts[0].trim().parse().ok()?;
    let month: u32 = parts[1].trim().parse().ok()?;
    let day: u32 = parts[2].trim().parse().ok()?;
    Stamp::from_ymd(year, month, day)
}

/// `09:30`, `9:30` or `0930`.
pub fn parse_time(text: &str) -> Option<(u16, u16)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (hour, minute) = match text.split_once(':') {
        Some((hour, minute)) => (hour.trim(), minute.trim()),
        None if text.len() == 4 => (&text[0..2], &text[2..4]),
        None => return None,
    };
    let hour: u16 = hour.parse().ok()?;
    let minute: u16 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

// ---------------------------------------------------------------------------
// The civil-calendar arithmetic
// ---------------------------------------------------------------------------

/// Days since 1970-01-01 for a Gregorian date. Howard Hinnant's `days_from_civil`
/// (public domain), which is the same arithmetic every date library uses.
fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400; // [0, 399]
    let month_index = (i64::from(month) + 9) % 12; // [0, 11], March = 0
    let day_of_year = (153 * month_index + 2) / 5 + i64::from(day) - 1; // [0, 365]
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year; // [0, 146096]
    (era * 146_097 + day_of_era - 719_468) as i32
}

/// The Gregorian `(year, month, day)` for a day number - the inverse of
/// [`days_from_civil`].
fn civil_from_days(days: i32) -> (i32, u32, u32) {
    let days = i64::from(days) + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097; // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365; // [0, 399]
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153; // [0, 11]
    let day = day_of_year - (153 * month_index + 2) / 5 + 1; // [1, 31]
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (
        (year + i64::from(month <= 2)) as i32,
        month as u32,
        day as u32,
    )
}

/// Monday = 1 … Sunday = 7. 1970-01-01 was a Thursday, which is where the +3
/// comes from.
#[cfg(test)]
fn weekday_of(days: i32) -> u32 {
    ((i64::from(days) + 3).rem_euclid(7) + 1) as u32
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 30,
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

// ---------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Event,
    Reminder,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Event => "event",
            Kind::Reminder => "reminder",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    pub fn word(self) -> &'static str {
        match self {
            Freq::Daily => "daily",
            Freq::Weekly => "weekly",
            Freq::Monthly => "monthly",
            Freq::Yearly => "yearly",
        }
    }

    pub fn parse(text: &str) -> Option<Freq> {
        match text.trim().to_ascii_uppercase().as_str() {
            "DAILY" => Some(Freq::Daily),
            "WEEKLY" => Some(Freq::Weekly),
            "MONTHLY" => Some(Freq::Monthly),
            "YEARLY" => Some(Freq::Yearly),
            _ => None,
        }
    }

    pub fn as_ics(self) -> &'static str {
        match self {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    }
}

/// A repeat: which days the entry comes round on.
///
/// The four frequencies and `INTERVAL`/`COUNT`/`UNTIL` are the part of `RRULE`
/// that a desktop calendar actually uses. `BYDAY`, `BYMONTHDAY` and the rest
/// are deliberately ignored: a feed that leans on them keeps its first
/// occurrence and its repeating rhythm in the coarsest sense, instead of the
/// whole entry being dropped for a rule this calendar cannot honour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Stamp>,
}

impl Rule {
    #[cfg(test)]
    pub fn every(freq: Freq) -> Rule {
        Rule {
            freq,
            interval: 1,
            count: None,
            until: None,
        }
    }

    /// Whether the rule puts the entry on `day`, given the day it started on.
    pub fn matches(&self, base_day: i32, day: i32) -> bool {
        if day < base_day {
            return false;
        }
        if self.until.is_some_and(|until| day > until.day) {
            return false;
        }
        let interval = i64::from(self.interval.max(1));
        let occurrences = match self.freq {
            Freq::Daily => {
                let offset = i64::from(day - base_day);
                if offset % interval != 0 {
                    return false;
                }
                offset / interval + 1
            }
            Freq::Weekly => {
                let offset = i64::from(day - base_day);
                let week = interval * 7;
                if offset % week != 0 {
                    return false;
                }
                offset / week + 1
            }
            Freq::Monthly => {
                let (base_year, base_month, base_day_of_month) = civil_from_days(base_day);
                let (year, month, day_of_month) = civil_from_days(day);
                if day_of_month != base_day_of_month {
                    return false;
                }
                let months = (i64::from(year) - i64::from(base_year)) * 12 + i64::from(month)
                    - i64::from(base_month);
                if months < 0 || months % interval != 0 {
                    return false;
                }
                months / interval + 1
            }
            Freq::Yearly => {
                let (base_year, base_month, base_day_of_month) = civil_from_days(base_day);
                let (year, month, day_of_month) = civil_from_days(day);
                if (month, day_of_month) != (base_month, base_day_of_month) {
                    return false;
                }
                let years = i64::from(year) - i64::from(base_year);
                if years < 0 || years % interval != 0 {
                    return false;
                }
                years / interval + 1
            }
        };
        self.count
            .is_none_or(|count| occurrences <= i64::from(count))
    }
}

/// One thing on the calendar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Stable across edits, and the key a row's buttons act on.
    pub uid: String,
    pub kind: Kind,
    pub title: String,
    pub description: String,
    pub location: String,
    pub start: Stamp,
    /// When an event ends. A whole-day event's end is *exclusive* (the day after
    /// its last), the way iCalendar spells it.
    pub end: Option<Stamp>,
    pub rule: Option<Rule>,
    /// How many minutes before the start the entry should say something.
    pub lead_minutes: Option<i32>,
    /// Reminders only: whether the thing was done.
    pub done: bool,
    /// `None` for the entries this machine wrote; the feed's name for the ones
    /// an imported calendar brought.
    pub feed: Option<String>,
}

impl Entry {
    pub fn event(title: impl Into<String>, start: Stamp, end: Option<Stamp>) -> Entry {
        Entry {
            uid: String::new(),
            kind: Kind::Event,
            title: title.into(),
            description: String::new(),
            location: String::new(),
            start,
            end,
            rule: None,
            lead_minutes: None,
            done: false,
            feed: None,
        }
    }

    pub fn reminder(title: impl Into<String>, due: Stamp) -> Entry {
        Entry {
            kind: Kind::Reminder,
            end: None,
            ..Entry::event(title, due, None)
        }
    }

    /// Whether the entry is on that day, either because it starts then or
    /// because a whole-day event still covers it.
    pub fn occurs_on(&self, day: i32) -> bool {
        match self.rule {
            Some(rule) => rule.matches(self.start.day, day),
            None => {
                // An event that ends on the 18th covers the 16th and the 17th;
                // `end` is stored exclusive. A reminder has no end at all.
                let last = self.end.map(|end| end.day).unwrap_or(self.start.day);
                day >= self.start.day && day < last.max(self.start.day + 1)
            }
        }
    }

    /// Where the entry sits on a day it occurs on - the sort key of an agenda.
    pub fn stamp_on(&self, day: i32) -> Stamp {
        Stamp::new(day, self.start.minute)
    }

    /// When this entry should raise a notification for `day`, if it has a time.
    ///
    /// `None` for an all-day entry (there is no moment to fire at), for a day
    /// it does not start on, and when it is off the calendar on that day. A
    /// *repeating* entry fires on every occurrence; a plain one only on its own
    /// day, because its later days are the tail of a multi-day event.
    pub fn notify_stamp(&self, day: i32) -> Option<Stamp> {
        if !self.occurs_on(day) {
            return None;
        }
        if self.rule.is_none() && day != self.start.day {
            return None;
        }
        let at = self.stamp_on(day);
        at.minute?;
        Some(at.at_minutes(-self.lead_minutes.unwrap_or(0)))
    }

    /// The line under the title: kind, repeated rule, place and description.
    pub fn meta(&self) -> String {
        let mut parts = Vec::new();
        parts.push(self.kind.word().to_string());
        if let Some(rule) = self.rule {
            parts.push(if rule.interval > 1 {
                format!("every {} {}", rule.interval, rule.freq.word())
            } else {
                rule.freq.word().to_string()
            });
        }
        if let Some(feed) = &self.feed {
            parts.push(feed.clone());
        }
        if !self.location.trim().is_empty() {
            parts.push(self.location.clone());
        }
        if !self.description.trim().is_empty() {
            let first = self
                .description
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            parts.push(first);
        }
        parts.join(" · ")
    }

    /// A one-line summary for `status` and a tooltip.
    pub fn summary(&self) -> String {
        format!("{} {}", self.start.time_label(), self.title)
    }
}

/// Everything happening on one day, in the order a day happens.
pub fn sorted_for_day<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    day: i32,
) -> Vec<&'a Entry> {
    let mut list: Vec<&Entry> = entries
        .into_iter()
        .filter(|entry| entry.occurs_on(day))
        .collect();
    list.sort_by(|a, b| {
        a.stamp_on(day)
            .cmp(&b.stamp_on(day))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.uid.cmp(&b.uid))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_civil_conversions_agree_with_known_dates() {
        // Days from 1970-01-01, which is where the epoch is.
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        // 2000-01-01 is 10957 days in - a leap year that a naive `%4` gets right
        // and the century rule could get wrong.
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
        assert_eq!(civil_from_days(10957), (2000, 1, 1));
        for (year, month, day) in [
            (1970, 1, 1),
            (1972, 2, 29),
            (1999, 12, 31),
            (2024, 2, 29),
            (2026, 11, 16),
            (2100, 3, 1),
        ] {
            let days = days_from_civil(year, month, day);
            assert_eq!(civil_from_days(days), (year, month, day));
        }
    }

    #[test]
    fn mondays_and_sundays_are_where_the_grid_puts_them() {
        // 2026-11-16 is a Monday, 2026-11-22 a Sunday.
        assert_eq!(Stamp::from_ymd(2026, 11, 16).unwrap().weekday(), 1);
        assert_eq!(Stamp::from_ymd(2026, 11, 22).unwrap().weekday(), 7);
        // 2024-02-29 is a Thursday.
        assert_eq!(Stamp::from_ymd(2024, 2, 29).unwrap().weekday(), 4);
    }

    #[test]
    fn a_month_knows_its_own_length() {
        assert_eq!(days_in_month(2026, 1), 31);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert!(Stamp::from_ymd(2026, 2, 29).is_none());
        assert!(Stamp::from_ymd(2026, 13, 1).is_none());
    }

    #[test]
    fn the_dates_the_forms_take_are_the_dates_the_calendar_shows() {
        let stamp = Stamp::from_ymd(2026, 11, 16).unwrap();
        assert_eq!(stamp.iso_date(), "2026-11-16");
        assert_eq!(parse_date("2026-11-16"), Some(stamp));
        assert_eq!(parse_date("2026.11.16"), Some(stamp));
        assert_eq!(parse_date("20261116"), Some(stamp));
        assert_eq!(parse_date("2026-02-30"), None);
        assert!(parse_date("tomorrow").is_none());
    }

    #[test]
    fn the_times_the_forms_take_are_minutes_past_midnight() {
        assert_eq!(parse_time("09:30"), Some((9, 30)));
        assert_eq!(parse_time("9:30"), Some((9, 30)));
        assert_eq!(parse_time("0930"), Some((9, 30)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("09:70"), None);
        let at = Stamp::from_ymd(2026, 11, 16).unwrap().with_time(9, 5);
        assert_eq!(at.minute, Some(545));
        assert_eq!(at.time_label(), "09:05");
        assert_eq!(
            Stamp::from_ymd(2026, 11, 16).unwrap().time_label(),
            "all day"
        );
    }

    #[test]
    fn a_lead_can_push_a_fire_time_over_midnight() {
        let start = Stamp::from_ymd(2026, 11, 17).unwrap().with_time(0, 10);
        let mut entry = Entry::event("Early", start, None);
        entry.lead_minutes = Some(30);
        let fire = entry.notify_stamp(start.day).unwrap();
        assert_eq!(fire.day, start.day - 1);
        assert_eq!(fire.time_label(), "23:40");
    }

    #[test]
    fn a_whole_day_event_covers_its_days_and_a_timed_one_only_its_start() {
        let monday = Stamp::from_ymd(2026, 11, 16).unwrap();
        let wednesday = Stamp::from_ymd(2026, 11, 18).unwrap();
        let mut all_day = Entry::event("Trip", monday, Some(wednesday));
        all_day.start.minute = None;
        assert!(!all_day.occurs_on(monday.day - 1));
        assert!(all_day.occurs_on(monday.day));
        assert!(all_day.occurs_on(monday.day + 1));
        assert!(!all_day.occurs_on(wednesday.day));

        let timed = Entry::event("Standup", monday.with_time(9, 0), None);
        assert!(timed.occurs_on(monday.day));
        assert!(!timed.occurs_on(monday.day + 1));
    }

    #[test]
    fn a_daily_rule_counts_the_day_it_starts() {
        let base = Stamp::from_ymd(2026, 11, 16).unwrap();
        let rule = Rule {
            count: Some(3),
            ..Rule::every(Freq::Daily)
        };
        let entry = Entry {
            rule: Some(rule),
            ..Entry::event("Pill", base, None)
        };
        assert!(entry.occurs_on(base.day));
        assert!(entry.occurs_on(base.day + 1));
        assert!(entry.occurs_on(base.day + 2));
        assert!(!entry.occurs_on(base.day + 3));
        assert!(!entry.occurs_on(base.day - 1));
    }

    #[test]
    fn an_interval_skips_whole_weeks() {
        let base = Stamp::from_ymd(2026, 11, 16).unwrap();
        let rule = Rule {
            interval: 2,
            ..Rule::every(Freq::Weekly)
        };
        assert!(rule.matches(base.day, base.day));
        assert!(!rule.matches(base.day, base.day + 7));
        assert!(rule.matches(base.day, base.day + 14));
        // Same weekday, wrong interval - a Tuesday is never the answer.
        assert!(!rule.matches(base.day, base.day + 15));
    }

    #[test]
    fn a_monthly_rule_skips_months_without_its_day() {
        let base = Stamp::from_ymd(2026, 1, 31).unwrap();
        let rule = Rule::every(Freq::Monthly);
        assert!(rule.matches(base.day, base.day));
        // February has no 31st, so the rule simply does not fire there.
        let march = Stamp::from_ymd(2026, 3, 31).unwrap();
        assert!(rule.matches(base.day, march.day));
        let february = Stamp::from_ymd(2026, 2, 28).unwrap();
        assert!(!rule.matches(base.day, february.day));
    }

    #[test]
    fn a_yearly_rule_only_fires_on_its_day() {
        let base = Stamp::from_ymd(2026, 3, 4).unwrap();
        let rule = Rule::every(Freq::Yearly);
        assert!(rule.matches(base.day, Stamp::from_ymd(2027, 3, 4).unwrap().day));
        assert!(!rule.matches(base.day, Stamp::from_ymd(2027, 3, 5).unwrap().day));
    }

    #[test]
    fn an_until_date_ends_the_rule() {
        let base = Stamp::from_ymd(2026, 11, 16).unwrap();
        let until = Stamp::from_ymd(2026, 11, 18).unwrap();
        let rule = Rule {
            until: Some(until),
            ..Rule::every(Freq::Daily)
        };
        assert!(rule.matches(base.day, until.day));
        assert!(!rule.matches(base.day, until.day + 1));
    }

    #[test]
    fn a_day_is_sorted_with_all_day_first() {
        let day = Stamp::from_ymd(2026, 11, 16).unwrap().day;
        let all_day = Entry::event("Birthday", Stamp::new(day, None), None);
        let nine = Entry::event("Standup", Stamp::new(day, Some(540)), None);
        let seven = Entry::event("Run", Stamp::new(day, Some(420)), None);
        let entries = [nine.clone(), all_day.clone(), seven.clone()];
        let sorted = sorted_for_day(entries.iter(), day);
        assert_eq!(
            sorted
                .iter()
                .map(|entry| entry.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Birthday", "Run", "Standup"]
        );
        // An agenda for another day is empty, not "everything".
        assert!(sorted_for_day(entries.iter(), day + 1).is_empty());
    }
}
