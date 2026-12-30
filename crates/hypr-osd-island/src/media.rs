//! The island's media page: the player grown up, the record that spins in it, and
//! the tracks it has played.
//!
//! The homescreen's player tile is a glance - a 48px cover, a progress bar and
//! five buttons you aim at. This is the page that same player gets when the rail
//! says "Media": a 190px record turning in the accent's light, the track's name in
//! the card's own voice, a bar you can aim at without care, and the two players a
//! desktop usually wants within reach.
//!
//! Two pieces live here rather than in `view`:
//!
//! * [`Disc`] - the spinning record. GTK CSS cannot rotate a widget (no
//!   `transform`, no `@keyframes` in the subset this collection writes), so the
//!   record is *drawn*: a cairo drawing area that paints the vinyl, its grooves,
//!   the label and the artwork on it, and turns the artwork a little on every
//!   frame. The palette comes out of `theme.css` through [`colour`], because a
//!   drawing cannot inherit a CSS `color` the way an icon does.
//! * [`Recent`] - the tracks this panel has seen playing, newest first, kept in
//!   `~/.config/hypr-osd/media-recent`. It is what makes the page useful when
//!   nothing is playing: the record stops, and the rows underneath say what was
//!   on it. A row carries `xesam:url` as well as the three lines of text, so
//!   clicking it hands the track back to the player instead of only naming it.
//!
//! The record only turns while something is *playing* and the page is showing:
//! the animation hangs off the widget's frame clock, and the hidden pages of the
//! card's stack are unmapped, so a closed panel costs nothing at all.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use hypr_osd_core::css;
use hypr_osd_core::mpris::Playback;

/// The record's diameter, in logical pixels. Large enough to be the page's
/// subject and small enough that the words beside it keep the card's width.
pub const DISC: i32 = 190;

/// One full turn every 1.8 seconds - a 33⅓ rpm record, which is what the thing
/// being drawn sounds like when it is written down as a speed.
const TURN: f64 = std::f64::consts::TAU / 1.8;

/// How long the halo takes to breathe in and out, in seconds.
const BREATH: f64 = 5.0;

/// How many grooves the vinyl carries, and where the first and last of them sit
/// relative to the disc's radius (the label ends at [`ART_RATIO`]).
const GROOVES: usize = 26;
const GROOVE_INNER: f64 = 0.60;
const GROOVE_OUTER: f64 = 0.985;

/// How much of the record's radius the artwork (its label) takes.
const ART_RATIO: f64 = 0.56;

/// How many tracks [`Recent`] remembers. Six fills the page's row of cards with
/// a little room to spare on a narrow card.
pub const CAP: usize = 6;

/// The file the history lives in, under `~/.config/hypr-osd/`.
const FILE: &str = "media-recent";

// ---------------------------------------------------------------------------
// the palette a drawing has to be told about
// ---------------------------------------------------------------------------

/// The five colours the record is painted with, read out of `theme.css` once, at
/// build time: the accent ring and its highlight, the two blacks the card is made
/// of, and the cream its text is written in.
struct Palette {
    accent: (f64, f64, f64, f64),
    accent2: (f64, f64, f64, f64),
    top: (f64, f64, f64, f64),
    bottom: (f64, f64, f64, f64),
    fg: (f64, f64, f64, f64),
}

impl Palette {
    fn read() -> Palette {
        Palette {
            accent: colour("accent"),
            accent2: colour("accent2"),
            top: colour("card_top"),
            bottom: colour("card_bottom"),
            fg: colour("fg"),
        }
    }
}

/// What a palette token is worth when the theme file cannot be parsed at all -
/// the theme's own accent and card blacks, so a broken `theme.css` draws a
/// dull record rather than no record.
const ACCENT: (f64, f64, f64, f64) = (0.949, 0.706, 0.608, 1.0);

/// One `theme.css` token as `(red, green, blue, alpha)`, `0.0..=1.0` each.
///
/// A drawing cannot inherit a CSS `color` the way an icon does - cairo wants
/// numbers - so the token is read and parsed here. Anything unreadable falls back
/// to the accent, which at worst makes the record one colour instead of three.
pub fn colour(name: &str) -> (f64, f64, f64, f64) {
    css::token(name)
        .as_deref()
        .and_then(parse_colour)
        .unwrap_or(ACCENT)
}

