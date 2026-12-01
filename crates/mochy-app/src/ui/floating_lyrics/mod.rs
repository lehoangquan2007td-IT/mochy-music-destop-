//! Floating desktop lyrics: an always-on-top, transparent, borderless window.
//!
//! * **Layouts** ([`FloatingLayout`]): a slim *bar*; a large landscape card
//!   (*wide*) with artwork, lyrics, progress and controls; a portrait card
//!   (*tall*), optionally drawn inside a phone or a pocket player. The large
//!   layouts resize by dragging their corner while unlocked.
//! * **Themes** ([`FloatingTheme`], see [`skin`]): iOS, glassmorphism,
//!   minimal, macOS, neo brutalism, retro Y2K, Spotify, Japanese editorial,
//!   text only.
//! * Word-synced lyrics fill word by word; line-synced ones light the line.
//! * Hovering shows the controls and lets the window be dragged. **Locked**, it
//!   stays put with its controls hidden; resting the mouse on the small padlock
//!   in its corner (or Now Playing, the tray, Settings) unlocks it. (Windows
//!   click-through is not used: it needs a layered window, which stops a
//!   transparent OpenGL window from updating.)
//!
//! It runs in a *deferred* viewport that repaints on its own (≤ 30 fps while a
//! word fills or a record spins, otherwise only when something changes). The
//! app hands it a [`Snapshot`] each pass and collects what the user did.

mod draw;
mod layouts;
pub mod skin;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, Sense, TextureHandle, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, vec2};
use mochy_core::models::Song;
use mochy_core::settings::{FloatingArtwork, FloatingLayout, FloatingLyricsSettings, FloatingTheme};
use mochy_lyrics::{LyricLine, SyncKind};

use crate::ui::i18n::tr;
use crate::ui::lyrics_view::{LyricsState, active_line_index};

/// Margin around the card inside the transparent window (room for its shadow).
pub(crate) const MARGIN: f32 = 14.0;
/// Padding inside the bar.
const PAD: f32 = 12.0;
const BUTTON: f32 = 28.0;
pub(crate) const SLIDE_SECS: f32 = 0.28;
/// Longest a snapshot's position is extrapolated.
const MAX_EXTRAPOLATE_SECS: f64 = 1.0;
/// A position this far from where the last snapshot predicted = a seek.
const SEEK_JUMP_SECS: f64 = 0.25;

/// What the user did in the floating window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatAction {
    Prev,
    Toggle,
    Next,
    Lock,
    Close,
    Bigger,
    Smaller,
    /// Bring the main window up (pocket player's MENU).
    ShowApp,
    /// The corner padlock of a locked widget.
    Unlock,
}

/// What there is to show.
#[derive(Clone, Default)]
pub enum Content {
    #[default]
    Nothing,
    Loading,
    /// No synced lyrics (not found, plain text only, or lyrics turned off).
    NoLyrics,
    Synced { lines: Arc<Vec<LyricLine>>, words: bool },
}

/// Everything the overlay draws, handed over by the app each pass.
#[derive(Clone)]
pub struct Snapshot {
    pub content: Content,
    pub title: String,
    pub artist: String,
    pub cover: Option<TextureHandle>,
    /// Playback position when the snapshot was taken.
    pub pos_secs: f64,
    pub duration: f64,
    pub at: Instant,
    pub playing: bool,
    /// Per-song + global lyrics offset (positive shows lines earlier).
    pub offset_ms: i32,
    pub cfg: FloatingLyricsSettings,
    /// Artwork colour (the Spotify theme's background).
    pub accent: Color32,
}

impl Snapshot {
    /// Playback position now, extrapolated while playing. The app refreshes
    /// the snapshot several times a second; the cap keeps a stale one from
    /// running away from the music.
    pub fn now_secs(&self) -> f64 {
        if self.playing { self.pos_secs + self.at.elapsed().as_secs_f64().min(MAX_EXTRAPOLATE_SECS) } else { self.pos_secs }
    }
}

/// What came back from the window since the last pass.
#[derive(Debug, Default)]
pub struct Output {
    pub actions: Vec<FloatAction>,
    /// The window was dragged here.
    pub moved_to: Option<[f32; 2]>,
    /// A large layout was resized to this card size.
    pub resized_to: Option<[f32; 2]>,
}

#[derive(Default)]
struct Shared {
    snap: Option<Snapshot>,
    out: Output,
    /// `MOCHY_FL_TRACE`: last time the window logged its timing.
    traced: Option<Instant>,
}

fn tracing_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MOCHY_FL_TRACE").is_some())
}

