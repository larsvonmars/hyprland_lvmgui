//! The desktop's wallpaper: hyprpaper's config, generated from the island's
//! **Wallpaper** page.
//!
//! hyprpaper is not one of this collection's elements, but its config is one of
//! the desktop's faces - and the one picture the lock screen and the login screen
//! both want to agree with (see [`crate::lock`] and [`crate::login`]). The page
//! therefore edits `~/.config/hypr-osd/wallpaper.conf`, and this module turns
//! that file into hyprpaper's own `~/.config/hypr/hyprpaper.conf`:
//!
//! ```text
//! splash = false
//! ipc = on
//!
//! wallpaper {
//!     monitor =
//!     path = /home/lars/Bilder/Wallpapers/1022522.jpg
//!     fit_mode = cover
//! }
//!
//! wallpaper {
//!     monitor = DP-1
//!     path = /home/lars/Bilder/Wallpapers/forest.jpg
//!     fit_mode = fill
//! }
//! ```
//!
//! Every option hyprpaper 0.8 has is carried: the three splash knobs, `ipc`, and
//! the wallpaper blocks' `monitor`, `path`, `fit_mode`, `timeout`, `order` and
//! `recursive` (the last three turn a directory into a slideshow).
//!
//! **One picture per output.** The first block has an empty `monitor` and is the
//! fallback for every screen; each output with a picture of its own gets a block
//! of its own, written after the fallback so hyprpaper's in-order application
//! leaves the specific one on top. The file's own keys, mirroring that shape:
//!
//! ```text
//! path = /home/lars/Bilder/Wallpapers/1022522.jpg   # every output
//! monitor.DP-1 = /home/lars/Bilder/Wallpapers/forest.jpg
//! monitor.DP-1.fit = fill
//! library = /home/lars/Bilder/Wallpapers:/home/lars/Bilder/Walls
//! ```
//!
//! `hyprpaper.conf` is written as a **generated** file - its header says so - and
//! a change is applied at once through hyprpaper's IPC (`hyprctl hyprpaper
//! wallpaper "[mon],path[,fit_mode]"`), which is the only request this version
//! takes. The splash and `ipc` are read once at start-up, so the page carries a
//! **Restart hyprpaper** button for those two; the picture itself needs no
//! restart.

use std::path::{Path, PathBuf};

use crate::config::{self, Config};

/// The settings file the island's Wallpaper page edits:
/// `~/.config/hypr-osd/wallpaper.conf`.
pub const FILE: &str = "wallpaper";

/// The generated file, next to the compositor's own config.
pub const CONF: &str = "hyprpaper.conf";

// --- the defaults ----------------------------------------------------------
//
// hyprpaper's own defaults, except for `path`: an empty path means "whatever the
// file that is already there says", which is how the very first write keeps the
// picture this machine already had (see [`current_path`]).

pub const DEFAULT_PATH: &str = "";
pub const DEFAULT_MONITOR: &str = "";
pub const DEFAULT_FIT_MODE: &str = "cover";
pub const DEFAULT_TIMEOUT: &str = "30";
pub const DEFAULT_ORDER: &str = "";
pub const DEFAULT_RECURSIVE: bool = false;
pub const DEFAULT_SPLASH: bool = false;
pub const DEFAULT_SPLASH_OFFSET: &str = "20";
pub const DEFAULT_SPLASH_OPACITY: &str = "0.80";
pub const DEFAULT_IPC: bool = true;

/// The fit modes hyprpaper 0.8 accepts.
pub const FIT_MODES: &[&str] = &["cover", "contain", "tile", "fill"];

/// The prefix a per-output picture's keys wear: `monitor.DP-1` is that output's
/// picture, `monitor.DP-1.fit` how it fills the screen.
pub const MONITOR_PREFIX: &str = "monitor.";

/// Where the page looks for pictures when the file names no `library`: this
/// machine's own wallpaper folder, then the usual `Pictures` name for it. A
/// picker that opens empty on a machine full of wallpapers looks broken.
pub const LIBRARY_DIRS: &[&str] = &["Bilder/Wallpapers", "Pictures/Wallpapers"];