/// `#rrggbb`, `#rrggbbaa`, `#rgb` or `rgb()/rgba()` in the classic spelling the
/// palette uses. Percentages are accepted because a hand-edited theme may use
/// them; a colour with no alpha is opaque.
fn parse_colour(text: &str) -> Option<(f64, f64, f64, f64)> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .map(|digit| digit.to_digit(16).map(|value| value as u8))
            .collect::<Option<_>>()?;
        let channel = |value: u8| f64::from(value) / 255.0;
        return match digits.len() {
            3 => Some((
                channel(digits[0] * 17),
                channel(digits[1] * 17),
                channel(digits[2] * 17),
                1.0,
            )),
            6 => Some((
                channel(digits[0] * 16 + digits[1]),
                channel(digits[2] * 16 + digits[3]),
                channel(digits[4] * 16 + digits[5]),
                1.0,
            )),
            8 => Some((
                channel(digits[0] * 16 + digits[1]),
                channel(digits[2] * 16 + digits[3]),
                channel(digits[4] * 16 + digits[5]),
                channel(digits[6] * 16 + digits[7]),
            )),
            _ => None,
        };
    }

    let (_, body) = text.split_once('(')?;
    let body = body.strip_suffix(')')?;
    // Both spellings a palette file uses: `rgba(1, 2, 3, 0.5)` and the newer
    // `rgb(1 2 3 / 50%)`, which separates the alpha with a slash.
    let parts: Vec<&str> = body
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let channel = |part: &str| -> Option<f64> {
        match part.strip_suffix('%') {
            Some(percent) => percent
                .parse::<f64>()
                .ok()
                .map(|percent| (percent / 100.0).clamp(0.0, 1.0)),
            None => part
                .parse::<f64>()
                .ok()
                .map(|value| (value / 255.0).clamp(0.0, 1.0)),
        }
    };
    let alpha = match parts.get(3) {
        Some(part) => match part.strip_suffix('%') {
            Some(percent) => (percent.parse::<f64>().ok()? / 100.0).clamp(0.0, 1.0),
            None => part.parse::<f64>().ok()?.clamp(0.0, 1.0),
        },
        None => 1.0,
    };
    Some((
        channel(parts[0])?,
        channel(parts[1])?,
        channel(parts[2])?,
        alpha,
    ))
}

/// `a` blended towards `b` by `t` (`0.0` is all of `a`), alpha included.
fn mix(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64), t: f64) -> (f64, f64, f64, f64) {
    let t = t.clamp(0.0, 1.0);
    let blend = |a: f64, b: f64| a + (b - a) * t;
    (
        blend(a.0, b.0),
        blend(a.1, b.1),
        blend(a.2, b.2),
        blend(a.3, b.3),
    )
}

/// The same colour at a different strength - how the grooves, the rim and the
/// sheen are derived from the palette's own cream.
fn fade(colour: (f64, f64, f64, f64), alpha: f64) -> (f64, f64, f64, f64) {
    (colour.0, colour.1, colour.2, alpha)
}

// ---------------------------------------------------------------------------
// the record
// ---------------------------------------------------------------------------

/// The spinning record.
///
/// The widget is the record's own square (the drawing leaves a little room around
/// the disc for the accent's halo). It is built once and painted on a frame clock
/// while it is playing - see [`Disc::set_playing`] - so a page nobody is looking
/// at costs nothing.
pub struct Disc {
    area: gtk::DrawingArea,
    /// How far the artwork has turned, in radians.
    angle: Cell<f64>,
    /// Seconds spent playing, which is what the halo's slow breath is measured
    /// against - a record that just started should not flash.
    pulse: Cell<f64>,
    /// The artwork, already in cairo's format. `None` is "no artwork", which the
    /// record draws as a plain label rather than as an empty hole.
    cover: RefCell<Option<cairo::ImageSurface>>,
    playing: Cell<bool>,
    /// The frame clock callback, while one is armed. Held so it can be taken
    /// away again the moment the music stops: a record that keeps turning while
    /// the player is paused says something untrue.
    tick: RefCell<Option<gtk::TickCallbackId>>,
    palette: Palette,
}