/// App-side handle of the floating lyrics window.
#[derive(Default)]
pub struct FloatingLyrics {
    shared: Arc<Mutex<Shared>>,
    /// (song id, lines ptr, len) of the lyrics last copied into `lines`.
    lines_key: Option<(String, usize, usize)>,
    lines: Arc<Vec<LyricLine>>,
    /// Position the window opened at (kept so the builder doesn't move it back).
    open_pos: Option<[f32; 2]>,
    /// Last applied (locked, size, resizable), to send the matching commands once.
    applied: Option<(bool, [u32; 2], bool)>,
    /// The settings had a saved position last pass (to notice "Reset position").
    had_position: bool,
    /// What the window last drew from, to wake it when any of it changes.
    last: Option<(bool, String, usize, FloatingLyricsSettings)>,
    last_snap: Option<(f64, Instant, bool)>,
}

/// Title of the floating window.
const WINDOW_TITLE: &str = "Mochy Music — Lyrics";

fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("mochy_floating_lyrics")
}

/// Window size for these settings (the card plus the shadow margin).
pub fn window_size(cfg: &FloatingLyricsSettings) -> Vec2 {
    match cfg.layout {
        FloatingLayout::Bar => {
            let fs = cfg.font_size;
            let mut h = fs * 1.3;
            if cfg.two_lines {
                h += 4.0 + fs * 0.66 * 1.35;
            }
            let pad = if cfg.theme == FloatingTheme::TextOnly { 6.0 } else { PAD + 2.0 };
            h += pad * 2.0;
            // the hover controls need at least a button row
            h = h.max(BUTTON + PAD * 2.0);
            vec2(cfg.width, h + MARGIN * 2.0)
        }
        FloatingLayout::Wide => vec2(cfg.wide_size[0], cfg.wide_size[1]) + Vec2::splat(MARGIN * 2.0),
        FloatingLayout::Tall => vec2(cfg.tall_size[0], cfg.tall_size[1]) + Vec2::splat(MARGIN * 2.0),
    }
}

fn min_window_size(cfg: &FloatingLyricsSettings) -> Vec2 {
    let m = match cfg.layout {
        FloatingLayout::Bar => return window_size(cfg),
        FloatingLayout::Wide => FloatingLyricsSettings::WIDE_MIN,
        FloatingLayout::Tall => FloatingLyricsSettings::TALL_MIN,
    };
    vec2(m[0], m[1]) + Vec2::splat(MARGIN * 2.0)
}

/// The large layouts resize by their corner while unlocked.
fn resizable(cfg: &FloatingLyricsSettings) -> bool {
    cfg.layout != FloatingLayout::Bar && !cfg.locked
}

