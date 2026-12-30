//! The clipboard history: what was copied, kept in one file.
//!
//! Wayland has no clipboard *history*. The selection belongs to the program that
//! offered it, and the moment another program claims it the old one is gone - so
//! a history is something somebody has to keep on purpose. `cliphist` is the
//! usual answer, and it is another package to install, another daemon to run and
//! another file format to read; this module is the collection's own, built on
//! what is already here: `wl-clipboard`.
//!
//! The watching is `wl-paste`'s. `wl-paste --type text --watch CMD` runs `CMD`
//! once per clipboard change with the new selection on its **stdin**, so the
//! history needs no polling, no Wayland client of our own and no socket: the
//! island starts that watcher, and the command it names is this same binary with
//! [`STORE_VERB`] as its verb - a short-lived process that reads stdin and
//! appends one line ([`store_from_stdin`]). It has to answer *before* GTK
//! exists, which is why the island calls it at the top of `main` rather than
//! through the single-instance verbs (a forwarded verb would hand the text to
//! the daemon's stdin, which belongs to somebody else).
//!
//! The file is JSON lines, one copy per line, oldest first:
//!
//! ```text
//! {"id":1763555142123456789,"at":1763555142,"t":"https://lucide.dev"}
//! {"id":1763555180123456789,"at":1763555180,"t":"echo hi","p":true}
//! ```
//!
//! JSON rather than a separator character because clipboard text is arbitrary:
//! it holds newlines, NULs are not allowed in JSON strings either way, and every
//! other separator is a character somebody will copy. A **pinned** copy carries
//! `"p":true` and is never trimmed away; everything else lives until the file
//! holds [`Store::limit`] of them and a new one pushes the oldest out.
//!
//! Duplicates are collapsed when the file is read: the newest copy of a text is
//! the one that is shown, and any pin attached to an older copy moves with it.
//! Copying something twice should promote it, not fill the list with itself.
//!
//! What makes the tray "smart" is [`Kind`]: the text is classified once, when it
//! is drawn, so a link, an e-mail address, a colour, a path or a snippet of code
//! wears its own mark instead of every row looking like a paragraph. It is a
//! guess about *words*, which is why it is small and local: a wrong guess costs a
//! wrong icon and nothing else.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config;
use crate::icons::names;
use crate::notify::{age_text, now_seconds};

/// The verb that turns this binary into "append what is on my stdin".
///
/// `wl-paste --watch` runs a program it is given; that program is the element
/// that started the watcher, invoked with this verb - see the module comment.
pub const STORE_VERB: &str = "clipboard-store";

/// The directory under `~/.config/hypr-osd` the history lives in. A directory
/// rather than a bare file because it is the element's own corner of the config
/// dir, like `calendar/`, and because a future image history would need a second
/// file rather than a second scheme.
const DIR: &str = "clipboard";

/// The file itself, one JSON object per line, oldest first.
const FILE: &str = "history.jsonl";

/// How much text one copy may hold. A copied file or a whole document is not
/// what a tray is for, and the limit is what keeps the file small enough to read
/// on every change instead of watching its size: anything bigger is not stored -
/// silently changing what a paste does would be worse than not offering it.
pub const MAX_BYTES: usize = 32 * 1024;

/// How many copies the history keeps when the config says nothing.
pub const DEFAULT_LIMIT: usize = 40;

/// How much of an entry a row in the tray shows, in characters.
const PREVIEW_CHARS: usize = 160;

/// How much of an entry its tooltip shows, in characters - enough to recognise
/// a snippet without building a label the size of the whole thing.
const TOOLTIP_CHARS: usize = 600;

// ---------------------------------------------------------------------------
// What a copy is
// ---------------------------------------------------------------------------

/// What kind of thing was copied.
///
/// The guess is made from the text alone and is deliberately shallow: the point
/// is a mark beside the row and a word under it, not a parser. A URL is a link,
/// a single `user@host.tld` is an e-mail address, `#34c3ff` is a colour, a bare
/// number is a number, `/usr/bin/wl-copy` is a path, code punctuation means code
/// - and everything else is text, which is never wrong for long.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Link,
    Email,
    Colour,
    Number,
    Path,
    Code,
    Text,
}