impl Disc {
    pub fn new(size: i32) -> Rc<Disc> {
        let area = gtk::DrawingArea::new();
        area.add_css_class("disc");
        area.set_size_request(size, size);
        area.set_halign(gtk::Align::Center);
        area.set_valign(gtk::Align::Center);

        let disc = Rc::new(Disc {
            area,
            angle: Cell::new(0.0),
            pulse: Cell::new(0.0),
            cover: RefCell::new(None),
            playing: Cell::new(false),
            tick: RefCell::new(None),
            palette: Palette::read(),
        });
        {
            let weak = Rc::downgrade(&disc);
            disc.area.set_draw_func(move |_, cr, width, height| {
                let Some(disc) = weak.upgrade() else {
                    return;
                };
                disc.paint(cr, width, height);
            });
        }
        disc
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// Put new artwork on the record, or take the artwork away for the stand-in
    /// label. The label and the vinyl stay; only the picture changes.
    pub fn set_cover(&self, texture: Option<&gdk::Texture>) {
        *self.cover.borrow_mut() = texture.and_then(surface_of);
        self.area.queue_draw();
    }

    /// Start or stop the turn. Idempotent: the view says this on every repaint,
    /// and only a *change* may touch the frame clock.
    pub fn set_playing(self: &Rc<Self>, playing: bool) {
        if self.playing.replace(playing) == playing {
            return;
        }
        match playing {
            true => self.start(),
            false => self.stop(),
        }
    }

    /// Arm the frame clock. The angle advances by real time rather than by a
    /// fixed step, so a 144Hz screen and a 60Hz one turn the record at the same
    /// speed - and a frame that arrived late does not make it jump.
    fn start(self: &Rc<Self>) {
        if self.tick.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let last = Cell::new(0_i64);
        let id = self.area.add_tick_callback(move |area, clock| {
            let Some(disc) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !disc.playing.get() {
                // GTK takes the callback away when it returns `Break`, so the
                // handle goes with it: a stale id would make the next
                // `set_playing(true)` think a clock was already armed.
                disc.tick.borrow_mut().take();
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            let previous = last.replace(now);
            if previous > 0 {
                // A tenth of a second is the longest step a stalled frame is
                // allowed to hand over: a suspended machine would otherwise come
                // back to a record that had spun for minutes.
                let elapsed = ((now - previous) as f64 / 1_000_000.0).min(0.1);
                disc.angle
                    .set((disc.angle.get() + elapsed * TURN) % std::f64::consts::TAU);
                disc.pulse.set((disc.pulse.get() + elapsed) % BREATH);
            }
            area.queue_draw();
            glib::ControlFlow::Continue
        });
        *self.tick.borrow_mut() = Some(id);
    }

    fn stop(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
    }

    /// The record, as it looks right now.
    fn paint(&self, cr: &cairo::Context, width: i32, height: i32) {
        let size = f64::from(width.min(height));
        if size <= 2.0 {
            return;
        }
        let radius = size / 2.0;
        let cx = f64::from(width) / 2.0;
        let cy = f64::from(height) / 2.0;
        // The disc is a little smaller than its widget: the ring of light it sits
        // in has to be drawn *outside* it, and a gradient cannot paint past the
        // drawing area's edge.
        let disc = radius * 0.92;
        let palette = &self.palette;

        // The lamp: the accent, at the strength of a glow rather than a light -
        // and one that breathes, slowly, while the record is turning. It is the
        // page's only movement that is not the music itself, so it is kept to a
        // few percent of the halo's own strength.
        let breath = if self.playing.get() {
            0.78 + 0.22 * (self.pulse.get() * std::f64::consts::TAU / BREATH).sin()
        } else {
            0.85
        };
        let halo = cairo::RadialGradient::new(cx, cy, disc * 0.94, cx, cy, disc * 1.08);
        halo.add_color_stop_rgba(
            0.0,
            palette.accent.0,
            palette.accent.1,
            palette.accent.2,
            0.0,
        );
        halo.add_color_stop_rgba(
            0.45,
            palette.accent.0,
            palette.accent.1,
            palette.accent.2,
            0.26 * breath,
        );
        halo.add_color_stop_rgba(
            1.0,
            palette.accent.0,
            palette.accent.1,
            palette.accent.2,
            0.0,
        );
        cr.set_source(&halo).ok();
        cr.arc(cx, cy, disc * 1.08, 0.0, std::f64::consts::TAU);
        cr.fill().ok();

        // The lacquer: the card's own two blacks, so the record looks cut from
        // the same material as the surface it lies on.
        let body = cairo::RadialGradient::new(
            cx - disc * 0.28,
            cy - disc * 0.34,
            disc * 0.10,
            cx,
            cy,
            disc,
        );
        let lit = mix(palette.bottom, palette.top, 0.92);
        body.add_color_stop_rgba(0.0, lit.0, lit.1, lit.2, lit.3);
        body.add_color_stop_rgba(
            0.55,
            palette.bottom.0,
            palette.bottom.1,
            palette.bottom.2,
            1.0,
        );
        let dark = mix(palette.bottom, (0.0, 0.0, 0.0, 1.0), 0.55);
        body.add_color_stop_rgba(1.0, dark.0, dark.1, dark.2, dark.3);
        cr.set_source(&body).ok();
        cr.arc(cx, cy, disc, 0.0, std::f64::consts::TAU);
        cr.fill().ok();

        // The grooves. They are circles, so turning them changes nothing - what
        // they do is give the vinyl its texture, and they are drawn a hair
        // brighter every other ring so the surface is not flat.
        let art = disc * ART_RATIO;
        let span = disc * GROOVE_OUTER - disc * GROOVE_INNER;
        for groove in 0..GROOVES {
            let t = groove as f64 / (GROOVES - 1) as f64;
            let ring = disc * GROOVE_INNER + span * t;
            let ink = if groove % 2 == 0 { 0.045 } else { 0.075 };
            let shade = fade(palette.fg, ink);
            cr.set_source_rgba(shade.0, shade.1, shade.2, shade.3);
            cr.set_line_width(0.9);
            cr.arc(cx, cy, ring, 0.0, std::f64::consts::TAU);
            cr.stroke().ok();
        }

        // The sheen: one diagonal band of light across the lacquer. It does not
        // turn with the record - it is the room, not the object.
        let sheen =
            cairo::LinearGradient::new(cx - disc, cy - disc, cx + disc * 0.55, cy + disc * 0.95);
        sheen.add_color_stop_rgba(0.0, palette.fg.0, palette.fg.1, palette.fg.2, 0.0);
        sheen.add_color_stop_rgba(0.38, palette.fg.0, palette.fg.1, palette.fg.2, 0.075);
        sheen.add_color_stop_rgba(0.62, palette.fg.0, palette.fg.1, palette.fg.2, 0.0);
        cr.save().ok();
        cr.arc(cx, cy, disc, 0.0, std::f64::consts::TAU);
        cr.clip();
        cr.set_source(&sheen).ok();
        cr.paint().ok();
        cr.restore().ok();

        // The artwork: the track's cover, cut to a circle and turned. This is
        // the one part of the record that says it is moving.
        if self.cover.borrow().is_some() {
            self.paint_cover(cr, cx, cy, art);
        } else {
            self.paint_label(cr, cx, cy, art);
        }

        // The label's edge in the accent: the mark that separates the picture
        // from the grooves, and the one place the palette reaches the disc.
        let ring = fade(palette.accent, 0.55);
        cr.set_source_rgba(ring.0, ring.1, ring.2, ring.3);
        cr.set_line_width(1.4);
        cr.arc(cx, cy, art, 0.0, std::f64::consts::TAU);
        cr.stroke().ok();

        // The spindle hole, and the rim the light catches.
        cr.set_source_rgba(dark.0, dark.1, dark.2, 1.0);
        cr.arc(cx, cy, disc * 0.055, 0.0, std::f64::consts::TAU);
        cr.fill().ok();
        let rim = fade(palette.fg, 0.16);
        cr.set_source_rgba(rim.0, rim.1, rim.2, rim.3);
        cr.set_line_width(1.0);
        cr.arc(cx, cy, disc * 0.075, 0.0, std::f64::consts::TAU);
        cr.stroke().ok();
        let edge = fade(palette.fg, 0.07);
        cr.set_source_rgba(edge.0, edge.1, edge.2, edge.3);
        cr.set_line_width(1.0);
        cr.arc(cx, cy, disc - 0.5, 0.0, std::f64::consts::TAU);
        cr.stroke().ok();
    }

    /// The track's artwork, clipped to the label's circle and turned by the
    /// record's angle. Scaled to *cover* the circle (the shorter side of the
    /// picture becomes the circle's diameter), the way a cover fills a card.
    fn paint_cover(&self, cr: &cairo::Context, cx: f64, cy: f64, radius: f64) {
        let cover = self.cover.borrow();
        let Some(cover) = cover.as_ref() else {
            return;
        };
        let width = f64::from(cover.width());
        let height = f64::from(cover.height());
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let scale = 2.0 * radius / width.min(height);
        cr.save().ok();
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        cr.clip();
        cr.translate(cx, cy);
        cr.rotate(self.angle.get());
        cr.scale(scale, scale);
        cr.set_source_surface(cover, -width / 2.0, -height / 2.0)
            .ok();
        // A cover is usually much larger than the label, and `Fast` filtering
        // would make its edges crawl while it turns.
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok();
        cr.restore().ok();
    }

    /// What the label shows when the player reports no artwork: a soft accent
    /// wash with one bright nick in it, so the record still visibly turns.
    fn paint_label(&self, cr: &cairo::Context, cx: f64, cy: f64, radius: f64) {
        let palette = &self.palette;
        let wash = cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, radius);
        // A warm label rather than a grey one: the accent is what the palette
        // says about "something is playing", and this is the middle of a record.
        let warm = mix(palette.bottom, palette.accent, 0.62);
        wash.add_color_stop_rgba(0.0, warm.0, warm.1, warm.2, 0.95);
        let cool = mix(palette.bottom, palette.accent2, 0.14);
        wash.add_color_stop_rgba(1.0, cool.0, cool.1, cool.2, 0.85);
        cr.set_source(&wash).ok();
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        cr.fill().ok();

        // The nick. A record's label is the one part of it a still frame cannot
        // tell from a spinning one, so this is the drawing's own tell.
        let angle = self.angle.get();
        let mark = fade(palette.fg, 0.75);
        cr.set_source_rgba(mark.0, mark.1, mark.2, mark.3);
        cr.set_line_width(radius * 0.10);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.arc(cx, cy, radius * 0.62, angle, angle + 0.55);
        cr.stroke().ok();
    }
}

/// A texture as a cairo surface, in cairo's own `ARGB32` layout.
///
/// **The format has to be asked for.** `gdk::Texture::download` fills the buffer
/// in the *texture's* own format, and a cover a player reports is whatever its
/// loader produced - `r8g8b8` for a JPEG, say - which a cairo `ARgb32` surface
/// then reads as garbage. A [`gdk::TextureDownloader`] set to
/// `B8g8r8a8Premultiplied` - cairo's own byte order on a little-endian machine -
/// makes the conversion GDK's job, and what comes back is exactly cairo's layout.
/// It is done once per cover, not once per frame.
fn surface_of(texture: &gdk::Texture) -> Option<cairo::ImageSurface> {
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
        // conversion.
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

// ---------------------------------------------------------------------------
// recently played
// ---------------------------------------------------------------------------

/// One track the panel has seen playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `mpris:artUrl`, kept as the URL the player gave so a row can draw the
    /// same cover the record did.
    pub art: String,
    pub player: String,
    /// `xesam:url` - what [`hypr_osd_core::mpris::open`] hands back to the
    /// player. Empty for a track the player would not say the location of, which
    /// is then a row that only names the track.
    pub url: String,
}

impl Entry {
    pub fn of(playback: &Playback) -> Entry {
        Entry {
            title: playback.track.title.clone(),
            artist: playback.track.artist.clone(),
            album: playback.track.album.clone(),
            art: playback.track.art.clone(),
            player: playback.track.player.clone(),
            url: playback.url.clone(),
        }
    }