/// The picture extensions hyprpaper can decode - the list the page browses a
/// folder with, and the one the login and lock pages share.
pub fn is_picture(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "jxl" | "bmp" | "avif")
    )
}

/// One output's own picture, as the page and the generated config both mean it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    /// The connector (`DP-1`); empty for the fallback every other output gets.
    pub monitor: String,
    pub path: String,
    pub fit_mode: String,
}

/// The key an output's picture lives under: `monitor.DP-1`.
pub fn assignment_key(monitor: &str) -> String {
    format!("{MONITOR_PREFIX}{monitor}")
}

/// The key an output's fit mode lives under: `monitor.DP-1.fit`.
pub fn fit_key(monitor: &str) -> String {
    format!("{MONITOR_PREFIX}{monitor}.fit")
}

/// Every output that has a picture of its own, in connector order.
///
/// The output's picture is the `monitor.<connector>` key, and its fit mode the
/// `monitor.<connector>.fit` beside it - a pair of flat keys rather than a
/// section, because this collection's config files are flat `key = value` files
/// (see [`crate::config`]) and a connector name is a perfectly good key part.
pub fn assignments(cfg: &Config) -> Vec<Assignment> {
    let mut found: Vec<Assignment> = cfg
        .entries()
        .into_iter()
        .filter_map(|(key, value)| {
            let monitor = key.strip_prefix(MONITOR_PREFIX)?;
            if monitor.is_empty() || monitor.ends_with(".fit") || value.trim().is_empty() {
                return None;
            }
            Some(Assignment {
                monitor: monitor.to_string(),
                path: absolute(&value),
                fit_mode: cfg
                    .get(&fit_key(monitor))
                    .map(str::trim)
                    .filter(|fit| !fit.is_empty())
                    .unwrap_or(DEFAULT_FIT_MODE)
                    .to_string(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.monitor.cmp(&b.monitor));
    found
}

/// A picture path as hyprpaper wants it and as the page compares it: absolute,
/// with `~` spelled out.
///
/// The file is written by hand as often as by the page, and `~/Bilder/…` is how a
/// person writes their own folder - hyprpaper would read that as a *relative*
/// path and draw nothing. Resolving it here (once, on the way in) means the
/// config, the IPC request and the grid's `current` tile all spell the picture
/// the same way. A path that does not exist is left as it resolves to, so a
/// picture on a drive that is not mounted yet still reads back as itself.
pub fn absolute(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return String::new();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expanded = match (path.strip_prefix("~/"), &home) {
        (Some(rest), Some(home)) => home.join(rest),
        (Some(rest), None) => PathBuf::from(rest),
        _ if path == "~" => home.clone().unwrap_or_else(|| PathBuf::from(path)),
        _ => PathBuf::from(path),
    };
    let full = match (expanded.is_absolute(), std::env::current_dir()) {
        (true, _) | (false, Err(_)) => expanded,
        (false, Ok(cwd)) => cwd.join(expanded),
    };
    std::fs::canonicalize(&full)
        .unwrap_or(full)
        .to_string_lossy()
        .into_owned()
}

/// The picture `monitor` gets: its own when it has one, else the fallback.
///
/// `None` is "nothing chosen at all", which the page draws as an empty hero
/// rather than as an error - a fresh machine may have no wallpaper file yet.
pub fn effective(cfg: &Config, monitor: &str) -> Option<Assignment> {
    if !monitor.is_empty() {
        if let Some(own) = assignments(cfg)
            .into_iter()
            .find(|assignment| assignment.monitor == monitor)
        {
            return Some(own);
        }
    }
    let path = current_path(cfg);
    if path.trim().is_empty() {
        return None;
    }
    Some(Assignment {
        monitor: String::new(),
        path,
        fit_mode: text(cfg, "fit_mode", DEFAULT_FIT_MODE),
    })
}

/// Every picture the page offers: the library folders' own pictures, plus the
/// folder of every picture already in use (so a wallpaper chosen outside the
/// library is still one of the tiles), sorted by path.
///
/// The walk is one level deep - hyprpaper's own default (`recursive = false`) -
/// and bounded by the caller: a wallpaper folder can be an archive, and this is
/// a page, not a file browser.
pub fn pictures(cfg: &Config) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = library(cfg).into_iter().map(PathBuf::from).collect();
    // The folders the pictures in force live in, so the picker always shows what
    // is on screen somewhere in its grid.
    for assignment in assignments(cfg) {
        if let Some(parent) = Path::new(&assignment.path).parent() {
            roots.push(parent.to_path_buf());
        }
    }
    let fallback = current_path(cfg);
    if let Some(parent) = Path::new(&fallback).parent() {
        roots.push(parent.to_path_buf());
    }

    let recursive = cfg.bool("recursive", DEFAULT_RECURSIVE);
    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        collect(&root, recursive, 0, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// The pictures under `dir`, up to `depth` folders down - what a slideshow
/// folder holds, and what the grid draws.
fn collect(dir: &Path, recursive: bool, depth: usize, into: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && is_picture(&path) {
            into.push(path);
        } else if recursive && depth < 2 && path.is_dir() {
            collect(&path, recursive, depth + 1, into);
        }
    }
}

/// The first picture a slideshow folder would draw (name order, which is what
/// hyprpaper uses without `order = random`), or the file itself.
pub fn first_picture(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    if path.is_dir() {
        let mut pictures: Vec<PathBuf> = std::fs::read_dir(path)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|entry| entry.is_file() && is_picture(entry))
            .collect();
        pictures.sort();
        pictures.into_iter().next()
    } else {
        (path.is_file() && is_picture(path)).then(|| path.to_path_buf())
    }
}

/// How many pictures a slideshow folder holds.
pub fn picture_count(path: &str) -> usize {
    let path = Path::new(path);
    if !path.is_dir() {
        return usize::from(path.is_file());
    }
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|entry| entry.is_file() && is_picture(entry))
                .count()
        })
        .unwrap_or(0)
}

