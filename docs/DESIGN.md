# The hypr-osd design system

This is the core design document for the hypr-osd collection. It describes exactly
how the desktop's look is produced: where colour comes from, where geometry comes
from, how a surface is built, how a component is styled, how motion and touch fit
in, and what guarantees keep it consistent.

It is written against the code as it is today. When the code and this document
disagree, the code is the truth and this file is a bug.

---

## 1. The model: three layers, one direction

Every pixel in this collection is styled by one of three layers, and the order is
fixed.

```
palette (runtime)  ->  base recipes (compiled in)  ->  element rules (compiled in)
theme.css              core/src/base.css               <element>/src/<element>.css
```

1. **Palette** — colour only. `~/.config/hypr-osd/theme.css`, installed from
   `configs/theme.css`. Read at start-up by `core::css`; the only styling file
   that is *not* compiled into a binary.
2. **Recipes** — the shared pieces: typography, the transparent surface, the card,
   the bar, tiles, chips, chip buttons, separators, the progress bar, touch
   targets. `crates/hypr-osd-core/src/base.css`, held in the binary with
   `include_str!`.
3. **Element rules** — everything specific to one card or the bar. Lives beside
   the view it styles (`crates/hypr-osd-*/src/*.css`) and is `include_str!`'d
   into that element's binary.

`core::css` composes the three, in that order, into the single string each
process hands to GTK:

```rust
// crates/hypr-osd-core/src/css.rs
pub fn stylesheet(element_css: &str) -> String {
    format!("{}\n{}\n{}", palette(), BASE, element_css)
}
```

Later rules win, so an element can re-specify a shared recipe deliberately (and
does — e.g. `stats.css` re-pads `box.tile`), but it must not fight it by accident.
GTK stylesheets are per process, so this string is pasted into each process; it is
never imported across processes. `stylesheet_without_palette` exists for a second
surface inside a process that already installed a palette.

Every element calls this once at start-up (`css::stylesheet(include_str!("x.css"))`
in its `main.rs`), and `core::osd` installs it with
`gtk::style_context_add_provider_for_display`. Parse errors are printed to stderr
with line numbers on purpose — GTK otherwise drops a bad declaration silently,
which looks exactly like a styling bug.

### Why the palette is runtime and the recipes are not

GTK CSS is per process, so a shared palette has to be *copied* into every
process. Copying from a file at start-up keeps the copy honest: editing one file
rethemes the whole desktop after a restart. Recipes are the opposite — the radius
scale, the face, the card and the bar are the collection's identity, not something
a user rethemes, so they ship inside the binaries and need no install step.

### The fallback mirror

`crates/hypr-osd-core/src/css.rs` keeps `FALLBACK`, a mirror of the
`@define-color` block in `configs/theme.css`, in the same order. `tokens()`
prefers the installed file and fills any gap from the mirror, so an element can
never reference an undefined colour (GTK silently drops such a declaration) and a
daemon started before the installer ran still has a palette. Two unit tests hold
the mirror and the shipped `configs/theme.css` to each other token by token.

---

## 2. Colour: the tokens

The palette is semantic, not literal. A rule names what a colour *means*
(`@accent`, `@fg_dim`, `@surface`), never what it is.

### Surfaces

| Token | Default | Meaning |
| --- | --- | --- |
| `bg` | `rgba(10, 10, 11, 0.92)` | the bar's tabs: the bar's own material |
| `bg_gradient` | `rgba(34, 34, 36, 0.55)` | the top of the bar tabs' vertical gradient |
| `pill_top` / `pill_bottom` | `rgba(22, 23, 25, 0.96)` / `rgba(5, 6, 7, 0.98)` | the translucent pill pair; reserved, no stylesheet references them today |
| `card_top` / `card_bottom` | `#18191b` / `#070708` | the card fill, top to bottom — opaque, because a card floats over windows |
| `surface` | `rgba(255, 255, 255, 0.055)` | a nested piece inside a card: tile, chip, metric, occupied workspace |
| `surface_h` | `rgba(255, 255, 255, 0.11)` | the hovered/raised step of `surface`, and progress troughs |
| `hairline` | `rgba(255, 255, 255, 0.075)` | separators inside a panel |
| `hairline_soft` | `rgba(255, 255, 255, 0.10)` | a slightly stronger separator |