impl Kind {
    pub fn of(text: &str) -> Kind {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Kind::Text;
        }
        let single_line = !trimmed.contains('\n');
        if single_line {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("www.")
            {
                return Kind::Link;
            }
            if is_email(trimmed) {
                return Kind::Email;
            }
            if is_colour(trimmed) {
                return Kind::Colour;
            }
            if is_number(trimmed) {
                return Kind::Number;
            }
            // A path is a slash-led *token*: a sentence that happens to start
            // with a slash stays text.
            if (trimmed.starts_with('/')
                || trimmed.starts_with("~/")
                || trimmed.starts_with("file://"))
                && !trimmed.contains(char::is_whitespace)
            {
                return Kind::Path;
            }
        }
        if looks_like_code(trimmed) {
            return Kind::Code;
        }
        Kind::Text
    }

    /// The word a row calls this kind by.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Link => "link",
            Kind::Email => "e-mail",
            Kind::Colour => "colour",
            Kind::Number => "number",
            Kind::Path => "path",
            Kind::Code => "code",
            Kind::Text => "text",
        }
    }

    /// The drawing that goes with it - one of the bundled Lucide icons, so the
    /// mark is a drawing in the row's colour rather than a character in a font.
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Link => names::LINK,
            Kind::Email => names::GLOBE,
            // A colour has no drawing of its own in the bundle; the sun is what
            // the palette uses for "something about colour" (the brightness
            // pill), and it reads as a swatch at 14px.
            Kind::Colour => names::BRIGHTNESS,
            Kind::Number => names::CPU,
            Kind::Path => names::FOLDER,
            Kind::Code => names::TERMINAL,
            Kind::Text => names::CLIPBOARD,
        }
    }
}

/// One copy: what it said, when, and whether it was pinned.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Stable within the file (nanoseconds since the epoch at the time of the
    /// copy), and what a verb or a row names when it means *this* one.
    pub id: u64,
    /// When it was copied, in seconds since the epoch - the unit
    /// [`crate::notify`]'s ages are written in.
    pub at: u64,
    pub text: String,
    /// A pinned copy is never trimmed out of the history and survives
    /// [`Store::clear`].
    pub pinned: bool,
}

impl Entry {
    pub fn kind(&self) -> Kind {
        Kind::of(&self.text)
    }

    /// The one line a row shows: whitespace collapsed (a copied paragraph must
    /// not make a row as tall as the page), trailing blank lines dropped, and the
    /// rest cut with an ellipsis rather than mid-word.
    pub fn preview(&self) -> String {
        let collapsed = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut preview: String = collapsed.chars().take(PREVIEW_CHARS).collect();
        if collapsed.chars().count() > PREVIEW_CHARS {
            preview.push('…');
        }
        preview
    }

    /// How the copy is described under its preview: the kind of thing it is, how
    /// big it is, and how long ago - `text · 3 lines · 5 min`.
    pub fn meta(&self, now: u64) -> String {
        format!(
            "{} · {} · {}",
            self.kind().word(),
            self.size(),
            self.age(now)
        )
    }

    pub fn age(&self, now: u64) -> String {
        age_text(now.saturating_sub(self.at))
    }

    /// Characters and lines - the cheap way to say "this is a snippet" without
    /// quoting it. One line is described by its length, because "1 line" says
    /// nothing about why the row is short.
    pub fn size(&self) -> String {
        let characters = self.text.chars().count();
        let lines = self
            .text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        if lines > 1 {
            format!("{lines} lines")
        } else {
            format!("{characters} characters")
        }
    }

    /// The whole copy, for a tooltip: a row shows one line, and the row's own
    /// hover is the only place the rest fits.
    pub fn tooltip(&self) -> String {
        let mut text: String = self.text.chars().take(TOOLTIP_CHARS).collect();
        if self.text.chars().count() > TOOLTIP_CHARS {
            text.push('…');
        }
        if self.pinned {
            text.push_str("\n\nPinned");
        }
        text
    }