impl FloatingLyrics {
    /// Update what the overlay shows and keep its window open (call every pass
    /// while enabled; not calling it closes the window).
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        cfg: &FloatingLyricsSettings,
        lyrics_enabled: bool,
        lyrics: &LyricsState,
        song: Option<&Song>,
        pos_secs: f64,
        duration: f64,
        playing: bool,
        offset_ms: i32,
        cover: Option<TextureHandle>,
        accent: Color32,
    ) {
        if !cfg.enabled {
            self.open_pos = None;
            self.applied = None;
            self.last = None;
            self.last_snap = None;
            if let Ok(mut g) = self.shared.lock() {
                g.snap = None;
            }
            return;
        }
        if tracing_enabled() {
            tracing::debug!(target: "floating", pos_secs, playing, "snapshot from the app");
        }
        let content = self.content(lyrics_enabled, lyrics, song);
        let snap = Snapshot {
            content,
            title: song.map(|s| s.title.clone()).unwrap_or_default(),
            artist: song
                .map(|s| s.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
            cover,
            pos_secs,
            duration,
            at: Instant::now(),
            playing,
            offset_ms,
            cfg: cfg.clone(),
            accent,
        };
        // The window repaints on its own schedule (word fill / next line), so
        // tell it when the snapshot changed in a way that schedule can't know:
        // play/pause, another song or lyrics, a seek, other settings.
        let lines_ptr = match &snap.content {
            Content::Synced { lines, .. } => Arc::as_ptr(lines) as usize,
            Content::Loading => 1,
            Content::NoLyrics => 2,
            Content::Nothing => 0,
        };
        let sig = (playing, song.map(|s| s.id.clone()).unwrap_or_default(), lines_ptr, cfg.clone());
        let seeked = self.last_snap.is_some_and(|(p, at, was_playing)| {
            let expected = if was_playing { p + at.elapsed().as_secs_f64() } else { p };
            (pos_secs - expected).abs() > SEEK_JUMP_SECS
        });
        let changed = self.last.as_ref() != Some(&sig) || seeked;
        self.last = Some(sig);
        self.last_snap = Some((snap.pos_secs, snap.at, snap.playing));
        if let Ok(mut g) = self.shared.lock() {
            g.snap = Some(snap);
        }
        if changed {
            ctx.request_repaint_of(viewport_id());
        }

        let size = window_size(cfg);
        // "Reset position": back to the default spot.
        let reset = self.had_position && cfg.position.is_none() && self.open_pos.is_some();
        self.had_position = cfg.position.is_some();
        if reset {
            self.open_pos = None;
        }
        let pos = *self.open_pos.get_or_insert_with(|| {
            cfg.position.unwrap_or_else(|| {
                // bottom centre of the monitor the main window is on
                let mon = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
                [((mon.x - size.x) / 2.0).max(0.0), (mon.y - size.y - 96.0).max(0.0)]
            })
        });
        let can_resize = resizable(cfg);
        let builder = ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_resizable(can_resize)
            .with_has_shadow(false)
            .with_inner_size(size)
            .with_min_inner_size(min_window_size(cfg))
            .with_position(pos);

        let id = viewport_id();
        let shared = self.shared.clone();
        ctx.show_viewport_deferred(id, builder, move |ui, _class| child_ui(ui, &shared));
        if reset {
            ctx.send_viewport_cmd_to(id, ViewportCommand::OuterPosition(pos.into()));
        }

        // Make sure lock / size changes reach an already open window.
        let key = (cfg.locked, [size.x.round() as u32, size.y.round() as u32], can_resize);
        if self.applied != Some(key) {
            if self.applied.is_some() {
                ctx.send_viewport_cmd_to(id, ViewportCommand::Resizable(can_resize));
                ctx.send_viewport_cmd_to(id, ViewportCommand::MinInnerSize(min_window_size(cfg)));
                ctx.send_viewport_cmd_to(id, ViewportCommand::InnerSize(size));
            }
            self.applied = Some(key);
            ctx.request_repaint_of(id);
        }
    }

    /// What the user did since the last call.
    pub fn take(&mut self) -> Output {
        self.shared.lock().map(|mut g| std::mem::take(&mut g.out)).unwrap_or_default()
    }

    fn content(&mut self, lyrics_enabled: bool, lyrics: &LyricsState, song: Option<&Song>) -> Content {
        let Some(song) = song else { return Content::Nothing };
        if !lyrics_enabled {
            return Content::NoLyrics;
        }
        match lyrics {
            LyricsState::Idle | LyricsState::Loading => Content::Loading,
            LyricsState::NotFound | LyricsState::Error(_) => Content::NoLyrics,
            LyricsState::Loaded(l) => {
                if l.lines.is_empty() || !matches!(l.sync, SyncKind::Line | SyncKind::Word) {
                    return Content::NoLyrics;
                }
                let key = (song.id.clone(), l.lines.as_ptr() as usize, l.lines.len());
                if self.lines_key.as_ref() != Some(&key) {
                    self.lines = Arc::new(l.lines.clone());
                    self.lines_key = Some(key);
                }
                Content::Synced { lines: self.lines.clone(), words: l.sync == SyncKind::Word }
            }
        }
    }
}