### Lines

| Token | Default | Meaning |
| --- | --- | --- |
| `border` | `rgba(255, 255, 255, 0.13)` | a real edge, where an edge is needed |
| `border_soft` | `rgba(255, 255, 255, 0.11)` | the default control edge |
| `border_h` | `rgba(255, 255, 255, 0.30)` | the edge of the focused/selected thing |

### Text

| Token | Default | Meaning |
| --- | --- | --- |
| `fg` | `#efe3d8` | primary ink: values, titles, the clock |
| `fg_dim` | `#b4a49a` | secondary ink: labels, hints, resting chips |
| `fg_faint` | `#6f6059` | tertiary ink: headings, empty states, disabled |
| `on_accent` | `#2b1a14` | ink on a solid accent fill (the active workspace capsule) |

### Accents

| Token | Default | Meaning |
| --- | --- | --- |
| `accent` | `#f2b49b` | the accent: something is live or interactive; hover ink |
| `accent2` | `#b6e7a9` | the second accent: where you are, what is positive, the end of a meter gradient |
| `warn` | `#f0d59c` | look at this: a value worth noticing, a switch that is holding something back |
| `crit` | `#ee7e84` | look now: danger, a muted sink, an error |
| `accent_tint` | `rgba(242, 180, 155, 0.16)` | accent as a fill (hover, chips, badges) |
| `accent2_tint` | `rgba(182, 231, 169, 0.15)` | second accent as a fill |
| `warn_tint` | `rgba(240, 213, 156, 0.16)` | warning as a fill |
| `crit_tint` | `rgba(238, 126, 132, 0.16)` | critical as a fill |

### Shadows and light

| Token | Default | Meaning |
| --- | --- | --- |
| `glow` | `rgba(242, 180, 155, 0.22)` | the accent halo: an open panel's capsule, the volume slider thumb |
| `shadow` | `rgba(0, 0, 0, 0.55)` | the only drop shadow in the collection: the settings window's popover |

### The rules

- **Never write a colour literal in a stylesheet.** Use the tokens. The few
  literals that exist are *alpha variations of a token colour the token set does
  not cover*: a 0.30 warning border (`rgba(255, 204, 102, 0.30)`) and a 0.30
  critical border (`rgba(255, 85, 102, 0.30)`), the 0.35 workspace-capsule glow,
  the second stops of the bar's `@bg_gradient` fills (`rgba(0, 0, 0, 0.12)`), and
  the tap-catcher dim (`rgba(5, 8, 12, 0.34)` — see §8). If a literal is about to
  become a pattern, it is a missing token.
- **The card's elevation is its fill, not a frame.** A card has no border and no
  drop shadow on purpose: a border draws a box, a shadow draws a halo on the
  wallpaper, and both say "this lies on top". The opaque `@card_top`→`@card_bottom`
  gradient alone separates a card from what is behind it.
- **Alpha is reserved for what sits *inside* a surface** (`@surface`, `@surface_h`,
  `@hairline*`, `@border*`, tints). The card itself is opaque because a window
  behind it would otherwise show through its text.
- **One meaning, one colour.** Amber means "look at this" and red means "look now"
  in the bar's status pill, in the system popup's gauges, in a bluetooth row and
  in the session card alike.

### Colour in non-GTK surfaces

hyprlock cannot read CSS, and SDDM's Qt greeter cannot either, so neither mirrors
the palette by hand:

- **Lock screen** — `core::lock` generates the whole of
  `~/.config/hypr/hyprlock.conf` from the same `tokens()` plus the knobs in
  `~/.config/hypr-osd/lock.conf`, converting to hyprlock's `rgb()`/`rgba()`.
  `hypr-osd-lock-vars` runs it (installer, settings page, or by hand after a
  retint). hyprlock re-reads its config at every lock, so a change is live.
