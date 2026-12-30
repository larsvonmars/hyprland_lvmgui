//! iCalendar in, iCalendar out.
//!
//! The calendar's own file is an ICS file, and so is every feed it subscribes
//! to, so there is exactly one format to understand on the way in and one to
//! write on the way out. What is supported is the subset a desktop calendar
//! needs: `VEVENT` with `DTSTART`/`DTEND`/`SUMMARY`/`DESCRIPTION`/`LOCATION`/
//! `RRULE`/`VALARM`, and `VTODO` with `DUE`/`STATUS`.
//!
//! The three things that are easy to get wrong and are tested below:
//!
//! - **line folding** - long properties are split over lines that begin with a
//!   space, and a parser that ignores that reads half a summary;
//! - **text escaping** - `\,`, `\;`, `\\` and `\n` inside a value;
//! - **`VALUE=DATE`** - an all-day entry is a date, not midnight, and a
//!   parser that treats it as midnight puts a birthday at 00:00 and fires a
//!   reminder for it at 23:45 the night before.
//!
//! A `TZID` is deliberately ignored: times with one are read as this machine's
//! wall-clock time (the same thing a floating time means). A `Z` time is UTC
//! and is converted to local, because that one has no ambiguity about it.
//! `VTIMEZONE` blocks are skipped whole. `RRULE` honours `FREQ`, `INTERVAL`,
//! `COUNT` and `UNTIL`; anything else (`BYDAY`, `BYMONTHDAY`, …) is left to
//! [`crate::calendar::entry::Rule`], which repeats on the entry's own day.

use gtk::glib;

use super::entry::{Entry, Freq, Kind, Rule, Stamp};

/// Read every event and reminder in a calendar.
pub fn parse(text: &str) -> Vec<Entry> {
    parse_origin(text, "import")
}

/// Read a calendar, naming the entries that arrive without a `UID`.
///
/// A feed is allowed to omit one; a store that used the missing UID as its key
/// would then treat every entry as the same row. The origin (a feed's name) and
/// the entry's position in the file are a stable stand-in for it.
pub fn parse_origin(text: &str, origin: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (kind, index, lines) in components(&unfold(text)) {
        if let Some(entry) = build(lines, kind, origin, index) {
            entries.push(entry);
        }
    }
    entries
}

/// Write entries as a complete calendar.
pub fn write(entries: &[Entry]) -> String {
    let mut out = String::new();
    line(&mut out, "BEGIN:VCALENDAR");
    line(&mut out, "VERSION:2.0");
    line(&mut out, "PRODID:-//hypr-osd//calendar//EN");
    line(&mut out, "CALSCALE:GREGORIAN");
    for (index, entry) in entries.iter().enumerate() {
        let uid = if entry.uid.trim().is_empty() {
            format!("hypr-osd-{index}@local")
        } else {
            entry.uid.clone()
        };
        let stamp = now_stamp();
        match entry.kind {
            Kind::Event => {
                line(&mut out, "BEGIN:VEVENT");
                line(&mut out, &format!("UID:{uid}"));
                line(&mut out, &format!("DTSTAMP:{stamp}"));
                line(&mut out, &date_property("DTSTART", entry.start));
                if let Some(end) = entry.end {
                    line(&mut out, &date_property("DTEND", end));
                }
                line(&mut out, &format!("SUMMARY:{}", escape(&entry.title)));
                if !entry.description.trim().is_empty() {
                    line(
                        &mut out,
                        &format!("DESCRIPTION:{}", escape(&entry.description)),
                    );
                }
                if !entry.location.trim().is_empty() {
                    line(&mut out, &format!("LOCATION:{}", escape(&entry.location)));
                }
                if let Some(rule) = entry.rule {
                    line(&mut out, &format!("RRULE:{}", rule_property(rule)));
                }
                alarm(&mut out, entry);
                line(&mut out, "END:VEVENT");
            }
            Kind::Reminder => {
                line(&mut out, "BEGIN:VTODO");
                line(&mut out, &format!("UID:{uid}"));
                line(&mut out, &format!("DTSTAMP:{stamp}"));
                line(&mut out, &date_property("DUE", entry.start));
                line(&mut out, &format!("SUMMARY:{}", escape(&entry.title)));
                if !entry.description.trim().is_empty() {
                    line(
                        &mut out,
                        &format!("DESCRIPTION:{}", escape(&entry.description)),
                    );
                }
                line(
                    &mut out,
                    &format!(
                        "STATUS:{}",
                        if entry.done {
                            "COMPLETED"
                        } else {
                            "NEEDS-ACTION"
                        }
                    ),
                );
                if let Some(rule) = entry.rule {
                    line(&mut out, &format!("RRULE:{}", rule_property(rule)));
                }
                if let Some(lead) = entry.lead_minutes.filter(|lead| *lead != 0) {
                    line(&mut out, &format!("X-HYPR-OSD-LEAD:{lead}"));
                }
                alarm(&mut out, entry);
                line(&mut out, "END:VTODO");
            }
        }
    }
    line(&mut out, "END:VCALENDAR");
    out
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Undo iCalendar line folding: a line that begins with a space or a tab is the
/// continuation of the line before it.
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        if let Some(rest) = raw.strip_prefix(' ').or_else(|| raw.strip_prefix('\t')) {
            if let Some(last) = lines.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        lines.push(raw.to_string());
    }
    lines
}