/// The floating window's own pass.
fn child_ui(ui: &mut Ui, shared: &Mutex<Shared>) {
    let ctx = ui.ctx().clone();
    let Some(snap) = shared.lock().ok().and_then(|g| g.snap.clone()) else { return };

    // Alt+F4 on the overlay = close it (the app turns the setting off).
    let mut actions = Vec::new();
    if ctx.input(|i| i.viewport().close_requested()) {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        actions.push(FloatAction::Close);
    }

    let now = snap.now_secs();
    let interactive = !snap.cfg.locked;
    actions.extend(paint(ui, &snap, now, interactive));
    if tracing_enabled()
        && let Ok(mut g) = shared.lock()
        && g.traced.is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
    {
        g.traced = Some(Instant::now());
        tracing::info!(target: "floating", age_ms = snap.at.elapsed().as_millis() as u64, snap_pos = snap.pos_secs, now, playing = snap.playing, "floating window pass");
    }

    let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
    let moved_to = outer.map(|r| [r.min.x.round(), r.min.y.round()]);
    let resized_to = inner.filter(|_| snap.cfg.layout != FloatingLayout::Bar).map(|r| {
        let s = r.size() - Vec2::splat(MARGIN * 2.0);
        [s.x.round(), s.y.round()]
    });
    if let Ok(mut g) = shared.lock() {
        let cfg = g.snap.as_ref().map(|s| s.cfg.clone());
        if moved_to.is_some() && moved_to != cfg.as_ref().and_then(|c| c.position) {
            g.out.moved_to = moved_to;
        }
        if let (Some(size), Some(cfg)) = (resized_to, cfg.as_ref()) {
            let current = if cfg.layout == FloatingLayout::Wide { cfg.wide_size } else { cfg.tall_size };
            if (size[0] - current[0]).abs() >= 1.0 || (size[1] - current[1]).abs() >= 1.0 {
                g.out.resized_to = Some(size);
            }
        }
        if !actions.is_empty() {
            g.out.actions.extend(actions);
        }
        if !g.out.actions.is_empty() || g.out.resized_to.is_some() {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
    if let Some(after) = next_repaint(&snap, now) {
        ctx.request_repaint_after(after);
    }
}

/// When this window needs to draw again: ≤ 30 fps while a word fills or a
/// record spins, otherwise at the next line (and twice a second for the
/// progress bar of the large layouts).
fn next_repaint(snap: &Snapshot, now: f64) -> Option<Duration> {
    if !snap.playing {
        return None;
    }
    let fill = Duration::from_millis(33).max(crate::ui::pace::frame_interval());
    let large = snap.cfg.layout != FloatingLayout::Bar;
    if large && snap.cfg.artwork == FloatingArtwork::Vinyl {
        return Some(fill);
    }
    let progress = large.then_some(Duration::from_millis(500));
    let Content::Synced { lines, words } = &snap.content else { return progress };
    if *words {
        return Some(fill);
    }
    let q = now + snap.offset_ms as f64 / 1000.0;
    let next = lines.iter().find(|l| l.time > q).map(|l| Duration::from_secs_f64((l.time - q).clamp(0.03, 1.0)));
    match (next, progress) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

// ---------------------------------------------------------------------------
// Drawing (also used by the debug demo)
// ---------------------------------------------------------------------------

/// The lyric rows around the sung line.
pub(crate) struct Rows<'a> {
    /// Current line (None = show the fallback text).
    pub line: Option<&'a LyricLine>,
    pub index: Option<usize>,
    /// The line before the sung one.
    pub prev: Option<&'a str>,
    /// The next non-empty lines (up to three).
    pub upcoming: Vec<&'a str>,
    /// (first row, second row) when there is no sung line.
    pub fallback: (String, String),
    pub word_fill: bool,
}

fn rows<'a>(snap: &'a Snapshot, now: f64) -> Rows<'a> {
    let title_line = || {
        let t = if snap.title.is_empty() { "Mochy Music".to_string() } else { format!("♪  {}", snap.title) };
        (t, snap.artist.clone())
    };
    let empty = |fallback: (String, String)| Rows { line: None, index: None, prev: None, upcoming: Vec::new(), fallback, word_fill: false };
    match &snap.content {
        Content::Nothing => empty(("Mochy Music".into(), tr("Nothing playing").into())),
        Content::Loading => empty((title_line().0, tr("Looking for lyrics…").into())),
        Content::NoLyrics => empty(title_line()),
        Content::Synced { lines, words } => {
            let idx = active_line_index(lines, now, snap.offset_ms);
            let from = idx.map_or(0, |i| i + 1).min(lines.len());
            let upcoming: Vec<&str> = lines[from..].iter().map(|l| l.text.trim()).filter(|t| !t.is_empty()).take(3).collect();
            let prev = idx.and_then(|i| lines[..i].iter().rev().map(|l| l.text.trim()).find(|t| !t.is_empty()));
            match idx {
                Some(i) => Rows { line: Some(&lines[i]), index: Some(i), prev, upcoming, fallback: title_line(), word_fill: *words },
                // before the first line: the song, then the first lines below
                None => Rows { line: None, index: None, prev: None, upcoming, fallback: (title_line().0, String::new()), word_fill: false },
            }
        }
    }
}