- **Login screen** — `core::login` writes the eight palette colours the QML reads
  into the SDDM theme's `theme.conf`, falling back to the theme's tokens for any
  colour `login.conf` leaves unset.

Both are *writers* of the palette, never second definitions of it.

---

## 3. Geometry: the scale

Radii are the shared ladder, declared in `base.css` and documented at the top of
`configs/theme.css`:

| Radius | Applied to |
| --- | --- |
| `18px` | cards (`box.card`) |
| `14px` | tiles (`box.tile`) |
| `12px` | flat rows |
| `999px` | capsules: pills, chips, progress bars, the slider trough |
| `22px` | the bar's downward-curving tabs and the island's bottom corners |

The element stylesheets add finer steps under that ladder for controls that are
neither a tile nor a capsule (workspace pills at 8px, chip buttons at 9px,
sections and rows between 6 and 13px) — but a new component should start from the
five shared steps.

The shell owns the card's spacing, not CSS:

| Constant | Value | Meaning |
| --- | --- | --- |
| `CARD_PAD_X` / `CARD_PAD_Y` | `16` / `13` | padding between the card's edge and the element's content |
| `SHADOW_PAD` | `18` | transparent breathing room the surface keeps around the card |

`box.card` deliberately carries no padding of its own. The shell insets the
element's content instead, which is what makes `Opts::width` the card's real,
on-screen width — the number every hover zone and popup position is derived from.
An element that adds padding to its root box (e.g. `box.stats`) must keep
`content_width` in step.

`SHADOW_PAD` is now breathing room rather than shadow room (the cards have no
shadow), but it still keeps the accent glow of an open capsule from being clipped
by the surface edge, and it is subtracted again when `bottom_margin` is measured
so the visual gap is what the config asked for.

---

## 4. Typography

`base.css` sets one face for the whole collection:

```css
* {
    font-family: "Cantarell", "Inter", "Adwaita Sans", "Noto Sans", sans-serif;
    font-size: 13px;
    font-weight: 500;
    min-height: 0;
    border: none;
}
```

- **One proportional face.** Cantarell is the GNOME face and always installed;
  the rest are fallbacks. There is no mono in the design system: the icons are
  drawings, not glyphs, so a text face is all that is needed.