/// The folders the page browses, from the file's `library` key (`:`, the way
/// `$PATH` is written) - or this machine's own wallpaper folder when it names
/// none and that folder exists.
pub fn library(cfg: &Config) -> Vec<String> {
    let listed: Vec<String> = cfg
        .get("library")
        .map(|value| {
            value
                .split(':')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(absolute)
                .collect()
        })
        .unwrap_or_default();
    if !listed.is_empty() {
        return listed;
    }
    let home = config::config_home().parent().map(Path::to_path_buf);
    match home {
        Some(home) => LIBRARY_DIRS
            .iter()
            .map(|dir| home.join(dir))
            .filter(|dir| dir.is_dir())
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect(),
        None => Vec::new(),
    }
}

/// `~/.config/hypr/hyprpaper.conf` - what [`write`] fills in.
pub fn conf_path() -> PathBuf {
    config::config_home().join("hypr").join(CONF)
}

/// The `path = …` line of a hyprpaper config (the block form; 0.8 and later).
/// Kept here as well as in [`crate::lock`] because this module needs it to keep
/// the picture when the settings file has no opinion, and re-exporting it the
/// other way round would make the two modules depend on each other.
///
/// A file written by this module has one block per output, so the answer is the
/// block with **no** monitor - the fallback, which is the picture the desktop
/// sees on a screen nobody has given one of its own. A file with a single block
/// that names a monitor (the shape this module wrote before per-output pictures)
/// answers with that block's path; every other shape answers `None`, because
/// picking one output's picture for the whole desktop would be a guess.
pub fn path_from(text: &str) -> Option<String> {
    // `(monitor, path)` per block, in the order the file writes them.
    let mut blocks: Vec<(String, Option<String>)> = Vec::new();
    let mut monitor = String::new();
    let mut path: Option<String> = None;
    let mut open = false;
    let flush = |monitor: &mut String, path: &mut Option<String>, blocks: &mut Vec<_>| {
        blocks.push((std::mem::take(monitor), path.take()));
    };

    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('}') {
            if open {
                flush(&mut monitor, &mut path, &mut blocks);
                open = false;
            }
            continue;
        }
        if line.starts_with("wallpaper") && line.contains('{') {
            open = true;
            monitor.clear();
            path = None;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            // The pre-0.8 line form: `wallpaper = DP-1,/path/a.jpg`.
            "wallpaper" => {
                let mut parts = value.splitn(2, ',');
                let name = parts.next().unwrap_or_default().trim().to_string();
                let picture = parts
                    .next()
                    .map(str::trim)
                    .filter(|picture| !picture.is_empty())
                    .map(str::to_string);
                blocks.push((name, picture));
            }
            "monitor" => monitor = value.to_string(),
            "path" if !value.is_empty() => path = Some(value.to_string()),
            _ => {}
        }
    }
    if open {
        flush(&mut monitor, &mut path, &mut blocks);
    }

    if let Some((_, picture)) = blocks
        .iter()
        .find(|(monitor, picture)| monitor.is_empty() && picture.is_some())
    {
        return picture.clone();
    }
    // One block that names a monitor is the old single-picture shape: its path is
    // the only picture the file has.
    match blocks.as_slice() {
        [(_, picture)] => picture.clone(),
        _ => None,
    }
}