/// Paint the overlay into `ui`'s whole rect; returns the clicked actions.
pub fn paint(ui: &mut Ui, snap: &Snapshot, now: f64, interactive: bool) -> Vec<FloatAction> {
    let mut actions = Vec::new();
    let ctx = ui.ctx().clone();
    let full = ui.max_rect();
    let card = full.shrink(MARGIN);

    let hovered = interactive && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| full.contains(p));
    let hover_t = ctx.animate_bool_with_time(ui.scope_id().with("fl_hover"), hovered, 0.18);

    // Drag anywhere on the card (buttons drawn later take their clicks first).
    if interactive {
        let drag = ui.interact(card, ui.scope_id().with("fl_drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    let cfg = &snap.cfg;
    let mut view = layouts::View {
        snap,
        now,
        rows: rows(snap, now),
        sk: skin::Skin::of(cfg.theme, cfg.opacity, snap.accent),
        hover_t,
        spin: now,
    };
    match cfg.layout {
        FloatingLayout::Bar => layouts::bar(ui, &view, card, &mut actions),
        FloatingLayout::Wide => layouts::wide(ui, &mut view, card, &mut actions),
        FloatingLayout::Tall => layouts::tall(ui, &mut view, card, &mut actions),
    }
    if cfg.locked {
        lock_badge(ui, full, card, &mut actions);
    }
    actions
}

/// Hovering the padlock this long unlocks (a stray pass of the mouse doesn't).
const UNLOCK_DWELL_SECS: f64 = 0.5;

/// Locked: a small padlock in the top-right corner. It shows faintly, wakes
/// when the pointer is over the widget, and unlocks after the pointer rests
/// on it (a ring fills meanwhile) or on a click.
fn lock_badge(ui: &mut Ui, full: egui::Rect, card: egui::Rect, actions: &mut Vec<FloatAction>) {
    let ctx = ui.ctx().clone();
    let r = 11.0;
    let c = egui::pos2(card.right() - r - 4.0, card.top() + r + 4.0);
    let hit = egui::Rect::from_center_size(c, Vec2::splat(r * 2.0 + 8.0));
    let resp = ui.interact(hit, ui.scope_id().with("fl_unlock"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let near = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| full.contains(p));
    let wake = ctx.animate_bool_with_time(ui.scope_id().with("fl_unlock_wake"), near, 0.2);
    let over = ctx.animate_bool_with_time(ui.scope_id().with("fl_unlock_over"), resp.hovered(), 0.12);

    // dwell timer
    let key = ui.scope_id().with("fl_unlock_since");
    let now = ctx.input(|i| i.time);
    let since: Option<f64> = ctx.data(|d| d.get_temp(key));
    let progress = match (resp.hovered(), since) {
        (true, Some(t0)) => ((now - t0) / UNLOCK_DWELL_SECS).clamp(0.0, 1.0) as f32,
        (true, None) => {
            ctx.data_mut(|d| d.insert_temp(key, now));
            0.0
        }
        (false, _) => {
            ctx.data_mut(|d| d.remove::<f64>(key));
            0.0
        }
    };
    if resp.hovered() && progress < 1.0 {
        ctx.request_repaint();
    }

    let p = ui.painter();
    let alpha = 0.45 + 0.3 * wake + 0.25 * over;
    p.circle_filled(c, r + 2.0 * over, egui::Color32::from_black_alpha((150.0 * alpha) as u8));
    p.circle_stroke(c, r + 2.0 * over, egui::Stroke::new(1.0, egui::Color32::from_white_alpha((60.0 * alpha) as u8)));
    draw::lock_glyph(p, c, egui::Color32::from_white_alpha((255.0 * alpha) as u8));
    if progress > 0.0 {
        let rr = r + 4.0;
        let steps = 40;
        let pts: Vec<egui::Pos2> = (0..=((steps as f32 * progress) as usize))
            .map(|k| {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * k as f32 / steps as f32;
                c + egui::vec2(a.cos(), a.sin()) * rr
            })
            .collect();
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts, egui::Stroke::new(2.0, egui::Color32::WHITE)));
        }
    }
    if resp.clicked() || progress >= 1.0 {
        ctx.data_mut(|d| d.remove::<f64>(key));
        actions.push(FloatAction::Unlock);
    }
}