- **13px / 500 is the body.** Everything else is a deliberate step from it:
  8–12px for dense secondary readings, headings and chips; 13–15px for primary
  rows and the bar's clock; 17–22px for tile values and section heroes; 26–32px
  for the few truly large numbers (settings headings, the island's clock).
- **Hierarchy is carried by size and colour, not rules and boxes.** A panel's
  structure comes from spacing, fills and three ink levels (`@fg` → `@fg_dim` →
  `@fg_faint`); dividers are hairlines, not outlines.
- **Weights:** 500 body, 600 values and the clock, 700 headings, all-caps labels
  and the active workspace number.
- **All-caps labels** get `letter-spacing` (0.6–1.5px, by importance) and the
  faintest ink; **numbers that tick** get `font-feature-settings: "tnum"` where
  the face supports it (the bar's readings).
- `min-height: 0` and `border: none` are global resets: GTK's default minimum
  heights and focus borders are what make a GTK app look like a GTK app. Controls
  that want an edge opt into one.
- `-gtk-icon` / emoji fonts are not part of the type system.

`base.css` also switches off the window's own corner rounding
(`window.osd { border-radius: 0 }`): GTK 4.16+ clips a window's contents to the
window node's radius (Adwaita's 12px), which silently clipped the bar's tabs where
they weld into the screen's corners.

---

## 5. Iconography

**Icons are Lucide SVGs bundled into the binaries — never a font glyph.**

- `crates/hypr-osd-core/icons/lucide/` holds the drawings; `icons/local/` holds
  the one drawing we made ourselves (`circle-filled`, a solid workspace dot).
- `core/build.rs` generates a GResource manifest from the directory itself and
  compiles it with `glib-compile-resources`; the bundle is linked into
  `hypr-osd-core`. There is no icon theme to install and no file to keep next to a
  binary.
- Every icon lives at
  `/com/schells2/osd/icons/scalable/actions/<name>-symbolic.svg` — the only shape
  GTK's icon theme reads out of a resource path. `register()` links the bundle;
  `attach()` adds that path to the display's own icon theme (never replaces it),
  lazily, on the first icon.
- **Symbolic means recolourable.** `icons::lucide(name, size)` adds the
  `-symbolic` suffix itself, which is what makes GTK paint the drawing in the
  widget's CSS `color`. Every token and state therefore reaches the icons with no
  code involved. `set_lucide(&image, name, size)` re-points an existing icon
  without rebuilding the widget (a repainting card cannot afford to replace the
  widget under the pointer).
- **One vocabulary.** `icons::names` is the list of permitted names; elements call
  `icons::lucide(names::SPEAKER, 14)` and never a raw string. The same thing looks
  the same in the bar, the volume card and the system popup because they name the
  same constant. Three tests guard it: every name has a file in the bundle, no two
  names draw the same file, and no name already carries `-symbolic`.
- **Lucide's strokes are pre-outlined.** GTK 4.16+'s SVG engine fills paths and
  does not stroke them; `fetch-lucide.sh` downloads and runs each file through
  `outline.js` (Inkscape's stroke-expansion), so the committed SVGs are Lucide's
  geometry expressed as filled contours. Re-vendoring needs `node` and the network;
  building needs neither. See `crates/hypr-osd-core/icons/README.md`.
- **Sizes are per-element constants**, because a drawing has no font-size:
  `ICON = 14` in the bar, 11–18 for most inline icons, 16–22 for controls and
  heroes, 40–72 for the application tiles of the launcher, apps panel, switcher
  and overview. The bar grows icons by `TOUCH_ICON_EXTRA = 3` in tablet mode.
- **Application icons are borrowed, not bundled.** `icons::paintable(class, size)`
  resolves a window class through the freedesktop `.desktop` entries (file name
  or `StartupWMClass`, user dirs first) and then GTK's own icon theme; an absolute
  `Icon=` path is read directly. When nothing is found the view draws its own
  fallback: the class's first letter in `@accent` on a tile. That fallback is part
  of the design system, not an error state.

`cargo run -p hypr-osd-core --example icon-sheet` renders every icon at the sizes
and colours the elements use — the fastest check that a drawing arrived as a
silhouette rather than an outline.

---

## 6. The surface and card contract

An element never draws a window. `core::osd` owns the layer-shell surface and
kills it with classes; the element only supplies the content.

```
GtkWindow            css: osd  (plus touch while the machine is a tablet)
└── box               css: card | bar | canvas | card filling   (the shell picks)
    └── content       supplied by the element, inset by CARD_PAD_*
```

The placement decides the shape class (`core::osd`):

| Placement | Class | Shape |
| --- | --- | --- |
| `Bottom`, `Center`, `TopCard`, `TopRight`, `TopLeft` | `box.card` | 18px, opaque gradient, no frame |
| `Fill` | `box.card.filling` | no edge of its own; the overview replaces the recipe |
| `Bar` | `box.bar` | transparent strip; its pills carry the surface |
| `Canvas` | `box.canvas` | transparent, for a popup that draws its own morphing shape |

The shared recipes in `base.css`:

| Selector | Role |
| --- | --- |
| `*` | typography and resets (see §4) |
| `window.osd` | transparent frame, `border-radius: 0` |
| `box.card` | the card: `@card_top`→`@card_bottom` gradient, 18px, `@fg`, no border/shadow |
| `box.card.island-shape(.from-left/.from-right)` | the island's bottom-only 22px corners |
| `fixed.island-canvas`, `box.canvas` | transparent drawing surface |
| `box.bar` | transparent bar strip with `@fg` |
| `box.tile` | nested surface: `@surface`, 14px, `9px 10px` |
| `label.chip` (+ `.accent`, `.warn`, `.dim`) | capsule badge: `@surface`, 999px, 10px/600 |
| `button.chipbtn` (+ `:hover`, `.on`, `.danger:hover`, `:disabled`) | square-ish chip button, 9px |
| `box.handle` | the drawer grip: `@surface_h` capsule |
| `separator.sep` | the hairline under a panel header |
| `progressbar trough` / `progress` | 4px capsule; progress is `@accent`→`@accent2` |
| `box.tap-catcher` | the dimmed bands around a finger-opened card |
| `window.osd.touch …` | the tablet overrides (see §8) |

An element's stylesheet adds only what is specific to it: the bar's pills and
clusters, a card's header/rows/controls, the slider's thumb, a thumbnail's shape.
If a rule would be useful to a second element, it belongs in `base.css` — and if
it is a colour, it belongs in `theme.css` first.

### Placement and shape language

- **The bar paints nothing.** `box.bar` is transparent; the three clusters are the
  bar's three surfaces. They are *welded to the top edge*: top corners square,
  bottom corners 22px, a vertical gradient from `@bg_gradient` into transparency.
  `bar.conf`'s `margin_top: 0` and `margin_x: 0` let the outer tabs run into the
  screen's corners, so they read as poured into the edge. The wallpaper showing
  between the clusters is what makes them three objects rather than a row.
- **Cards are the same material as the tabs.** The bar and the cards share the
  two blacks of the palette; a popup hanging off the bar reads as one piece.
- **The island and its panels** are `island-shape` cards: rounded at the bottom
  only, where they meet the bar. A bar popup that unfolds from a pill is drawn on
  a `Canvas` and its shape *morphs* from the pill's own rectangle into the panel
  (`core::island`, `OPEN_TIME = 240ms`, `CLOSE_TIME = 190ms`, 16ms frames) — the
  pill and panel are separate processes, so the panel owns a full-monitor
  transparent canvas and draws the morphing shape over the button's exact
  rectangle while the bar retracts its other pills.
- **The focused window's identity** is its icon, not its title. The title is the
  tooltip; a letter tile is the fallback.

---

## 7. State, emphasis and semantic colour

A control's state is expressed with fill and ink, not with borders:

| State | Treatment |
| --- | --- |
| rest | transparent on a tab, `@surface` on a tile, `@fg`/`@fg_dim` ink |
| hover | `@surface_h` fill on a pill; `@accent_tint` + `@accent` on a chip button |
| active/pressed | `@accent_tint` on a bar pill |
| open (its panel is up) | the triggering pill wears the accent tint; the container gets the `@glow` halo |
| on / engaged | `button.chipbtn.on` in `@warn_tint` + `@warn` (a switch that is holding something back — DND, an idle block) |
| danger | `button.chipbtn.danger` hovers to `@crit_tint` + `@crit` |
| disabled | `@fg_faint` ink |
| selected / focused | `@border_h` edge (settings, island), `@accent2` for the active workspace |

Semantic colours by meaning:

| Meaning | Token |
| --- | --- |
| live, interactive, "look here" | `@accent` (and `@accent_tint` as fill) |
| current location, positive, "where" | `@accent2` (and `@accent2_tint`) |
| worth noticing, held back, attention | `@warn` (`@warn_tint`) |
| dangerous, muted, error | `@crit` (`@crit_tint`) |
| secondary / tertiary text | `@fg_dim` / `@fg_faint` |
| a non-control heading | `@fg_faint`, all-caps, tracked |

The loudest thing in the bar is the active workspace capsule (`@accent2` fill,
`@on_accent` ink, a soft mint glow) because it is the one pill that answers "where
am I" without a word being read. The second loudest is the notification badge,
which wears `@accent` until DND is on, when it drops to `@fg_faint`.

Component states are shared wherever they exist: a chip's `.accent`/`.warn`/`.dim`
rules are the same in the bar, the island, the stats popup and the bluetooth
manager; a muted sink is `@crit` everywhere; a progress bar is
`@accent`→`@accent2` everywhere it is a control, and switches to `@warn`/`@crit`
when the meter itself is the warning (the gauges).

---

## 8. Touch: an addition, never a mode

The machine is a Surface Pro, so every element is usable by a finger, but the
pointer session is the baseline.

- `core::touch` answers *is there a finger*, *is this gesture a touch*, *is the
  machine a tablet right now* (the Type Cover's tablet-mode switch is only
  reachable as a bind, so the binds write a flag in `$XDG_RUNTIME_DIR` and the
  module watches it) and *is there an on-screen keyboard*.
- While the machine is a tablet, the shell adds the `touch` class to every `osd`
  window (`window.osd.touch`). **All touch-sized CSS hangs on that class**;
  without it a laptop session is unchanged.
- `base.css` grows the shared controls: `button.chipbtn` to a 26px minimum with
  `10px 14px` padding and 13px type, `label.chip` to 4px/11px, `box.tile` to
  12px padding, the scale trough to 10px and its thumb to 26px, scrollbar
  sliders to 12px. Its rules are deliberately more specific (two classes + the
  element) so an element's own rule cannot shrink a touch target by accident;
  an element that wants a different touch size adds its own `window.osd.touch`
  rule after them and wins.
- Touch-specific rules live under `window.osd.touch …` in the **element's own**
  CSS (see `volume.css`, `media.css`, `session.css`, `switcher.css`).
- A finger tap opens the same card a hover or a click opens (`tap` verbs). A
  long press does what button 3 does (`touch::on_secondary`). The bar grows its
  icons by `TOUCH_ICON_EXTRA`.
- **The tap catcher** (`Osd::tap_catcher`): a card opened by a finger gets a
  dimmed, full-screen layer surface with a hole over the card, because a
  touchscreen has no pointer to leave and no Escape to press. `box.tap-catcher`
  is `rgba(5, 8, 12, 0.34)` — deliberately above the 20% alpha that the
  compositor's `ignore_alpha` layer rule lets through, so a tap on the dim never
  lands on what is behind it.

A touch target should be about 44 logical pixels; `window.osd.touch` rules are
where that is achieved, not a second layout.

---

## 9. Motion

GTK CSS here is a subset: no `var()`, no `transform`, no CSS animations. So:

- **CSS transitions are limited to what GTK can interpolate on its own**:
  `background-color` and `color` at `180ms ease` on the bar's pills and
  workspace buttons. That is the whole CSS motion vocabulary.
- **Anything that moves geometry is drawn.** A widget's position or shape cannot
  be animated in CSS, so it is interpolated on a frame clock and painted:
  - the workspace row's accent capsule glides between pills from a tick callback
    (`WorkspaceRow` in the bar's `view.rs`; the capsule is a label of its own,
    not a button background, because it has to move);
  - a bar popup's pill→panel morph (`core::island`, 240ms/190ms);
  - the island's spinning record (`media.rs`, cairo, while playing and while the
    page is showing);
  - the notification preview growing downwards (`ToastPill` in the bar's
    `view.rs`, height and opacity on frame callbacks; the surface is built
    `TOAST_ROOM` taller than the bar so the room is already there, because a
    mapped layer surface grows but does not shrink).
- **Show/hide is the compositor's.** Cards fade in and out through Hyprland's own
  layer animation (`layersIn`/`layersOut`), which keeps them consistent with every
  other surface on the desktop.

A new animation must fit one of these three: a colour transition, a frame-clock
interpolation of geometry/opacity, or the compositor's layer fade.

---

## 10. Where each element's design lives

| Element | Stylesheet | Surface |
| --- | --- | --- |
| bar | `crates/hypr-osd-bar/src/bar.css` | one `bar` surface per monitor |
| island | `crates/hypr-osd-island/src/island.css` | `TopCard` canvas + `island-shape` card |
| system popup (stats) | `crates/hypr-osd-stats/src/stats.css` | `TopRight` card |
| bluetooth manager | `crates/hypr-osd-bluetooth/src/bluetooth.css` | card |
| volume | `crates/hypr-osd-volume/src/volume.css` | `Bottom` card |
| media | `crates/hypr-osd-media/src/media.css` | `Bottom` card |
| session | `crates/hypr-osd-session/src/session.css` | `Bottom` card |
| switcher | `crates/hypr-osd-switcher/src/switcher.css` | `Center` card |
| overview | `crates/hypr-osd-overview/src/overview.css` | `Fill` card (`box.card.filling`) |
| launcher | `crates/hypr-osd-launcher/src/launcher.css` | `Center` card |
| applications panel | `crates/hypr-osd-apps/src/apps.css` | `TopLeft` card |
| settings | `crates/hypr-osd-settings/src/settings.css` | regular GTK window |
| energy (headless) | `crates/hypr-osd-energy/src/energy.css` | none — never shown |
| notifications (headless) | — (`stylesheet("")`) | none — the bar's capsule is the toast |

The headless elements install the shared stylesheet because they use the same
shell, but draw nothing; a notification's moment on screen is the bar's own
capsule extending.

---

## 11. How to change the design system

**Retint the whole desktop** (no rebuild):

1. Edit `configs/theme.css` (the shipped palette) and the installed
   `~/.config/hypr-osd/theme.css` (the live one).
2. Restart the elements you want to see change — each reads the palette once, at
   start-up (`pkill -f hypr-osd-bar; hypr-osd-bar &`, and likewise for any daemon).
3. Run `hypr-osd-lock-vars` (or open the settings window, which does) to rewrite
   the lock screen's palette. Open the settings window's Login screen page (or
   run its install script) to re-publish the greeter's theme.

**Add a colour token:**

1. Add `@define-color name value;` to `configs/theme.css`.
2. Add the same entry to `FALLBACK` in `crates/hypr-osd-core/src/css.rs`.
3. `cargo test` — `the_shipped_theme_defines_every_token_the_mirror_knows` and
   `palette_defines_every_fallback_token` hold the two in agreement.

**Add a shared recipe:** add the rule and its "why" comment to
`crates/hypr-osd-core/src/base.css` (compiled in, so a rebuild is required).

**Add an icon:** add the name to `fetch-lucide.sh` and run it (or drop an SVG in
`icons/local/`), then add a constant to `names` in `crates/hypr-osd-core/src/icons.rs`.
`cargo test` fails if the vocabulary and the bundle disagree, if two names draw
the same file, or if a name carries `-symbolic` itself.

**Style a new element:** put only its own rules in its `src/<element>.css`; build
it from `box.card` + the base recipes; name every colour with a token; add its
`window.osd.touch` overrides beside the pointer rules.

**Before calling a change done:** `cargo fmt`, `cargo clippy --all-targets`,
`cargo test`. CSS parse errors print to stderr with line numbers; a live check
screenshots with `grim` (remember `grim -g` takes global layout coordinates);
`hyprctl -j layers` shows whether a surface is mapped and where.

### The invariants, in one place

1. One palette (`theme.css`, runtime), one recipe sheet (`base.css`, compiled),
   element rules compiled with their element. Composed palette → base → element.
2. No colour literal in a stylesheet unless it is an alpha variation of a token;
   a pattern that needs a literal is a missing token.
3. Cards have no border and no drop shadow — fill separates them from what is
   behind. Borders are for real edges, hairlines for separators.
4. Hierarchy comes from type size, ink level and spacing, not boxes.
5. Icons are bundled Lucide drawings named through `icons::names`, recoloured by
   CSS `color`; a font glyph is never an icon.
6. Geometry is the shared radius ladder (18/14/12/999/22) plus the shell's
   `CARD_PAD_*`; the shell owns card spacing so `Opts::width` stays honest.
7. Motion is a 180ms colour transition, a frame-clock geometry/opacity
   interpolation, or the compositor's layer fade — never a CSS animation.
8. Touch sizing hangs on `window.osd.touch`; a finger gets the same cards, the
   same verbs, plus the tap catcher and long-press-as-right-click.
9. Non-GTK faces (lock, login) are *generated from* the palette, never a second
   copy of it.
10. The tests keep the mirror, the shipped palette, the icon vocabulary and the
    bundle in step.