/// The picture in force: the settings file's `path`, or the one hyprpaper's own
/// config already names - so opening the page and touching a different row never
/// makes the wallpaper disappear.
pub fn current_path(cfg: &Config) -> String {
    let chosen = text(cfg, "path", DEFAULT_PATH);
    if !chosen.is_empty() {
        return absolute(&chosen);
    }
    std::fs::read_to_string(conf_path())
        .ok()
        .and_then(|text| path_from(&text))
        .map(|path| absolute(&path))
        .unwrap_or_default()
}

/// Write the generated hyprpaper config. Returns the file, or why it could not be
/// written - the page shows that instead of pretending it stuck.
pub fn write() -> Result<PathBuf, String> {
    let path = conf_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    std::fs::write(&path, document())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(path)
}

/// The file, from the machine it is on.
pub fn document() -> String {
    document_from(
        &Config::load(FILE),
        &std::fs::read_to_string(conf_path()).unwrap_or_default(),
    )
}

/// The file, from a config and the hyprpaper config that is already there - which
/// is what makes this testable without a home directory.
pub fn document_from(cfg: &Config, existing: &str) -> String {
    let path = {
        let chosen = text(cfg, "path", DEFAULT_PATH);
        let picture = if chosen.is_empty() {
            path_from(existing).unwrap_or_default()
        } else {
            chosen
        };
        // hyprpaper takes a path literally, so `~/…` has to become `/home/…`
        // here - a relative path would draw nothing.
        absolute(&picture)
    };
    let fit_mode = text(cfg, "fit_mode", DEFAULT_FIT_MODE);
    let timeout = text(cfg, "timeout", DEFAULT_TIMEOUT);
    let order = text(cfg, "order", DEFAULT_ORDER);
    let recursive = flag(cfg, "recursive", DEFAULT_RECURSIVE);
    let own = assignments(cfg);

    let mut out = String::from(
        "# GENERATED FILE - do not edit.\n\
         #\n\
         # hyprpaper's config, written by the island's Wallpaper page from\n\
         # ~/.config/hypr-osd/wallpaper.conf. Edit that file, or use the page - this one is\n\
         # replaced on the next change (and by `./scripts/install.sh` when hyprpaper is\n\
         # present and this file is missing).\n\
         #\n\
         # hyprpaper 0.8 reads the block form below; the old `preload`/`wallpaper = mon,path`\n\
         # lines are gone. The first block has no `monitor`, so it is the fallback for every\n\
         # output; one block per output follows it, so an output's own picture wins.\n\
         # `path` may also name a directory, in which case `timeout`, `order = random` and\n\
         # `recursive` turn it into a slideshow.\n\
         \n",
    );
    out.push_str(&format!(
        "# The hyprland splash over a freshly loaded wallpaper.\nsplash = {}\n",
        flag(cfg, "splash", DEFAULT_SPLASH)
    ));
    out.push_str(&format!(
        "# How far up the splash sits, and how opaque it is.\nsplash_offset = {}\nsplash_opacity = {}\n",
        text(cfg, "splash_offset", DEFAULT_SPLASH_OFFSET),
        text(cfg, "splash_opacity", DEFAULT_SPLASH_OPACITY),
    ));
    out.push_str(&format!(
        "# On, so `hyprctl hyprpaper wallpaper` and `listactive` work.\nipc = {}\n",
        if cfg.bool("ipc", DEFAULT_IPC) {
            "on"
        } else {
            "off"
        },
    ));

    // The fallback first: hyprpaper applies each block in turn, so the block of
    // an output that has a picture of its own has to come after the one that
    // covers every output - otherwise the fallback would paint over it.
    out.push_str(&block(
        &text(cfg, "monitor", DEFAULT_MONITOR),
        &path,
        &fit_mode,
        &timeout,
        &order,
        recursive,
        "# Every output, unless it has a picture of its own below.\n",
    ));
    for assignment in &own {
        out.push_str(&block(
            &assignment.monitor,
            &assignment.path,
            &assignment.fit_mode,
            &timeout,
            &order,
            recursive,
            &format!("# {}.\n", assignment.monitor),
        ));
    }
    out
}