    fn to_json(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "id": self.id,
            "at": self.at,
            "t": self.text,
        });
        if self.pinned {
            value["p"] = serde_json::Value::Bool(true);
        }
        value
    }

    fn from_json(value: &serde_json::Value) -> Option<Entry> {
        let text = value.get("t")?.as_str()?.to_string();
        Some(Entry {
            // A record without the two numbers is still a copy worth keeping; the
            // age then reads as "now" instead of losing the entry.
            id: value
                .get("id")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            at: value
                .get("at")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            pinned: value
                .get("p")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            text,
        })
    }
}

fn is_email(text: &str) -> bool {
    if text.contains(char::is_whitespace) {
        return false;
    }
    let Some((user, host)) = text.split_once('@') else {
        return false;
    };
    if user.is_empty() || host.is_empty() || host.contains('@') {
        return false;
    }
    // A domain with a dot and a plausible tail - so `@media` in a CSS snippet is
    // not read as an address.
    let Some((name, tail)) = host.rsplit_once('.') else {
        return false;
    };
    !name.is_empty() && tail.len() >= 2 && tail.chars().all(|c| c.is_ascii_alphabetic())
}

fn is_colour(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix('#') {
        return matches!(hex.chars().count(), 3 | 4 | 6 | 8)
            && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    lower.starts_with("rgb(") || lower.starts_with("rgba(") || lower.starts_with("hsl(")
}

fn is_number(text: &str) -> bool {
    let digits = text.strip_suffix('%').unwrap_or(text);
    !digits.is_empty() && digits.parse::<f64>().is_ok()
}

/// Code, judged by punctuation prose does not carry: an arrow, a call, a shell
/// shebang, a brace pair. A shopping list stays a shopping list.
fn looks_like_code(text: &str) -> bool {
    ["=>", "->", "fn ", "def ", "#!/", "();", "});", "`"]
        .iter()
        .any(|mark| text.contains(mark))
        || (text.contains('{') && text.contains('}'))
        // A statement, not a sentence: prose does not end in a semicolon *and*
        // carry an assignment.
        || (text.trim_end().ends_with(';') && text.contains('='))
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

/// The history, as the tray reads it.
///
/// In memory and in file: [`Store::entries`] is newest first (the order the
/// tray draws), the file is oldest first (so an append is an append). Every
/// change writes the whole thing once - forty lines of JSON is not worth a
/// journal - and the write is a temp file and a rename, so a reader never sees
/// half a record.
pub struct Store {
    path: PathBuf,
    /// Newest first.
    entries: Vec<Entry>,
    /// How many *unpinned* copies are kept. Pinned ones are extra, which is what
    /// makes pinning mean something.
    limit: usize,
}

impl Store {
    pub fn open(limit: usize) -> Store {
        let mut store = Store {
            path: history_path(),
            entries: Vec::new(),
            limit: limit.max(1),
        };
        store.reload();
        // The directory has to exist before anybody can watch it: the island's
        // GIO monitor watches `clipboard/` (the store writes through a temp file
        // and a rename, which a directory monitor reports and a file monitor has
        // to be rebuilt for), and a monitor on a missing directory is an error and
        // no repaints. Writing the empty file once is cheaper than every caller
        // remembering.
        if !store.path.exists() {
            store.persist();
        }
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Read the file again - what a change made by somebody else (the watcher's
    /// store step, a verb in another process) needs before it shows. The file is
    /// also *trimmed* here, so a history written by a store process that was
    /// configured with a larger limit cannot grow the tray.
    pub fn reload(&mut self) {
        self.entries = read_entries(&self.path);
        if self.trim() {
            self.persist();
        }
    }

    /// Add a copy: promote a text that is already there, drop whitespace-only
    /// content and anything bigger than [`MAX_BYTES`], and keep the file at its
    /// limit. Answers whether anything changed, which is what tells a caller to
    /// repaint.
    pub fn add(&mut self, text: &str) -> bool {
        if text.trim().is_empty() || text.len() > MAX_BYTES {
            return false;
        }
        let now = now_seconds();
        // Copied again: the same text moves to the front with a fresh age, and a
        // pin it carries travels with it. This is the whole "smart" part of the
        // list staying short.
        if let Some(index) = self.entries.iter().position(|entry| entry.text == text) {
            let mut entry = self.entries.remove(index);
            entry.at = now;
            self.entries.insert(0, entry);
        } else {
            self.entries.insert(
                0,
                Entry {
                    id: next_id(),
                    at: now,
                    text: text.to_string(),
                    pinned: false,
                },
            );
        }
        self.trim();
        self.persist();
        true
    }

    /// Forget one copy. A pinned one can be forgotten too - the pin protects it
    /// from the limit, not from its own button.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        if self.entries.len() == before {
            return false;
        }
        self.persist();
        true
    }

    /// Empty the history, keeping what was pinned - "clear" is about the clutter,
    /// and a pin is the user saying this one is not clutter.
    pub fn clear(&mut self) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.pinned);
        if self.entries.len() == before {
            return false;
        }
        self.persist();
        true
    }

    pub fn set_pinned(&mut self, id: u64, on: bool) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.pinned == on {
            return false;
        }
        entry.pinned = on;
        self.persist();
        true
    }

    pub fn find(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// The rows the tray draws for a filter: anything matching `needle`
    /// case-insensitively, pinned first, and each group in the file's own order
    /// (newest first). An empty needle is every row.
    pub fn matches(&self, needle: &str) -> Vec<&Entry> {
        let needle = needle.trim().to_lowercase();
        let keep =
            |entry: &&Entry| needle.is_empty() || entry.text.to_lowercase().contains(&needle);
        let mut rows: Vec<&Entry> = self.entries.iter().filter(keep).collect();
        // Stable by construction: `sort_by_key` on a bool keeps the relative
        // order inside each group, which is the recency order the file has.
        rows.sort_by_key(|entry| !entry.pinned);
        rows
    }

    /// Put one copy back on the clipboard - a click on a row, or the
    /// `clip-copy` verb.
    pub fn copy(&self, id: u64) -> bool {
        match self.find(id) {
            Some(entry) => copy_text(&entry.text),
            None => false,
        }
    }

    /// Read the *live* selection and store it. Only for start-up and the
    /// `clip-capture` verb: this waits for `wl-paste`, which is fine for a
    /// tool that answers once and leaves, and the watcher is what covers the
    /// rest of the session.
    pub fn capture(&mut self) -> bool {
        let Some(text) = read_selection() else {
            return false;
        };
        self.add(&text)
    }

    /// Keep the newest `limit` unpinned copies and every pinned one. Answers
    /// whether anything was dropped.
    fn trim(&mut self) -> bool {
        let mut kept = 0usize;
        let before = self.entries.len();
        self.entries.retain(|entry| {
            if entry.pinned {
                return true;
            }
            kept += 1;
            kept <= self.limit
        });
        self.entries.len() != before
    }

    fn persist(&self) {
        if let Err(error) = write_entries(&self.path, &self.entries) {
            eprintln!("hypr-osd: cannot write {}: {error}", self.path.display());
        }
    }
}