    /// What makes two rows the same track: the title and the artist, in one
    /// case. A player that reports its album changing between two polls (VLC
    /// does, while it reads the tags) is still playing the same track.
    fn key(&self) -> String {
        format!(
            "{}\u{1f}{}",
            self.title.trim().to_lowercase(),
            self.artist.trim().to_lowercase()
        )
    }

    /// The second line of a row: artist and album, or the player's name when the
    /// track has neither.
    pub fn subtitle(&self) -> String {
        let parts: Vec<&str> = [self.artist.as_str(), self.album.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            self.player.clone()
        } else {
            parts.join(" · ")
        }
    }
}

/// The tracks this panel has seen, newest first.
///
/// Written as one tab-separated line per track. Tabs and newlines are escaped
/// rather than assumed away: a title *can* contain a newline (an ID3 frame with
/// two lines is common enough), and a history file that turns one track into two
/// would be a bug nobody could find.
pub struct Recent {
    items: Vec<Entry>,
    path: PathBuf,
}

impl Recent {
    /// Read the history from `~/.config/hypr-osd/media-recent`.
    pub fn load() -> Recent {
        Recent::at(hypr_osd_core::config::dir().join(FILE))
    }

    /// The same, from a chosen file - what the tests use, and what makes the
    /// reader and the writer checkable without touching the real history.
    pub fn at(path: PathBuf) -> Recent {
        let items = std::fs::read_to_string(&path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default();
        Recent { items, path }
    }

    pub fn items(&self) -> &[Entry] {
        &self.items
    }

    /// Note what is playing now. Answers whether the list changed - which is
    /// what the view redraws its rows for, and what keeps a poll every 700ms
    /// from rewriting the file.
    pub fn note(&mut self, entry: Entry) -> bool {
        if entry.title.trim().is_empty() && entry.artist.trim().is_empty() {
            return false;
        }
        let key = entry.key();
        if let Some(position) = self.items.iter().position(|item| item.key() == key) {
            // The same track again - most often the same poll. Its artwork and
            // its locator can still have been filled in since the metadata
            // arrived, so the row is refreshed in place; a track that has been
            // off the list for a while moves back to the front, because "recently
            // played" is a list of moments, not of tracks.
            if position == 0 {
                let changed = self.items[0] != entry;
                self.items[0] = entry;
                if changed {
                    self.save();
                }
                return changed;
            }
            self.items.remove(position);
        }
        self.items.insert(0, entry);
        self.items.truncate(CAP);
        self.save();
        true
    }

    /// Forget everything - what the `recent clear` verb does.
    pub fn clear(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.items.clear();
        self.save();
        true
    }

    fn save(&self) {
        let text = self
            .items
            .iter()
            .map(|item| {
                [
                    &item.title,
                    &item.artist,
                    &item.album,
                    &item.art,
                    &item.player,
                    &item.url,
                ]
                .iter()
                .map(|field| escape(field))
                .collect::<Vec<String>>()
                .join("\t")
            })
            .collect::<Vec<String>>()
            .join("\n");
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(&self.path, text) {
            eprintln!(
                "hypr-osd-island: cannot write {}: {error}",
                self.path.display()
            );
        }
    }

    fn parse(text: &str) -> Vec<Entry> {
        text.lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let fields: Vec<String> = line.split('\t').map(unescape).collect();
                let field = |index: usize| fields.get(index).cloned().unwrap_or_default();
                let entry = Entry {
                    title: field(0),
                    artist: field(1),
                    album: field(2),
                    art: field(3),
                    player: field(4),
                    url: field(5),
                };
                // A line with no title is what a half-written or hand-broken file
                // looks like, and it is not worth a row.
                (!entry.title.trim().is_empty() || !entry.artist.trim().is_empty()).then_some(entry)
            })
            .take(CAP)
            .collect()
    }
}