/// One `wallpaper { … }` block. `monitor` empty is the fallback for every output.
fn block(
    monitor: &str,
    path: &str,
    fit_mode: &str,
    timeout: &str,
    order: &str,
    recursive: &str,
    comment: &str,
) -> String {
    let mut out = String::from("\n");
    out.push_str(comment);
    out.push_str("wallpaper {\n");
    out.push_str(&format!("    monitor = {monitor}\n"));
    if path.is_empty() {
        out.push_str("    # No picture chosen yet - hyprpaper keeps its own default.\n");
    } else {
        out.push_str(&format!("    path = {path}\n"));
    }
    out.push_str(&format!("    fit_mode = {fit_mode}\n"));
    out.push_str(&format!("    timeout = {timeout}\n"));
    if !order.is_empty() {
        out.push_str(&format!("    order = {order}\n"));
    }
    out.push_str(&format!("    recursive = {recursive}\n"));
    out.push_str("}\n");
    out
}

/// A knob's value, or the default when the file does not set it (an empty value
/// is "not set", like every other element's config).
fn text(cfg: &Config, key: &str, default: &str) -> String {
    cfg.get(key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default)
        .to_string()
}

fn flag(cfg: &Config, key: &str, default: bool) -> &'static str {
    if cfg.bool(key, default) {
        "true"
    } else {
        "false"
    }
}

/// The argument for `hyprctl hyprpaper wallpaper`: `[mon],path[,fit_mode]`.
/// `None` when there is no picture (which is not an error - a machine may simply
/// have no wallpaper file yet).
pub fn ipc_argument(cfg: &Config) -> Option<String> {
    ipc_argument_with(cfg, &current_path(cfg))
}

/// The same, with the picture handed in - which is what makes it testable without
/// this machine's own hyprpaper config.
pub fn ipc_argument_with(cfg: &Config, path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let monitor = text(cfg, "monitor", DEFAULT_MONITOR);
    let fit = text(cfg, "fit_mode", DEFAULT_FIT_MODE);
    Some(format!("{monitor},{path},{fit}"))
}

/// Every request a change has to make: the fallback first, then one per output
/// with a picture of its own - in the same order as the generated config, so the
/// screen ends up describing the file.
pub fn ipc_arguments(cfg: &Config) -> Vec<String> {
    let mut arguments = Vec::new();
    if let Some(fallback) = ipc_argument(cfg) {
        arguments.push(fallback);
    }
    for assignment in assignments(cfg) {
        arguments.push(format!(
            "{},{},{}",
            assignment.monitor, assignment.path, assignment.fit_mode
        ));
    }
    arguments
}