/// The top-level components that hold entries - `VEVENT` and `VTODO` - each as
/// its kind and the block of lines between its `BEGIN` and its `END`.
///
/// A `VTIMEZONE` is skipped *whole*, including the `BEGIN:DAYLIGHT` and
/// `BEGIN:STANDARD` blocks inside it: they are components of their own and must
/// not be mistaken for entries.
fn components(lines: &[String]) -> Vec<(Kind, usize, Vec<String>)> {
    let mut found = Vec::new();
    let mut current: Option<(Kind, usize, Vec<String>)> = None;
    let mut skipping = false;
    let mut depth = 0usize;
    for line in lines {
        let (name, value) = split_property(line);
        match (name.as_str(), value.as_str()) {
            ("BEGIN", "VTIMEZONE") => {
                skipping = true;
                depth = 1;
            }
            ("BEGIN", _) if skipping => depth += 1,
            ("END", _) if skipping => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    skipping = false;
                }
            }
            ("BEGIN", "VEVENT") if !skipping => {
                current = Some((Kind::Event, found.len(), Vec::new()));
            }
            ("BEGIN", "VTODO") if !skipping => {
                current = Some((Kind::Reminder, found.len(), Vec::new()));
            }
            ("END", "VEVENT") | ("END", "VTODO") => {
                if let Some(block) = current.take() {
                    found.push(block);
                }
            }
            _ => {
                if !skipping {
                    if let Some((_, _, block)) = current.as_mut() {
                        block.push(line.clone());
                    }
                }
            }
        }
    }
    found
}

/// Build one entry out of one component's lines, or `None` for a block with no
/// start (a broken `VEVENT` is not worth inventing a date for).
fn build(lines: Vec<String>, kind: Kind, origin: &str, index: usize) -> Option<Entry> {
    let mut uid = String::new();
    let mut title = String::new();
    let mut description = String::new();
    let mut location = String::new();
    let mut start = None;
    let mut end = None;
    let mut rule = None;
    let mut lead = None;
    let mut done = false;
    let mut in_alarm = false;

    for line in &lines {
        let (name, value) = split_property(line);
        let name = name
            .rsplit_once('.')
            .map(|(_, name)| name)
            .unwrap_or(name.as_str())
            .to_ascii_uppercase();
        match name.as_str() {
            "BEGIN" if value == "VALARM" => in_alarm = true,
            "END" if value == "VALARM" => in_alarm = false,
            "TRIGGER" if in_alarm => {
                if lead.is_none() {
                    lead = parse_lead(&value);
                }
            }
            "UID" if !in_alarm => uid = unescape(&value),
            "SUMMARY" if !in_alarm => title = unescape(&value),
            "DESCRIPTION" if !in_alarm => description = unescape(&value),
            "LOCATION" if !in_alarm => location = unescape(&value),
            "DTSTART" if !in_alarm => start = parse_stamp(&value),
            "DTEND" if !in_alarm => end = parse_stamp(&value),
            "DUE" if !in_alarm => start = parse_stamp(&value),
            "RRULE" if !in_alarm => rule = parse_rule(&value),
            "STATUS" if !in_alarm => done = value.eq_ignore_ascii_case("COMPLETED"),
            "X-HYPR-OSD-LEAD" if !in_alarm => {
                lead = value.trim().parse().ok().or(lead);
            }
            _ => {}
        }
    }

    let start = start?;
    let uid = if uid.trim().is_empty() {
        format!("{origin}-{index}@hypr-osd")
    } else {
        uid
    };
    Some(Entry {
        uid,
        kind,
        title: if title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            title
        },
        description,
        location,
        start,
        end,
        rule,
        lead_minutes: lead,
        done: done && kind == Kind::Reminder,
        feed: None,
    })
}