/// A small preview of a theme for the settings picker.
pub fn theme_swatch(ui: &mut Ui, theme: FloatingTheme, accent: Color32, selected: bool) -> egui::Response {
    let size = vec2(104.0, 62.0);
    let (rect, resp) = ui.allocate_exact_size(size + vec2(0.0, 18.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    let area = egui::Rect::from_min_size(rect.min, size);
    // a wallpaper so glass and text-only read
    draw::gradient_rounded(p, area, 10.0, |t| draw::lerp(Color32::from_rgb(0x3B, 0x5B, 0x8C), Color32::from_rgb(0xD8, 0x9A, 0x6A), t));
    let sk = skin::Skin::of(theme, 0.85, accent);
    let card = area.shrink2(vec2(10.0, 14.0));
    draw::card(p, card, sk.radius.min(card.height() / 2.0) * 0.6, &sk, 0.0);
    let font = sk.line_font.id(ui.ctx(), 13.0);
    let at = egui::pos2(card.left() + 8.0, card.top() + 5.0);
    let galley = p.layout_no_wrap("Aa".into(), font, sk.text);
    p.galley(at, galley, sk.text);
    p.rect_filled(egui::Rect::from_min_size(egui::pos2(card.left() + 8.0, card.bottom() - 10.0), vec2(card.width() * 0.55, 3.0)), 2, sk.dim);
    if selected {
        p.rect_stroke(area.expand(2.0), 12, egui::Stroke::new(2.0, crate::ui::theme::readable_on_black(accent)), egui::StrokeKind::Outside);
    }
    let label_c = if selected { Color32::WHITE } else { Color32::from_gray(170) };
    p.text(egui::pos2(area.center().x, area.bottom() + 9.0), egui::Align2::CENTER_CENTER, skin::theme_label(theme), egui::FontId::proportional(11.5), label_c);
    resp
}

// ---------------------------------------------------------------------------
// Debug-only preview: `mochy-app --floating-lyrics-demo <dir>` renders every
// theme and layout over a wallpaper-like background to PNGs (no data touched).
// ---------------------------------------------------------------------------

#[cfg(debug_assertions)]
pub mod demo {
    use super::*;
    use egui::{Rect, pos2};
    use mochy_core::settings::FloatingDevice;
    use mochy_lyrics::LyricWord;

    fn sample_lines() -> Vec<LyricLine> {
        let words = |t0: f64, text: &str| -> Vec<LyricWord> {
            let parts: Vec<&str> = text.split(' ').collect();
            parts
                .iter()
                .enumerate()
                .map(|(k, w)| LyricWord { start: t0 + k as f64 * 0.45, end: t0 + k as f64 * 0.45 + 0.42, text: if k + 1 < parts.len() { format!("{w} ") } else { (*w).to_string() } })
                .collect()
        };
        let mk = |t: f64, text: &str| LyricLine { time: t, text: text.into(), words: words(t, text), ..Default::default() };
        vec![
            mk(0.0, "Em ơi Hà Nội phố"),
            mk(4.0, "Ta còn em mùi hoàng lan"),
            mk(8.0, "Ta còn em mùi hoa sữa"),
            mk(12.0, "Con đường vắng rì rào cơn mưa nhỏ"),
            mk(16.0, "Ai đó đã đi qua"),
        ]
    }

    /// (file, window size, items: (cfg, rect))
    type Shot = (&'static str, Vec2, Vec<(FloatingLyricsSettings, Rect)>);

    fn shots() -> Vec<Shot> {
        let mut out = Vec::new();
        // every theme as a bar
        let mut bars = Vec::new();
        let mut y = 10.0;
        for (k, theme) in FloatingTheme::ALL.into_iter().enumerate() {
            // the first one locked, to show the corner padlock
            let cfg = FloatingLyricsSettings { enabled: true, theme, width: 700.0, locked: k == 0, ..Default::default() };
            let s = window_size(&cfg);
            bars.push((cfg, Rect::from_min_size(pos2(10.0, y), s)));
            y += s.y - 6.0;
        }
        out.push(("bars", vec2(720.0, y + 16.0), bars));
        // wide cards
        let wide = [
            (FloatingTheme::Ios, FloatingArtwork::Cover),
            (FloatingTheme::Glass, FloatingArtwork::Backdrop),
            (FloatingTheme::Spotify, FloatingArtwork::Vinyl),
            (FloatingTheme::NeoBrutal, FloatingArtwork::Cover),
            (FloatingTheme::MacOs, FloatingArtwork::Vinyl),
            (FloatingTheme::Editorial, FloatingArtwork::Hidden),
        ];
        let mut items = Vec::new();
        for (k, (theme, artwork)) in wide.into_iter().enumerate() {
            let cfg = FloatingLyricsSettings { enabled: true, theme, artwork, layout: FloatingLayout::Wide, wide_size: [580.0, 230.0], ..Default::default() };
            let s = window_size(&cfg);
            items.push((cfg, Rect::from_min_size(pos2(10.0 + (k % 2) as f32 * (s.x + 10.0), 10.0 + (k / 2) as f32 * (s.y + 6.0)), s)));
        }
        out.push(("wide", vec2(1250.0, 800.0), items));
        // tall cards
        let tall = [
            (FloatingTheme::Ios, FloatingArtwork::Cover, FloatingDevice::Plain),
            (FloatingTheme::RetroY2k, FloatingArtwork::Cover, FloatingDevice::Phone),
            (FloatingTheme::Minimal, FloatingArtwork::Cover, FloatingDevice::Pod),
            (FloatingTheme::Editorial, FloatingArtwork::Cover, FloatingDevice::Plain),
            (FloatingTheme::Spotify, FloatingArtwork::Vinyl, FloatingDevice::Phone),
            (FloatingTheme::NeoBrutal, FloatingArtwork::Cover, FloatingDevice::Pod),
        ];
        let mut items = Vec::new();
        for (k, (theme, artwork, device)) in tall.into_iter().enumerate() {
            let cfg = FloatingLyricsSettings { enabled: true, theme, artwork, device, layout: FloatingLayout::Tall, tall_size: [300.0, 560.0], ..Default::default() };
            let s = window_size(&cfg);
            items.push((cfg, Rect::from_min_size(pos2(10.0 + k as f32 * (s.x + 4.0), 10.0), s)));
        }
        out.push(("tall", vec2(2000.0, 620.0), items));
        out
    }

    struct Demo {
        dir: std::path::PathBuf,
        logo: Option<TextureHandle>,
        step: usize,
        frames: u32,
    }

    impl eframe::App for Demo {
        fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            let accent = Color32::from_rgb(0x3E, 0x7C, 0xB1);
            crate::ui::theme::apply(&ctx, Color32::from_rgb(0xE9, 0x4B, 0x8A), false);
            let shots = shots();
            let Some((name, size, items)) = shots.get(self.step) else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            };
            if self.frames == 0 {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(*size));
            }
            let full = ui.max_rect();
            draw::gradient_rounded(ui.painter(), full, 0.0, |t| draw::lerp(Color32::from_rgb(0x3B, 0x5B, 0x8C), Color32::from_rgb(0xD8, 0x9A, 0x6A), t));
            for (k, (cfg, rect)) in items.iter().enumerate() {
                let snap = Snapshot {
                    content: Content::Synced { lines: Arc::new(sample_lines()), words: true },
                    title: "Hà Nội Mùa Vắng Những Cơn Mưa".into(),
                    artist: "Mochy".into(),
                    cover: self.logo.clone(),
                    pos_secs: 5.1,
                    duration: 214.0,
                    at: Instant::now(),
                    playing: false,
                    offset_ms: 0,
                    cfg: cfg.clone(),
                    accent,
                };
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(*rect).id_salt(("fl_demo", k)));
                let _ = paint(&mut child, &snap, 5.1, false);
            }
            self.frames += 1;
            ctx.request_repaint();
            if self.frames == 40 {
                let path = self.dir.join(format!("floating_{name}.png"));
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let buf: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
                    if let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                        let _ = rgba.save(&path);
                    }
                })));
            } else if self.frames >= 50 {
                self.step += 1;
                self.frames = 0;
            }
        }
    }

    pub fn run(dir: std::path::PathBuf, logo_png: &'static [u8]) {
        let _ = std::fs::create_dir_all(&dir);
        crate::ui::i18n::set_lang(mochy_core::settings::Language::Vi);
        let options = eframe::NativeOptions {
            viewport: ViewportBuilder::default().with_inner_size([720.0, 800.0]).with_title("floating lyrics demo"),
            ..Default::default()
        };
        let _ = eframe::run_native(
            "floating lyrics demo",
            options,
            Box::new(move |cc| {
                let logo = image::load_from_memory(logo_png).ok().map(|i| {
                    let i = i.to_rgba8();
                    let img = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i);
                    cc.egui_ctx.load_texture("demo_logo", img, egui::TextureOptions::LINEAR)
                });
                Ok(Box::new(Demo { dir, logo, step: 0, frames: 0 }))
            }),
        );
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: f64, text: &str) -> LyricLine {
        LyricLine { time: t, text: text.into(), ..Default::default() }
    }

    fn snap(pos: f64, playing: bool, words: bool) -> Snapshot {
        Snapshot {
            content: Content::Synced { lines: Arc::new(vec![line(1.0, "one"), line(4.0, "two"), line(8.0, "three"), line(9.0, ""), line(10.0, "four")]), words },
            title: "Song".into(),
            artist: "Artist".into(),
            cover: None,
            pos_secs: pos,
            duration: 200.0,
            at: Instant::now(),
            playing,
            offset_ms: 0,
            cfg: FloatingLyricsSettings::default(),
            accent: Color32::WHITE,
        }
    }

    #[test]
    fn picks_the_sung_line_and_its_neighbours() {
        let s = snap(4.5, true, false);
        let r = rows(&s, 4.5);
        assert_eq!(r.line.map(|l| l.text.as_str()), Some("two"));
        assert_eq!(r.prev, Some("one"));
        // empty lines (instrumental breaks) are skipped in the upcoming list
        assert_eq!(r.upcoming, vec!["three", "four"]);
        // before the first line: the song title, the first line below
        let r = rows(&s, 0.2);
        assert!(r.line.is_none());
        assert_eq!(r.upcoming.first(), Some(&"one"));
        assert!(r.fallback.0.contains("Song"));
    }

    #[test]
    fn repaints_at_the_next_line_or_while_words_fill() {
        // line-synced bar: wake up when the next line starts
        let d = next_repaint(&snap(3.0, true, false), 3.0).unwrap();
        assert!((d.as_secs_f64() - 1.0).abs() < 0.01, "{d:?}");
        let d = next_repaint(&snap(3.7, true, false), 3.7).unwrap();
        assert!((d.as_secs_f64() - 0.3).abs() < 0.01, "{d:?}");
        // word-synced: a steady fill rate (≤ 30 fps)
        assert!(next_repaint(&snap(3.0, true, true), 3.0).unwrap() >= Duration::from_millis(33));
        // paused: nothing to animate (the app wakes the window on resume)
        assert!(next_repaint(&snap(3.0, false, true), 3.0).is_none());
        // large layouts: at least twice a second for the progress bar; vinyl spins
        let mut s = snap(3.0, true, false);
        s.cfg.layout = FloatingLayout::Wide;
        assert!(next_repaint(&s, 3.0).unwrap() <= Duration::from_millis(500));
        s.cfg.artwork = FloatingArtwork::Vinyl;
        assert!(next_repaint(&s, 3.0).unwrap() <= Duration::from_millis(200));
    }

    #[test]
    fn stale_snapshots_stop_instead_of_drifting() {
        let mut s = snap(10.0, true, false);
        s.at = Instant::now() - Duration::from_secs(30);
        assert!(s.now_secs() <= 10.0 + MAX_EXTRAPOLATE_SECS + 1e-6);
        s.playing = false;
        assert_eq!(s.now_secs(), 10.0);
    }

    #[test]
    fn window_size_follows_the_layout() {
        let small = window_size(&FloatingLyricsSettings { font_size: 18.0, ..Default::default() });
        let big = window_size(&FloatingLyricsSettings { font_size: 36.0, ..Default::default() });
        assert!(big.y > small.y);
        let one = window_size(&FloatingLyricsSettings { two_lines: false, ..Default::default() });
        assert!(one.y < window_size(&FloatingLyricsSettings::default()).y);
        let wide = FloatingLyricsSettings { layout: FloatingLayout::Wide, wide_size: [800.0, 300.0], ..Default::default() };
        assert_eq!(window_size(&wide), vec2(800.0, 300.0) + Vec2::splat(MARGIN * 2.0));
        assert!(resizable(&wide));
        assert!(!resizable(&FloatingLyricsSettings { locked: true, ..wide.clone() }));
        assert!(!resizable(&FloatingLyricsSettings::default()));
    }

    #[test]
    fn every_theme_has_readable_text() {
        for theme in FloatingTheme::ALL {
            let sk = skin::Skin::of(theme, 0.82, Color32::from_rgb(200, 60, 90));
            assert!(sk.text.a() > 200, "{theme:?}");
            assert_ne!(sk.text, sk.dim, "{theme:?}");
        }
    }
}