/// Whether the daemon is up. `false` is the useful answer: a picture change then
/// writes a config nobody is reading, which is exactly what the page's Restart
/// button is for.
pub fn running() -> bool {
    std::process::Command::new("pgrep")
        .args(["-x", "hyprpaper"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Whether the program itself is installed, so the page can tell "not running"
/// from "not there at all".
pub fn installed() -> bool {
    crate::hardware::installed("hyprpaper")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config file of its own per call: the tests run in parallel, and a shared
    /// name would have one test reading another's file.
    fn config(text: &str) -> Config {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);

        let path = std::env::temp_dir().join(format!(
            "hypr-osd-wallpaper-test-{}-{}.conf",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, text).unwrap();
        Config::load_from(path)
    }

    /// An untouched file keeps the picture hyprpaper already has, and writes the
    /// rest of hyprpaper's defaults.
    #[test]
    fn the_defaults_keep_the_picture_that_is_there() {
        let existing =
            "splash = false\n\nwallpaper {\n    monitor =\n    path = /home/lars/x.jpg\n}\n";
        let doc = document_from(&config(""), existing);
        assert!(doc.contains("path = /home/lars/x.jpg\n"), "{doc}");
        assert!(doc.contains("fit_mode = cover\n"), "{doc}");
        assert!(doc.contains("splash = false\n"), "{doc}");
        assert!(doc.contains("ipc = on\n"), "{doc}");
    }

    /// The file wins over the picture that is already there, and every slideshow
    /// knob is carried.
    #[test]
    fn the_file_wins_and_carries_every_option() {
        let doc = document_from(
            &config(
                "path = /tmp/wall\nfit_mode = contain\nmonitor = DP-1\nsplash = true\n\
                 splash_offset = 40\nsplash_opacity = 0.5\nipc = false\ntimeout = 60\n\
                 order = random\nrecursive = true\n",
            ),
            "wallpaper {\n    path = /nope.jpg\n}\n",
        );
        for line in [
            "path = /tmp/wall",
            "fit_mode = contain",
            "monitor = DP-1",
            "splash = true",
            "splash_offset = 40",
            "splash_opacity = 0.5",
            "ipc = off",
            "timeout = 60",
            "order = random",
            "recursive = true",
        ] {
            assert!(doc.contains(line), "missing `{line}` in:\n{doc}");
        }
    }

    /// The IPC argument is what a change applies at once, and it is `None` when
    /// there is no picture at all.
    #[test]
    fn the_ipc_argument_is_the_hyprpaper_form() {
        let cfg = config("path = /tmp/a.jpg\nmonitor = eDP-1\nfit_mode = fill\n");
        assert_eq!(
            ipc_argument_with(&cfg, "/tmp/a.jpg").as_deref(),
            Some("eDP-1,/tmp/a.jpg,fill")
        );
        assert_eq!(ipc_argument_with(&config("monitor = DP-1\n"), ""), None);
    }

    /// One picture per output: the flat `monitor.<connector>` keys are read as a
    /// picture and its fit mode, in connector order, and the output is not
    /// mistaken for a folder.
    #[test]
    fn each_output_has_its_own_picture() {
        let cfg = config(
            "path = /tmp/all.jpg\nmonitor.DP-1 = /tmp/a.jpg\nmonitor.DP-1.fit = fill\n\
             monitor.eDP-1 = /tmp/b.jpg\n",
        );
        assert_eq!(
            assignments(&cfg),
            vec![
                Assignment {
                    monitor: "DP-1".to_string(),
                    path: "/tmp/a.jpg".to_string(),
                    fit_mode: "fill".to_string(),
                },
                Assignment {
                    monitor: "eDP-1".to_string(),
                    path: "/tmp/b.jpg".to_string(),
                    // An output with no fit of its own fills the screen the way
                    // the fallback does.
                    fit_mode: "cover".to_string(),
                },
            ]
        );
        // A display of its own beats the fallback, and a display without one
        // reads the fallback.
        assert_eq!(
            effective(&cfg, "DP-1").map(|assignment| assignment.path),
            Some("/tmp/a.jpg".to_string())
        );
        assert_eq!(
            effective(&cfg, "HDMI-A-1").map(|assignment| assignment.path),
            Some("/tmp/all.jpg".to_string())
        );
        // With nothing set anywhere the answer is whatever hyprpaper's own config
        // already names - `None` only on a machine that has never had a
        // wallpaper (the test must not assume which machine it runs on).
        if let Some(fallback) = effective(&config(""), "DP-1") {
            assert!(!fallback.path.is_empty());
            assert_eq!(fallback.monitor, "");
        }
    }

    /// The generated file carries one block per output, the fallback first - the
    /// order hyprpaper applies them in.
    #[test]
    fn the_generated_file_has_a_block_per_output() {
        let doc = document_from(
            &config("path = /tmp/all.jpg\nmonitor.DP-1 = /tmp/a.jpg\nmonitor.DP-1.fit = contain\n"),
            "",
        );
        let blocks = doc.matches("wallpaper {").count();
        assert_eq!(blocks, 2, "{doc}");
        let fallback = doc.find("path = /tmp/all.jpg").expect("no fallback block");
        let own = doc.find("monitor = DP-1").expect("no DP-1 block");
        assert!(fallback < own, "the fallback must come first:\n{doc}");
        assert!(doc.contains("fit_mode = contain"), "{doc}");
        // ...and every block is a request the daemon gets.
        let cfg = config("path = /tmp/all.jpg\nmonitor.DP-1 = /tmp/a.jpg\n");
        let arguments = ipc_arguments(&cfg);
        assert_eq!(arguments.len(), 2, "{arguments:?}");
        assert!(
            arguments[0].ends_with(",/tmp/all.jpg,cover"),
            "{arguments:?}"
        );
        assert!(
            arguments[1].starts_with("DP-1,/tmp/a.jpg,"),
            "{arguments:?}"
        );
    }

    /// The library is the file's `library` key, `:`-separated like `$PATH`, and a
    /// file that names none falls back to a folder that actually exists.
    #[test]
    fn the_library_is_the_configured_folders() {
        let cfg = config("library = /tmp/one : /tmp/two\n");
        assert_eq!(
            library(&cfg),
            vec!["/tmp/one".to_string(), "/tmp/two".to_string()]
        );
        for folder in library(&config("library =\n")) {
            assert!(std::path::Path::new(&folder).is_dir(), "{folder}");
        }
    }

    /// "The desktop's picture" is the block without a monitor - an output's own
    /// picture is *not* the desktop's, and reading it as one would make the lock
    /// screen follow whichever screen happened to be written last.
    #[test]
    fn the_fallback_is_the_block_without_a_monitor() {
        let generated = document_from(
            &config("path = /tmp/all.jpg\nmonitor.DP-1 = /tmp/a.jpg\n"),
            "",
        );
        assert_eq!(path_from(&generated).as_deref(), Some("/tmp/all.jpg"));

        // Only one output has a picture: the desktop itself has none.
        let only_output = document_from(&config("monitor.DP-1 = /tmp/a.jpg\n"), "");
        assert_eq!(path_from(&only_output), None);

        // The shape this module wrote before per-output pictures still answers.
        let old = "wallpaper {\n    monitor = DP-1\n    path = /tmp/x.jpg\n}\n";
        assert_eq!(path_from(old).as_deref(), Some("/tmp/x.jpg"));
        // ...and the pre-0.8 line form too.
        assert_eq!(
            path_from("wallpaper = ,/tmp/y.jpg\n").as_deref(),
            Some("/tmp/y.jpg")
        );
    }

    /// A path is stored the way hyprpaper reads it: `~` spelled out, and absolute
    /// - a relative path would draw nothing at all.
    #[test]
    fn a_path_is_made_absolute() {
        let home = std::env::var("HOME").expect("a home directory");
        assert_eq!(absolute("~/Bilder/x.jpg"), format!("{home}/Bilder/x.jpg"));
        assert_eq!(absolute("  /tmp/x.jpg  "), "/tmp/x.jpg");
        assert_eq!(absolute(""), "");
        // A relative path is resolved against where the process runs, so it is
        // never handed to hyprpaper as something it cannot read.
        assert!(std::path::Path::new(&absolute("pictures/x.jpg")).is_absolute());
    }
}