/// Split `NAME;PARAM=VALUE:value` into the name (uppercased, group prefix
/// removed) and the value.
fn split_property(line: &str) -> (String, String) {
    // The first `:` that is not inside a quoted parameter value. A quoted
    // `TZID="Europe/Zurich"` has no colon in it, but a quoted time reader may,
    // so the scan is honest rather than a `split_once`.
    let mut quoted = false;
    let mut colon = None;
    for (index, character) in line.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let (head, value) = match colon {
        Some(index) => (&line[..index], line[index + 1..].to_string()),
        None => (line, String::new()),
    };
    let name = head.split(';').next().unwrap_or_default().trim();
    // A group prefix (`item1.SUMMARY`) is allowed and means nothing here.
    let name = name.rsplit('.').next().unwrap_or(name);
    (name.to_ascii_uppercase(), value)
}

/// `20261116`, `20261116T090000` or `20261116T090000Z` → a stamp in local time.
fn parse_stamp(value: &str) -> Option<Stamp> {
    let value = value.trim();
    if value.len() < 8 {
        return None;
    }
    let year: i32 = value.get(0..4)?.parse().ok()?;
    let month: u32 = value.get(4..6)?.parse().ok()?;
    let day: u32 = value.get(6..8)?.parse().ok()?;
    let date = Stamp::from_ymd(year, month, day)?;
    if value.len() == 8 {
        return Some(date);
    }
    if value.as_bytes().get(8) != Some(&b'T') {
        return None;
    }
    let hour: u16 = value.get(9..11)?.parse().ok()?;
    let minute: u16 = value.get(11..13)?.parse().ok()?;
    let second: u16 = value
        .get(13..15)
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let stamp = date.with_time(hour, minute);
    if value.ends_with('Z') {
        // UTC: ask GLib, which owns the timezone database. The fallback is the
        // wall-clock reading, which is a better answer than dropping the entry.
        let local = glib::DateTime::from_utc(
            year,
            month as i32,
            day as i32,
            hour as i32,
            minute as i32,
            f64::from(second),
        )
        .and_then(|time| time.to_local())
        .ok();
        return match local {
            Some(time) => {
                Stamp::from_ymd(time.year(), time.month() as u32, time.day_of_month() as u32)
                    .map(|date| date.with_time(time.hour() as u16, time.minute() as u16))
            }
            None => Some(stamp),
        };
    }
    Some(stamp)
}

fn parse_rule(value: &str) -> Option<Rule> {
    let mut freq = None;
    let mut interval = 1;
    let mut count = None;
    let mut until = None;
    for part in value.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match key.trim().to_ascii_uppercase().as_str() {
            "FREQ" => freq = Freq::parse(value),
            "INTERVAL" => interval = value.trim().parse::<u32>().unwrap_or(1).max(1),
            "COUNT" => count = value.trim().parse().ok(),
            "UNTIL" => until = parse_stamp(value),
            // Everything else (BYDAY, BYMONTHDAY, WKST, …) is ignored on
            // purpose - see the module comment.
            _ => {}
        }
    }
    Some(Rule {
        freq: freq?,
        interval,
        count,
        until,
    })
}