/// Where the history file is: `~/.config/hypr-osd/clipboard/history.jsonl`.
pub fn history_path() -> PathBuf {
    config::dir().join(DIR).join(FILE)
}

/// A fresh id. Nanoseconds since the epoch: two copies in the same second (a
/// script copying in a loop) still name different rows, and it fits a `u64`
/// until the year 2554.
fn next_id() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0)
}

/// Read the file into a newest-first list, collapsing duplicates.
fn read_entries(path: &Path) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut newest_first: Vec<Entry> = Vec::new();
    // The file is oldest first (an append is what the watcher does), the tray is
    // newest first - so it is read backwards, and the *first* record of a text is
    // the copy that is shown.
    for line in text.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            // One unreadable line is one lost copy, not a lost history: the
            // watcher appends, so a half-written line is a possibility the rest
            // of the file should not pay for.
            continue;
        };
        let Some(entry) = Entry::from_json(&value) else {
            continue;
        };
        match newest_first.iter().position(|seen| seen.text == entry.text) {
            // The newer copy wins, and a pin on the older one is not lost - the
            // entry the tray shows is the same text.
            Some(index) => {
                if entry.pinned {
                    newest_first[index].pinned = true;
                }
            }
            None => newest_first.push(entry),
        }
    }
    newest_first
}