#[cfg(test)]
mod word_tests {
    use super::draw::word_tokens;
    use mochy_lyrics::{LyricLine, LyricWord};

    fn w(text: &str, start: f64) -> LyricWord {
        LyricWord { start, end: start + 0.5, text: text.into() }
    }

    #[test]
    fn spaces_come_from_the_line_text() {
        // providers often send bare words; the gaps live in the line text
        let line = LyricLine { time: 0.0, text: "Em ơi Hà Nội".into(), words: vec![w("Em", 0.0), w("ơi", 0.5), w("Hà", 1.0), w("Nội", 1.5)], ..Default::default() };
        let t = word_tokens(&line, 0.75, true);
        let joined: String = t.iter().map(|k| if k.space_after { format!("{} ", k.text) } else { k.text.clone() }).collect();
        assert_eq!(joined, "Em ơi Hà Nội");
        assert_eq!(t[0].fill, 1.0);
        assert!((t[1].fill - 0.5).abs() < 1e-6);
        assert_eq!(t[2].fill, 0.0);
        assert!(!t.last().unwrap().space_after);
    }

    #[test]
    fn words_with_their_own_spaces_and_cjk() {
        let line = LyricLine { time: 0.0, text: "Hello world".into(), words: vec![w("Hello ", 0.0), w("world", 0.5)], ..Default::default() };
        let t = word_tokens(&line, 0.0, true);
        assert_eq!(t[0].text, "Hello");
        assert!(t[0].space_after);
        // Japanese: no spaces anywhere → stays joined
        let line = LyricLine { time: 0.0, text: "夜に駆ける".into(), words: vec![w("夜に", 0.0), w("駆ける", 0.5)], ..Default::default() };
        assert!(word_tokens(&line, 0.0, true).iter().all(|k| !k.space_after));
        // line-synced: the whole line as one token
        let t = word_tokens(&line, 0.0, false);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].fill, 1.0);
    }
}