/// `-PT15M` → 15 minutes before, `-P1D` → one day before. A trigger that is a
/// *positive* duration (an alarm after the start) is not a reminder lead.
fn parse_lead(value: &str) -> Option<i32> {
    let value = value.trim();
    let (sign, body) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    if !body.starts_with('P') {
        return None;
    }
    let mut minutes = 0i64;
    let mut number = String::new();
    let mut in_time = false;
    for character in body.chars() {
        match character {
            'P' => {}
            'T' => in_time = true,
            'W' => {
                minutes += number.parse::<i64>().ok()? * 7 * 24 * 60;
                number.clear();
            }
            'D' => {
                minutes += number.parse::<i64>().ok()? * 24 * 60;
                number.clear();
            }
            'H' if in_time => {
                minutes += number.parse::<i64>().ok()? * 60;
                number.clear();
            }
            'M' if in_time => {
                minutes += number.parse::<i64>().ok()?;
                number.clear();
            }
            'S' if in_time => {
                number.clear();
            }
            digit if digit.is_ascii_digit() => number.push(digit),
            _ => return None,
        }
    }
    if minutes == 0 {
        return None;
    }
    // A negative trigger is "before the start", which is what a lead is.
    (sign < 0).then_some(minutes as i32)
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

fn line(out: &mut String, text: &str) {
    // Fold at 74 characters: a continuation line begins with a space, and the
    // budget leaves room for that space inside the 75 an iCalendar line may use.
    let mut first = true;
    let mut rest = text;
    loop {
        let budget = if first { 74 } else { 73 };
        if rest.chars().count() <= budget {
            if !first {
                out.push(' ');
            }
            out.push_str(rest);
            out.push_str("\r\n");
            break;
        }
        let split = rest
            .char_indices()
            .nth(budget)
            .map(|(index, _)| index)
            .unwrap_or(rest.len());
        let (head, tail) = rest.split_at(split);
        if !first {
            out.push(' ');
        }
        out.push_str(head);
        out.push_str("\r\n");
        rest = tail;
        first = false;
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
}

fn date_property(name: &str, stamp: Stamp) -> String {
    match stamp.minute {
        None => {
            let (year, month, day) = stamp_date(stamp);
            format!("{name};VALUE=DATE:{year:04}{month:02}{day:02}")
        }
        Some(minute) => {
            let (year, month, day) = stamp_date(stamp);
            format!(
                "{name}:{year:04}{month:02}{day:02}T{:02}{:02}00",
                minute / 60,
                minute % 60
            )
        }
    }
}

fn stamp_date(stamp: Stamp) -> (i32, u32, u32) {
    // The civil conversion is private to `entry`, so go through the public
    // helpers instead of duplicating it here.
    let (year, month) = stamp.year_month();
    (year, month, stamp.day_of_month())
}

fn rule_property(rule: Rule) -> String {
    let mut text = format!("FREQ={}", rule.freq.as_ics());
    if rule.interval > 1 {
        text.push_str(&format!(";INTERVAL={}", rule.interval));
    }
    if let Some(count) = rule.count {
        text.push_str(&format!(";COUNT={count}"));
    }
    if let Some(until) = rule.until {
        let (year, month, day) = stamp_date(until);
        text.push_str(&format!(";UNTIL={year:04}{month:02}{day:02}"));
    }
    text
}

fn alarm(out: &mut String, entry: &Entry) {
    let Some(lead) = entry.lead_minutes.filter(|lead| *lead > 0) else {
        return;
    };
    line(out, "BEGIN:VALARM");
    line(out, &format!("TRIGGER:-PT{lead}M"));
    line(out, "ACTION:DISPLAY");
    line(out, &format!("DESCRIPTION:{}", escape(&entry.title)));
    line(out, "END:VALARM");
}

fn now_stamp() -> String {
    glib::DateTime::now_utc()
        .ok()
        .and_then(|now| now.format("%Y%m%dT%H%M%SZ").ok())
        .map(|text| text.to_string())
        .unwrap_or_else(|| "19700101T000000Z".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STANDUP: &str = "\
BEGIN:VCALENDAR\r
VERSION:2.0\r
PRODID:-//test//EN\r
BEGIN:VEVENT\r
UID:standup-1@test\r
DTSTAMP:20261101T090000Z\r
DTSTART:20261116T090000\r
DTEND:20261116T094500\r
SUMMARY:Daily stand-up\r
LOCATION:Room 2\r
RRULE:FREQ=WEEKLY;INTERVAL=1;COUNT=10\r
BEGIN:VALARM\r
TRIGGER:-PT15M\r
ACTION:DISPLAY\r
DESCRIPTION:Stand-up\r
END:VALARM\r
END:VEVENT\r
END:VCALENDAR\r
";

    #[test]
    fn a_plain_event_is_read_whole() {
        let entries = parse(STANDUP);
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.uid, "standup-1@test");
        assert_eq!(entry.kind, Kind::Event);
        assert_eq!(entry.title, "Daily stand-up");
        assert_eq!(entry.location, "Room 2");
        assert_eq!(entry.start.iso_date(), "2026-11-16");
        assert_eq!(entry.start.time_label(), "09:00");
        assert_eq!(entry.end.unwrap().time_label(), "09:45");
        assert_eq!(entry.lead_minutes, Some(15));
        let rule = entry.rule.unwrap();
        assert_eq!(rule.freq, Freq::Weekly);
        assert_eq!(rule.count, Some(10));
    }

    #[test]
    fn a_folded_line_is_one_value() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x@test\n\
                    DTSTART:20261116T090000\n\
                    SUMMARY:A very long summary that is \r\n folded\n\
                    END:VEVENT\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(entries[0].title, "A very long summary that is folded");
    }

    #[test]
    fn an_all_day_entry_is_a_date_not_midnight() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x@test\n\
                    DTSTART;VALUE=DATE:20261116\nDTEND;VALUE=DATE:20261117\n\
                    SUMMARY:Birthday\nEND:VEVENT\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(entries[0].start.minute, None);
        assert_eq!(entries[0].start.day_of_month(), 16);
    }

    #[test]
    fn the_text_escapes_come_back_out() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x@test\n\
                    DTSTART:20261116T090000\n\
                    SUMMARY:Lunch\\, then a walk\\; maybe\n\
                    DESCRIPTION:Line one\\nLine two\\\\done\n\
                    END:VEVENT\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(entries[0].title, "Lunch, then a walk; maybe");
        assert_eq!(entries[0].description, "Line one\nLine two\\done");
    }

    #[test]
    fn a_vtodo_is_a_reminder_with_its_due_date() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:todo-1@test\n\
                    DUE:20261116T180000\nSUMMARY:Water the plants\n\
                    STATUS:NEEDS-ACTION\nX-HYPR-OSD-LEAD:10\n\
                    END:VTODO\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, Kind::Reminder);
        assert_eq!(entries[0].title, "Water the plants");
        assert_eq!(entries[0].start.time_label(), "18:00");
        assert_eq!(entries[0].lead_minutes, Some(10));
        assert!(!entries[0].done);
    }

    #[test]
    fn a_vtimezone_is_skipped_whole() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nTZID:Europe/Zurich\n\
                    BEGIN:STANDARD\nDTSTART:19701025T030000\nTZOFFSETFROM:+0200\n\
                    TZOFFSETTO:+0100\nEND:STANDARD\nEND:VTIMEZONE\n\
                    BEGIN:VEVENT\nUID:x@test\nDTSTART:20261116T090000\nSUMMARY:Real\n\
                    END:VEVENT\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Real");
    }

    #[test]
    fn an_entry_without_a_uid_gets_a_stable_one() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261116T090000\n\
                    SUMMARY:No uid\nEND:VEVENT\nEND:VCALENDAR\n";
        let entries = parse_origin(text, "work");
        assert_eq!(entries[0].uid, "work-0@hypr-osd");
    }

    #[test]
    fn a_negative_trigger_is_a_lead_and_a_positive_one_is_not() {
        assert_eq!(parse_lead("-PT15M"), Some(15));
        assert_eq!(parse_lead("-PT1H30M"), Some(90));
        assert_eq!(parse_lead("-P1D"), Some(1440));
        assert_eq!(parse_lead("PT15M"), None);
        assert_eq!(parse_lead("20261116T090000Z"), None);
    }

    #[test]
    fn what_is_written_can_be_read_back() {
        let start = Stamp::from_ymd(2026, 11, 16).unwrap().with_time(9, 0);
        let end = start.at_minutes(60);
        let mut event = Entry::event("Stand-up", start, Some(end));
        event.uid = "event-1@local".to_string();
        event.description = "with, commas; and\nnewlines".to_string();
        event.location = "Room 2".to_string();
        event.rule = Some(Rule {
            count: Some(4),
            ..Rule::every(Freq::Weekly)
        });
        event.lead_minutes = Some(10);

        let mut reminder = Entry::reminder(
            "Water the plants",
            Stamp::from_ymd(2026, 11, 16).unwrap().with_time(18, 0),
        );
        reminder.uid = "todo-1@local".to_string();
        reminder.done = true;

        let written = write(&[event.clone(), reminder.clone()]);
        let read = parse(&written);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], event);
        assert_eq!(read[1], reminder);
    }

    #[test]
    fn a_written_line_is_folded() {
        let mut event = Entry::event(
            "A summary long enough to need folding, because iCalendar lines end at seventy-five characters",
            Stamp::from_ymd(2026, 11, 16).unwrap(),
            None,
        );
        event.uid = "fold@local".to_string();
        let written = write(&[event.clone()]);
        assert!(written.lines().all(|line| line.chars().count() <= 75));
        // …and the fold is undone on the way back in.
        let read = parse(&written);
        assert_eq!(read[0].title, event.title);
    }

    #[test]
    fn a_utc_time_is_converted_to_local() {
        // Ask GLib what the local wall clock says about that instant, so the
        // test is true whatever timezone it runs in.
        let instant = glib::DateTime::from_utc(2026, 11, 16, 9, 0, 0.0)
            .unwrap()
            .to_local()
            .unwrap();
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x@test\n\
                    DTSTART:20261116T090000Z\nSUMMARY:UTC\nEND:VEVENT\nEND:VCALENDAR\n";
        let entries = parse(text);
        assert_eq!(
            entries[0].start,
            Stamp::from_ymd(
                instant.year(),
                instant.month() as u32,
                instant.day_of_month() as u32
            )
            .unwrap()
            .with_time(instant.hour() as u16, instant.minute() as u16)
        );
    }
}