/// Write the whole history: oldest first, one JSON object per line, through a
/// temp file and a rename so a reader never sees half of it.
fn write_entries(path: &Path, newest_first: &[Entry]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("jsonl.tmp");
    {
        let mut file = fs::File::create(&temp)?;
        for entry in newest_first.iter().rev() {
            writeln!(file, "{}", entry.to_json())?;
        }
        // A history that is being written while the machine loses power is a
        // history of copies, not a ledger: the rename below is what matters, and
        // the data is flushed so the rename cannot publish an empty file.
        file.sync_data()?;
    }
    fs::rename(&temp, path)
}

// ---------------------------------------------------------------------------
// The clipboard itself
// ---------------------------------------------------------------------------

/// Put text on the clipboard.
///
/// `wl-copy` reads it from stdin and forks a child that keeps offering the
/// selection (so a card that closes can still be pasted from). Waiting for it is
/// therefore waiting for the *fork*, which is immediate - and the child is
/// reaped by GLib like every other command this collection starts.
pub fn copy_text(text: &str) -> bool {
    let spawned = Command::new("wl-copy")
        .arg("--type")
        .arg("text")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            eprintln!("hypr-osd: cannot run wl-copy: {error}");
            return false;
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).is_err() {
            return false;
        }
        // Closing stdin is what tells `wl-copy` the text is complete.
    }
    matches!(child.wait(), Ok(status) if status.success())
}