/// A field with the three characters that would break the line format written as
/// `\t`, `\n` and `\\`.
fn escape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    for character in field.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

/// The inverse of [`escape`]. An unknown escape keeps its character, so a hand-
/// edited file with a stray backslash is read rather than dropped.
fn unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut characters = field.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match characters.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hypr_osd_core::mpris::Track;

    fn entry(title: &str, artist: &str) -> Entry {
        Entry {
            title: title.to_owned(),
            artist: artist.to_owned(),
            ..Entry::default()
        }
    }

    /// A scratch file for one test, removed when the test's `Recent` is dropped
    /// by the process exiting - the island's tests are short-lived.
    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "hypr-osd-media-recent-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn a_theme_colour_is_read_in_all_three_spellings() {
        fn close(actual: Option<(f64, f64, f64, f64)>, expected: (f64, f64, f64, f64)) {
            let actual = actual.expect("a colour");
            for (actual, expected) in [
                (actual.0, expected.0),
                (actual.1, expected.1),
                (actual.2, expected.2),
                (actual.3, expected.3),
            ] {
                assert!(
                    (actual - expected).abs() < 0.002,
                    "{actual} is not {expected}"
                );
            }
        }
        // `#f2b49b` - the palette's accent.
        close(parse_colour("#f2b49b"), (0.949, 0.706, 0.608, 1.0));
        // The short spelling, and `#070708` - the card's bottom black.
        close(parse_colour("#fff"), (1.0, 1.0, 1.0, 1.0));
        close(parse_colour("#070708"), (0.027, 0.027, 0.031, 1.0));
        // The palette's own tint: an rgba over eight bits, alpha as a float.
        close(
            parse_colour("rgba(242, 180, 155, 0.16)"),
            (0.949, 0.706, 0.608, 0.16),
        );
        // The new spelling, with the alpha behind a slash.
        close(parse_colour("rgb(255 255 255 / 0.5)"), (1.0, 1.0, 1.0, 0.5));
        // And what is not a colour at all.
        assert_eq!(parse_colour("not a colour"), None);
        assert_eq!(parse_colour("#12345"), None);
    }

    #[test]
    fn a_colour_that_cannot_be_read_falls_back_to_the_accent() {
        // A name the palette does not carry is a typo, not a missing colour.
        assert_eq!(colour("no_such_token"), ACCENT);
    }

    #[test]
    fn the_history_keeps_the_newest_first_and_says_when_it_changed() {
        let path = scratch("order");
        let _ = std::fs::remove_file(&path);
        let mut recent = Recent::at(path.clone());
        assert!(recent.note(entry("One", "A")));
        assert!(recent.note(entry("Two", "B")));
        assert_eq!(recent.items()[0].title, "Two");
        // The same track again is not news, and must not rewrite anything.
        assert!(!recent.note(entry("Two", "B")));
        // A track that comes back moves to the front: this is a list of moments.
        assert!(recent.note(entry("One", "A")));
        assert_eq!(recent.items()[0].title, "One");
        assert_eq!(recent.items().len(), 2);

        // What a restart reads is what the running panel wrote.
        let again = Recent::at(path.clone());
        assert_eq!(again.items(), recent.items());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_history_stops_at_its_cap() {
        let path = scratch("cap");
        let _ = std::fs::remove_file(&path);
        let mut recent = Recent::at(path.clone());
        for index in 0..CAP + 3 {
            assert!(recent.note(entry(&format!("Track {index}"), "A")));
        }
        assert_eq!(recent.items().len(), CAP);
        assert_eq!(recent.items()[0].title, format!("Track {}", CAP + 2));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_track_with_nothing_in_it_is_not_a_row() {
        let path = scratch("empty");
        let mut recent = Recent::at(path);
        assert!(!recent.note(Entry::default()));
        assert!(recent.items().is_empty());
        // A player that publishes an empty metadata dict before the real one is
        // exactly what this guards against.
        assert!(!recent.note(Entry {
            player: "vlc".to_owned(),
            ..Entry::default()
        }));
    }

    #[test]
    fn a_title_with_a_newline_survives_the_file() {
        let path = scratch("escapes");
        let _ = std::fs::remove_file(&path);
        let mut recent = Recent::at(path.clone());
        let mut item = entry("Title\nsecond line", "Art\tist");
        item.url = "file:///music/a\\b.flac".to_owned();
        assert!(recent.note(item.clone()));

        let again = Recent::at(path.clone());
        assert_eq!(again.items()[0], item);
        assert_eq!(again.items().len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_row_says_what_it_is_and_where_it_lives() {
        let track = Track {
            title: "Title".to_owned(),
            artist: "Artist".to_owned(),
            ..Track::default()
        };
        let playback = Playback {
            track,
            url: "file:///music/one.flac".to_owned(),
            ..Playback::default()
        };
        let entry = Entry::of(&playback);
        assert_eq!(entry.title, "Title");
        assert_eq!(entry.subtitle(), "Artist");
        assert_eq!(entry.url, "file:///music/one.flac");
        // A track with no artist and no album is named by its player.
        assert_eq!(
            Entry {
                player: "vlc".to_owned(),
                ..Entry::default()
            }
            .subtitle(),
            "vlc"
        );
    }
}