/// Read the selection once. `None` when there is no text on the clipboard (an
/// image, or nothing at all) or when `wl-clipboard` is not installed.
fn read_selection() -> Option<String> {
    let output = Command::new("wl-paste")
        // `--no-newline` so a copy does not gain a newline every time it is
        // stored and put back.
        .args(["--type", "text", "--no-newline"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

// ---------------------------------------------------------------------------
// The watcher
// ---------------------------------------------------------------------------

/// The `wl-paste --watch` process behind the history.
///
/// Started by the element that owns the tray (the island), for the session: a
/// daemon that dies (or is killed with `pkill`) leaves the history standing but
/// stops adding to it, which is why [`Watch::running`] is checked on the
/// heartbeat and the watcher restarted if it went away.
pub struct Watch {
    child: Option<Child>,
    /// The arguments to run again, kept so a restart does not have to guess.
    args: Vec<String>,
}

impl Watch {
    /// Start watching the clipboard, storing into the history `limit` keeps.
    ///
    /// `program` is normally this element's own executable: the store step is
    /// [`STORE_VERB`] on the same binary, so the collection needs no helper
    /// program of its own.
    pub fn start(program: &str, limit: usize) -> Watch {
        let mut watch = Watch {
            child: None,
            args: vec![
                "--type".to_string(),
                "text".to_string(),
                "--watch".to_string(),
                program.to_string(),
                STORE_VERB.to_string(),
                limit.to_string(),
            ],
        };
        watch.spawn();
        watch
    }

    /// Whether the watcher is still there. Also reaps it if it exited, so a
    /// restart cannot leave a zombie behind.
    pub fn running(&mut self) -> bool {
        let Some(child) = self.child.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                self.child = None;
                false
            }
        }
    }

    /// Start it again if it is not running - what the heartbeat calls. A
    /// `wl-clipboard` that is not installed is reported once, by the first
    /// attempt, and not retried into the log.
    pub fn revive(&mut self) -> bool {
        if self.running() {
            return true;
        }
        if !crate::hardware::installed("wl-paste") {
            return false;
        }
        self.spawn();
        self.running()
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn spawn(&mut self) {
        let spawned = Command::new("wl-paste")
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => self.child = Some(child),
            Err(error) => {
                eprintln!("hypr-osd: cannot run wl-paste: {error}");
                self.child = None;
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether this process was started as the watcher's store step.
///
/// Checked at the top of an element's `main`, before GTK and before the
/// single-instance app exists: the text is on *this* process's stdin, so it
/// cannot be a forwarded verb (see the module comment).
pub fn invoked_as_store() -> bool {
    std::env::args().nth(1).as_deref() == Some(STORE_VERB)
}

/// Read the new selection from stdin and append it - the whole of the store
/// step. Answers the process exit code: `0` stored (or deliberately not stored,
/// like an empty selection), `1` when stdin could not be read.
///
/// The limit is the watcher's third argument (`wl-paste --watch CMD VERB LIMIT`),
/// so the child trims exactly the way the element that started it would.
pub fn store_from_stdin() -> i32 {
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        return 1;
    }
    let limit = std::env::args()
        .nth(2)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_LIMIT);
    let mut store = Store::open(limit);
    store.add(&text);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_a_link_and_a_sentence_is_not() {
        assert_eq!(Kind::of("https://lucide.dev/icons"), Kind::Link);
        assert_eq!(Kind::of("  http://example.org  "), Kind::Link);
        assert_eq!(Kind::of("www.example.org"), Kind::Link);
        // A sentence that *contains* a link is prose.
        assert_eq!(
            Kind::of("see https://example.org for the answer"),
            Kind::Text
        );
    }

    #[test]
    fn an_address_is_an_address_and_a_mention_is_not() {
        assert_eq!(Kind::of("contact@larsschell.ch"), Kind::Email);
        // `@media` and `@Override` are not addresses: no local part, no domain.
        assert_eq!(Kind::of("@media (min-width: 40em) { }"), Kind::Code);
        assert_eq!(Kind::of("@Override"), Kind::Text);
        assert_eq!(Kind::of("hello @world.example"), Kind::Text);
    }

    #[test]
    fn colours_numbers_and_paths_are_told_apart() {
        assert_eq!(Kind::of("#34c3ff"), Kind::Colour);
        assert_eq!(Kind::of("#abc"), Kind::Colour);
        assert_eq!(Kind::of("rgba(0, 0, 0, 0.5)"), Kind::Colour);
        // Six hex-looking letters without the hash are a word.
        assert_eq!(Kind::of("abcdef"), Kind::Text);
        assert_eq!(Kind::of("42"), Kind::Number);
        assert_eq!(Kind::of("-3.5"), Kind::Number);
        assert_eq!(Kind::of("87%"), Kind::Number);
        assert_eq!(Kind::of("/usr/bin/wl-copy"), Kind::Path);
        assert_eq!(Kind::of("~/Bilder/Wallpapers/1022522.jpg"), Kind::Path);
        // A sentence that begins with a slash is a sentence.
        assert_eq!(Kind::of("/etc is where the config lives"), Kind::Text);
    }

    #[test]
    fn code_is_judged_by_punctuation_not_by_length() {
        assert_eq!(Kind::of("let x = |y| y + 1;"), Kind::Code);
        assert_eq!(
            Kind::of("fn main() {\n    println!(\"hi\");\n}"),
            Kind::Code
        );
        // A multi-line shopping list is still a list.
        assert_eq!(Kind::of("milk\neggs\nbread"), Kind::Text);
    }

    #[test]
    fn a_preview_is_one_line_and_bounded() {
        let entry = Entry {
            id: 1,
            at: 0,
            text: "  first\n\nsecond\tline  ".to_string(),
            pinned: false,
        };
        assert_eq!(entry.preview(), "first second line");
        let long = Entry {
            id: 2,
            at: 0,
            text: "x".repeat(PREVIEW_CHARS + 10),
            pinned: false,
        };
        assert_eq!(long.preview().chars().count(), PREVIEW_CHARS + 1);
        assert!(long.preview().ends_with('…'));
    }

    /// A store with a file of its own, so the tests never touch the real
    /// history (and can run beside a live island).
    fn temp_store(limit: usize, name: &str) -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("hypr-osd-clip-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(FILE);
        fs::remove_file(&path).ok();
        let mut store = Store {
            path,
            entries: Vec::new(),
            limit,
        };
        store.reload();
        (store, dir)
    }

    #[test]
    fn a_copy_lands_at_the_front_and_survives_a_reload() {
        let (mut store, dir) = temp_store(5, "front");
        assert!(store.add("first"));
        assert!(store.add("second"));
        assert_eq!(
            store
                .entries()
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            ["second", "first"]
        );
        // Another process (the watcher's store step) reads from the file.
        let mut again = Store {
            path: store.path().to_path_buf(),
            entries: Vec::new(),
            limit: 5,
        };
        again.reload();
        assert_eq!(again.entries().len(), 2);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn copying_the_same_text_promotes_it_instead_of_duplicating_it() {
        let (mut store, dir) = temp_store(5, "promote");
        store.add("a");
        store.add("b");
        assert!(store.add("a"));
        assert_eq!(
            store
                .entries()
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_limit_keeps_the_newest_and_never_drops_a_pin() {
        let (mut store, dir) = temp_store(2, "limit");
        store.add("keep me");
        let pinned = store.entries()[0].id;
        assert!(store.set_pinned(pinned, true));
        store.add("second");
        store.add("third");
        store.add("fourth");
        // Two unpinned plus the pin: the pin is over the limit, not part of it.
        let texts: Vec<&str> = store.entries().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["fourth", "third", "keep me"]);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clearing_keeps_what_was_pinned() {
        let (mut store, dir) = temp_store(5, "clear");
        store.add("ordinary");
        store.add("kept");
        let kept = store.entries()[0].id;
        store.set_pinned(kept, true);
        assert!(store.clear());
        assert_eq!(store.entries().len(), 1);
        assert_eq!(store.entries()[0].text, "kept");
        // Clearing an empty list is not a change, so nothing repaints for it.
        assert!(!store.clear());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn empty_and_oversized_copies_are_not_stored() {
        let (mut store, dir) = temp_store(5, "skip");
        assert!(!store.add("   \n\t "));
        assert!(!store.add(&"x".repeat(MAX_BYTES + 1)));
        assert!(store.entries().is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_filter_finds_text_and_puts_pins_first() {
        let (mut store, dir) = temp_store(5, "filter");
        store.add("pinned target");
        let id = store.entries()[0].id;
        store.set_pinned(id, true);
        store.add("newer target");
        store.add("unrelated");
        let rows = store.matches("target");
        assert_eq!(
            rows.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            ["pinned target", "newer target"]
        );
        assert_eq!(store.matches("TARGET").len(), 2);
        assert_eq!(store.matches("").len(), 3);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unreadable_line_costs_one_copy_and_not_the_history() {
        let (store, dir) = temp_store(5, "broken");
        let path = store.path().to_path_buf();
        fs::write(
            &path,
            "{\"id\":1,\"at\":1,\"t\":\"one\"}\nnot json at all\n{\"id\":2,\"at\":2,\"t\":\"two\"}\n",
        )
        .expect("write");
        let mut store = Store {
            path,
            entries: Vec::new(),
            limit: 5,
        };
        store.reload();
        assert_eq!(
            store
                .entries()
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            ["two", "one"]
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_duplicate_in_the_file_is_one_row_and_the_pin_wins() {
        let (store, dir) = temp_store(5, "dupe");
        let path = store.path().to_path_buf();
        fs::write(
            &path,
            "{\"id\":1,\"at\":1,\"t\":\"same\",\"p\":true}\n{\"id\":2,\"at\":2,\"t\":\"same\"}\n",
        )
        .expect("write");
        let mut store = Store {
            path,
            entries: Vec::new(),
            limit: 5,
        };
        store.reload();
        assert_eq!(store.entries().len(), 1);
        // The newer copy is the row, and the pin from the older record moved to
        // it - the user pinned *this text*, not a particular record.
        assert_eq!(store.entries()[0].id, 2);
        assert!(store.entries()[0].pinned);
        fs::remove_dir_all(&dir).ok();
    }
}
