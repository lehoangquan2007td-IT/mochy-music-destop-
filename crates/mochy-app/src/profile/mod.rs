//! Profiles and the Mochy page (port of the Android app's
//! `ui/screens/settings/ProfileScreen.kt`, `ui/screens/profile/`,
//! `ui/screens/profiles/` and `profiles/`).
//!
//! * The **Mochy page** ([`Route::Mochy`], opened from the profile avatar at
//!   the top right): greeting, the profile ID card (tilts with the mouse,
//!   pull the header down to flip it and scratch off its barcode for the
//!   monthly recap), total listening time, version / about, the developers,
//!   Discord, and the way into Settings.
//! * The **profile page** opening out of the card (`user_page.rs`).
//! * **Profiles**: several people on one PC, each with their own data
//!   (`mochy_storage::profiles`), a passcode lock, switching (the app
//!   restarts into the other profile) and "who's listening?" at startup.

pub mod card;
mod kit;
mod mochy_page;
mod sheets;
mod user_page;
mod whos;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, Rect, Response, Sense, TextureHandle, Ui, vec2};
use mochy_core::models::{Artist, Playlist, Song};
use mochy_storage::profiles::{self as store, Profile, Registry};

use crate::actions::{Action, Ctx};
use crate::images::ImageSrc;
use crate::nav::Route;
use crate::services::Services;
use crate::ui::i18n::{is_vi, tr};

pub use kit::Clock;

/// What the profile screens ask the app to do.
#[derive(Debug, Clone)]
pub enum ProfileEvent {
    Navigate(Route),
    /// Open the recap story of this month (`false`) or the last (`true`).
    OpenRecap { previous_month: bool },
    /// The version card: check for updates (the update window shows the result).
    CheckUpdates,
    /// The version card's "Update" capsule.
    ShowUpdate,
    /// Quit; [`on_exit`] starts the app again as the chosen profile.
    Restart,
    Toast(String),
}

/// What the page shows from the app's own state this frame.
pub struct PageArgs<'a> {
    pub history: &'a [Song],
    pub playlists: &'a [Playlist],
    pub liked_count: usize,
    /// "Version x is out" when an update is available.
    pub update: Option<String>,
}

// ---------------------------------------------------------------------------
// Background jobs
// ---------------------------------------------------------------------------

/// A result some thread fills in later.
pub(crate) struct Task<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Self {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let v = f();
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            ctx.request_repaint();
        });
        Task(slot)
    }

    pub fn poll(&self) -> Option<T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

// ---------------------------------------------------------------------------
// Listening numbers (DB thread)
// ---------------------------------------------------------------------------

/// One "Total listens" card: different songs and time over a span.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    /// "ALL TIME" / "THIS MONTH" / "THIS WEEK".
    pub label: &'static str,
    pub songs: u32,
    pub ms: i64,
}

/// Everything the Mochy and profile pages count from the play history.
#[derive(Debug, Clone, Default)]
pub struct ProfileStats {
    pub totals: [Totals; 3],
    pub top_artists: Vec<Artist>,
    /// Local `YYYY-MM-DD` of the first play.
    pub first_day: Option<String>,
    /// Local `YYYY-MM-DD` now.
    pub today: String,
    pub month_songs: u32,
    pub prev_month_songs: u32,
}

fn compute_stats(db: &mochy_storage::Db, now: i64) -> mochy_storage::StorageResult<ProfileStats> {
    use mochy_storage::StatsPeriod;
    let all = db.stats_summary(0, now + 1)?;
    let (mf, mt) = db.stats_period_bounds(StatsPeriod::Month, 0, now)?;
    let month = db.stats_summary(mf, mt)?;
    let (pf, pt) = db.stats_period_bounds(StatsPeriod::Month, 1, now)?;
    let prev = db.stats_summary(pf, pt)?;
    let (wf, wt) = db.stats_period_bounds(StatsPeriod::Week, 0, now)?;
    let week = db.stats_summary(wf, wt)?;
    let top_artists = db
        .top_artists_between(0, now + 1, 12)?
        .into_iter()
        .map(|a| {
            let mut ar = a.artist;
            if ar.thumbnail_url.is_none() {
                ar.thumbnail_url = a.fallback_thumbnail;
            }
            ar
        })
        .collect();
    Ok(ProfileStats {
        totals: [
            Totals { label: "ALL TIME", songs: all.songs, ms: all.total_ms },
            Totals { label: "THIS MONTH", songs: month.songs, ms: month.total_ms },
            Totals { label: "THIS WEEK", songs: week.songs, ms: week.total_ms },
        ],
        top_artists,
        first_day: db.first_event_time()?.map(|t| db.local_day(t)).transpose()?,
        today: db.local_day(now)?,
        month_songs: month.songs,
        prev_month_songs: prev.songs,
    })
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The four greetings (Android `MochyGreeting`).
pub const GREETINGS: [&str; 4] = ["Hello again", "Hey", "Welcome back", "Good to see you"];

/// A new greeting after the app comes back (never the same one twice in a row).
pub fn next_greeting(current: usize, random: u64) -> usize {
    let n = GREETINGS.len();
    (current + 1 + (random % (n as u64 - 1)) as usize) % n
}

/// "Hello again, Linh!" (or "…, there!" without a name).
pub fn greeting_text(index: usize, name: &str) -> String {
    let who = if name.trim().is_empty() { tr("there") } else { name.trim() };
    format!("{}, {}!", tr(GREETINGS[index % GREETINGS.len()]), who)
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

fn parse_day(day: &str) -> Option<(i32, u32, u32)> {
    let mut it = day.split('-');
    let y = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.get(..2)?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// `YYYY-MM-DD` → "Dec 5, 2026" / "5 tháng 12, 2026" (Android's medium date).
pub fn format_day(day: &str) -> String {
    format_day_in(day, is_vi())
}

fn format_day_in(day: &str, vi: bool) -> String {
    let Some((y, m, d)) = parse_day(day) else { return day.to_string() };
    if vi { format!("{d} tháng {m}, {y}") } else { format!("{} {d}, {y}", &MONTHS[m as usize - 1][..3]) }
}

/// The recap the barcode leads to, or why there isn't one yet (Android
/// `RecapRepository.recapByTheRules`: the 1st and 2nd still show last
/// month's; a month needs 10 different songs).
#[derive(Debug, Clone, PartialEq)]
pub enum RecapState {
    Ready { previous_month: bool, year: i32, month: u32 },
    /// Opens on the 3rd of `month` with enough songs.
    NotUntil { month: u32 },
    /// This many more songs this month.
    Missing(u32),
    /// The date couldn't be read.
    NoPlays,
}

const RECAP_FIRST_DAY: u32 = 3;
const RECAP_MIN_SONGS: u32 = 10;

pub fn recap_state(today: &str, month_songs: u32, prev_month_songs: u32) -> RecapState {
    let Some((y, m, d)) = parse_day(today) else { return RecapState::NoPlays };
    if d < RECAP_FIRST_DAY {
        let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
        if prev_month_songs >= RECAP_MIN_SONGS {
            return RecapState::Ready { previous_month: true, year: py, month: pm };
        }
        return RecapState::NotUntil { month: m };
    }
    if month_songs >= RECAP_MIN_SONGS {
        return RecapState::Ready { previous_month: false, year: y, month: m };
    }
    RecapState::Missing(RECAP_MIN_SONGS - month_songs)
}

/// Why the barcode didn't scan, for under the card.
pub fn recap_not_yet_text(r: &RecapState) -> String {
    match r {
        RecapState::Ready { .. } => String::new(),
        RecapState::NotUntil { month } => {
            let m = (*month as usize).clamp(1, 12);
            let date = if is_vi() { format!("{RECAP_FIRST_DAY} {}", tr(MONTHS[m - 1])) } else { format!("{} {RECAP_FIRST_DAY}", MONTHS[m - 1]) };
            tr("on {date}, once you've played {n} songs").replace("{date}", &date).replace("{n}", &RECAP_MIN_SONGS.to_string())
        }
        RecapState::Missing(n) => {
            let key = if *n == 1 { "when you've played {n} more song this month" } else { "when you've played {n} more songs this month" };
            tr(key).replace("{n}", &n.to_string())
        }
        RecapState::NoPlays => tr("once you've played a song").to_string(),
    }
}

/// "26" + "Hours", or "42" + "Mins" under an hour (the unit is an English
/// key for `tr`).
pub fn time_figure(ms: i64) -> (String, &'static str) {
    let minutes = (ms / 60_000).max(0);
    if minutes < 60 {
        return (minutes.to_string(), if minutes == 1 { "Min" } else { "Mins" });
    }
    let hours = minutes / 60;
    (hours.to_string(), if hours == 1 { "Hour" } else { "Hours" })
}

// ---------------------------------------------------------------------------
// The avatar button (top right; Search should show it too)
// ---------------------------------------------------------------------------

/// The open profile's picture + name, for [`avatar_button`] (which can be
/// drawn from pages that don't own the profile state).
static LOOK: Mutex<Option<(Option<PathBuf>, String)>> = Mutex::new(None);

/// The profile avatar: the open profile's picture in a circle (a person
/// icon without one). Click → the Mochy page. Android `SearchAvatar`.
pub fn avatar_button(ui: &mut Ui, cx: &mut Ctx, size: f32) -> Response {
    let (path, name) = LOOK.lock().ok().and_then(|l| l.clone()).unwrap_or((None, String::new()));
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if ui.is_rect_visible(rect) {
        let tex = path.as_ref().and_then(|p| cx.images.get(&ImageSrc::Local(p.clone()), 128));
        let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
        let k = 1.0 - 0.06 * kit::press(ui, &resp);
        let r = Rect::from_center_size(rect.center(), rect.size() * k);
        if tex.is_some() {
            kit::photo(ui.painter(), r, tex.as_ref(), kit::PHOTO_GREY, None, 1.0);
        } else {
            ui.painter().circle_filled(r.center(), r.width() / 2.0, Color32::from_rgb(0x2A, 0x2A, 0x2D));
            kit::glyph(ui.painter(), Rect::from_center_size(r.center(), r.size() * 0.5), kit::Glyph::Person, crate::widgets::TEXT_DIM);
        }
        if hover > 0.0 {
            ui.painter().circle_stroke(r.center(), r.width() / 2.0 + 1.5, egui::Stroke::new(2.0, Color32::from_white_alpha((90.0 * hover) as u8)));
        }
    }
    let tip = if name.trim().is_empty() { tr("Profile").to_string() } else { name };
    let resp = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        cx.act(Action::Navigate(Route::Mochy));
    }
    resp
}

// ---------------------------------------------------------------------------
// Restart
// ---------------------------------------------------------------------------

static RELAUNCH: AtomicBool = AtomicBool::new(false);

/// After the window closed: start Mochy again (it opens the profile the
/// list now says, see `mochy_storage::profiles::init`).
pub fn on_exit() {
    if !RELAUNCH.load(Ordering::Relaxed) {
        return;
    }
    match std::env::current_exe() {
        Ok(exe) => {
            // `--after-exit` makes the new process wait for this one to be gone
            if let Err(e) = std::process::Command::new(exe).arg("--after-exit").arg(std::process::id().to_string()).spawn() {
                tracing::error!("couldn't restart Mochy: {e}");
            }
        }
        Err(e) => tracing::error!("couldn't find Mochy to restart it: {e}"),
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

pub struct ProfileUi {
    svc: Services,
    pub(crate) reg: Registry,
    base: PathBuf,
    stats: Option<Arc<ProfileStats>>,
    stats_task: Option<Task<Option<ProfileStats>>>,
    stats_at: Option<Instant>,
    greeting: usize,
    away: bool,
    page: mochy_page::PageState,
    morph: user_page::Morph,
    sheets: sheets::Sheets,
    who: Option<whos::Who>,
    events: Vec<ProfileEvent>,
    art: Option<Art>,
    restarting: bool,
    clock: Clock,
}

/// Pictures that ship with the app: the developers and Discord.
pub(crate) struct Art {
    pub devs: [TextureHandle; 2],
    pub discord: TextureHandle,
}

fn load_art(ctx: &egui::Context) -> Option<Art> {
    let load = |name: &str, bytes: &[u8]| -> Option<TextureHandle> {
        let img = image::load_from_memory(bytes).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &img);
        Some(ctx.load_texture(name, ci, egui::TextureOptions::LINEAR))
    };
    Some(Art {
        devs: [
            load("mochy_dev_idkroo", include_bytes!("../../assets/profile/frame_51_3.webp"))?,
            load("mochy_dev_keycii", include_bytes!("../../assets/profile/dev_keycii.jpg"))?,
        ],
        discord: load("mochy_discord", include_bytes!("../../assets/profile/mochy_discord.webp"))?,
    })
}

/// The original Mochy project's people and links (credit stays with them).
pub(crate) struct DevPerson {
    pub name: &'static str,
    pub bio: &'static str,
    pub links: &'static [(&'static str, &'static str)],
}

pub(crate) const DEV_PEOPLE: [DevPerson; 2] = [
    DevPerson {
        name: "idkroo",
        bio: "ui ux guy here uhh idk what to write here, pls star the repo",
        links: &[("Instagram", "https://www.instagram.com/furfurrfoxx/"), ("Discord", DISCORD_URL), ("Threads", "https://www.threads.net/@furfurrfoxx")],
    },
    DevPerson { name: "Keycii", bio: "Hi hello hi", links: &[] },
];

pub(crate) const DISCORD_URL: &str = "https://discord.gg/NTmqVphbRY";
pub(crate) const MOCHY_REPO: &str = "https://github.com/realidkroo/mochy-music";

impl ProfileUi {
    pub fn new(svc: Services) -> Self {
        let reg = store::load();
        let base = mochy_storage::base_data_dir();
        let ask = store::startup().is_some_and(|s| s.ask_who);
        let me = ProfileUi {
            svc,
            reg,
            base,
            stats: None,
            stats_task: None,
            stats_at: None,
            greeting: 0,
            away: false,
            page: Default::default(),
            morph: Default::default(),
            sheets: Default::default(),
            who: ask.then(whos::Who::default),
            events: Vec::new(),
            art: None,
            restarting: false,
            clock: Clock { now: 0.0, speed: 1.0, animate: true },
        };
        me.publish_look();
        me
    }

    /// The open profile.
    pub(crate) fn active(&self) -> Profile {
        self.reg.active().cloned().unwrap_or_default()
    }

    /// The name the open profile goes by: its own, else the YouTube account's.
    pub(crate) fn display_name(&self) -> String {
        let own = self.active().name;
        if own.trim().is_empty() { crate::account::account_name().unwrap_or_default() } else { own }
    }

    pub(crate) fn avatar_of(&self, p: &Profile) -> Option<PathBuf> {
        store::avatar_path(&self.base, p)
    }

    pub(crate) fn photo_tex(&self, cx: &mut Ctx, p: &Profile) -> Option<TextureHandle> {
        self.avatar_of(p).and_then(|path| cx.images.get(&ImageSrc::Local(path), 256))
    }

    /// The "joined at …" line.
    pub(crate) fn joined_text(&self) -> String {
        let p = self.active();
        let day = p.joined.clone().or_else(|| self.stats.as_ref().and_then(|s| s.first_day.clone().or_else(|| Some(s.today.clone()))));
        tr("joined at {date}").replace("{date}", &day.map(|d| format_day(&d)).unwrap_or_default())
    }

    fn publish_look(&self) {
        let p = self.active();
        if let Ok(mut l) = LOOK.lock() {
            *l = Some((self.avatar_of(&p), self.display_name()));
        }
    }

    /// The list changed on disk (or should be re-read).
    pub(crate) fn set_registry(&mut self, reg: Registry) {
        self.reg = reg;
        self.publish_look();
    }

    pub(crate) fn update_registry(&mut self, change: impl FnOnce(&mut Registry)) -> bool {
        match store::update(change) {
            Ok(r) => {
                self.set_registry(r);
                true
            }
            Err(e) => {
                self.events.push(ProfileEvent::Toast(format!("{}: {e}", tr("Couldn't save the profile"))));
                false
            }
        }
    }

    pub(crate) fn emit(&mut self, e: ProfileEvent) {
        self.events.push(e);
    }

    /// Restart into whoever the list now says is open. `picked`: the next
    /// start opens straight away (false: it must ask who's listening).
    pub(crate) fn restart(&mut self, picked: bool) {
        if self.restarting {
            return;
        }
        self.restarting = true;
        store::mark_next_start(picked);
        RELAUNCH.store(true, Ordering::Relaxed);
        self.events.push(ProfileEvent::Restart);
    }

    pub fn take_events(&mut self) -> Vec<ProfileEvent> {
        std::mem::take(&mut self.events)
    }

    /// Re-count the listening numbers when they're older than a minute (or now).
    fn refresh_stats(&mut self, ctx: &egui::Context, force: bool) {
        if let Some(t) = &self.stats_task
            && let Some(r) = t.poll()
        {
            self.stats_task = None;
            if let Some(s) = r {
                // the card's "joined" day: written once, from the first play
                let active = self.active();
                if active.joined.is_none() {
                    let day = s.first_day.clone().unwrap_or_else(|| s.today.clone());
                    let id = active.id.clone();
                    self.update_registry(|reg| {
                        if let Some(p) = reg.get_mut(&id) {
                            p.joined.get_or_insert(day);
                        }
                    });
                }
                self.stats = Some(Arc::new(s));
            }
        }
        let stale = self.stats_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60));
        if self.stats_task.is_none() && (force || stale) {
            self.stats_at = Some(Instant::now());
            let db = self.svc.db.clone();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
            self.stats_task = Some(Task::spawn(ctx, move || {
                let (tx, rx) = std::sync::mpsc::channel();
                db.run(move |db| {
                    let _ = tx.send(crate::db::log_err("profile stats", compute_stats(db, now)));
                });
                rx.recv_timeout(Duration::from_secs(30)).ok().flatten()
            }));
        }
    }

    /// A play was recorded: the numbers are stale.
    pub fn plays_changed(&mut self) {
        self.stats_at = None;
    }

    /// Once per frame, before drawing: the clock and motion settings
    /// (`speed` = Settings → Animation speed), a new greeting on coming
    /// back (`visible` false while minimised / in the tray), the stats.
    pub fn frame(&mut self, ctx: &egui::Context, visible: bool, speed: f32) {
        self.clock = Clock::new(ctx, speed);
        if !visible {
            self.away = true;
        } else if self.away {
            self.away = false;
            self.greeting = next_greeting(self.greeting, store::random_u64());
        }
        if self.art.is_none() {
            self.art = load_art(ctx);
        }
        self.refresh_stats(ctx, false);
    }

    /// The Mochy page (and the profile page over it). Lays out its own scrolling.
    pub fn show_page(&mut self, ui: &mut Ui, cx: &mut Ctx, args: &PageArgs) {
        let clock = self.clock;
        mochy_page::show(self, ui, cx, args, &clock);
    }

    /// Sheets, the card's flight into the profile sheet and "who's
    /// listening?" — over the whole window. Call after the main UI.
    pub fn show_overlays(&mut self, ctx: &egui::Context, cx: &mut Ctx) {
        let clock = self.clock;
        sheets::show(self, ctx, cx, &clock);
        whos::show(self, ctx, cx, &clock);
    }

    /// Back (Alt+←, Esc, mouse back): closes the top sheet, the profile
    /// page or the pulled-down header first. True when it was used.
    pub fn back(&mut self, on_mochy_page: bool) -> bool {
        let clock = self.clock;
        if self.who.is_some() {
            return whos::back(self);
        }
        if self.sheets.back(&clock) {
            return true;
        }
        if !on_mochy_page {
            return false;
        }
        if self.morph.is_active() {
            self.morph.close(&clock);
            return true;
        }
        mochy_page::back(self, &clock)
    }

    /// The one-time intro: "Edit profile" opens on the ID card's page with the
    /// cursor in the name. `false` (nothing shown) when the open profile
    /// already has a name and a picture.
    pub fn start_intro(&mut self) -> bool {
        let me = self.active();
        if !me.name.trim().is_empty() && me.avatar.is_some() {
            return false;
        }
        sheets::open_edit_focus(self, &me.id, sheets::EditFocus::Name);
        true
    }

    /// "Who's listening?" is up (the app behind it must not react).
    pub fn blocking(&self) -> bool {
        self.who.is_some()
    }

    /// Debug screenshots (`MOCHY_SHOTS`): put the screens in a state.
    #[cfg(debug_assertions)]
    pub fn debug_shot(&mut self, name: &str) {
        let clock = self.clock;
        if !matches!(name, "mochy" | "mochy_expanded" | "mochy_invalid" | "profile_morph" | "profile_page" | "edit_profile" | "profiles_sheet" | "passcode" | "create_profile" | "devs" | "whos_listening" | "whos_unlock") {
            return;
        }
        // every shot starts from a clean page
        self.page = Default::default();
        self.morph = Default::default();
        self.sheets = Default::default();
        self.who = None;
        match name {
            "mochy_expanded" => mochy_page::debug_expand(self, &clock),
            "mochy_invalid" => mochy_page::debug_invalid(self, &clock),
            "profile_page" => self.morph.debug_open(None),
            "profile_morph" => self.morph.debug_open(Some(0.45)),
            "edit_profile" => sheets::debug_open(self, "edit"),
            "profiles_sheet" => sheets::debug_open(self, "profiles"),
            "passcode" => sheets::debug_open(self, "passcode"),
            "create_profile" => sheets::debug_open(self, "create"),
            "devs" => sheets::debug_open(self, "devs"),
            "whos_listening" => {
                self.debug_people();
                self.who = Some(whos::Who::default());
            }
            "whos_unlock" => {
                self.debug_people();
                let id = self.reg.profiles.iter().find(|p| p.has_passcode()).map(|p| p.id.clone());
                let mut w = whos::Who::default();
                if let Some(id) = id {
                    w.debug_unlock(id);
                }
                self.who = Some(w);
            }
            _ => {}
        }
    }

    /// Demo profiles for the picker shots (temporary data dirs only).
    #[cfg(debug_assertions)]
    fn debug_people(&mut self) {
        if self.reg.profiles.len() >= 3 {
            return;
        }
        self.update_registry(|reg| {
            if let Some(a) = reg.profiles.iter_mut().find(|p| p.primary)
                && a.name.is_empty()
            {
                a.name = "Quân".into();
            }
            let mut b = store::new_profile("Linh", 0);
            b.passcode = Some(store::hash_secret("123456", 1000));
            b.question = Some("First cat's name?".into());
            b.answer = Some(store::hash_secret("mochi", 1000));
            reg.profiles.push(b);
            reg.profiles.push(store::new_profile("Minh", 0));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No `set_lang` here: `tr` reads a process-wide language that the i18n
    // test switches while tests run in parallel.

    #[test]
    fn greetings_change_after_coming_back() {
        for cur in 0..4 {
            for r in 0..20u64 {
                let n = next_greeting(cur, r);
                assert!(n < 4 && n != cur);
            }
        }
        // every other greeting is reachable
        let seen: std::collections::HashSet<usize> = (0..50u64).map(|r| next_greeting(0, r)).collect();
        assert_eq!(seen.len(), 3);
        assert_eq!(GREETINGS[0], "Hello again");
    }

    #[test]
    fn dates_and_figures() {
        assert_eq!(format_day_in("2026-12-05", false), "Dec 5, 2026");
        assert_eq!(format_day_in("2026-01-31", true), "31 tháng 1, 2026");
        assert_eq!(format_day_in("bad", false), "bad");
        assert_eq!(format_day_in("2026-13-01", false), "2026-13-01");
        assert_eq!(time_figure(42 * 60_000), ("42".into(), "Mins"));
        assert_eq!(time_figure(26 * 3_600_000 + 5), ("26".into(), "Hours"));
        assert_eq!(time_figure(60_000), ("1".into(), "Min"));
        assert_eq!(time_figure(-5), ("0".into(), "Mins"));
    }

    #[test]
    fn recap_follows_the_android_rules() {
        assert_eq!(recap_state("2026-12-15", 12, 0), RecapState::Ready { previous_month: false, year: 2026, month: 12 });
        assert_eq!(recap_state("2026-01-02", 0, 10), RecapState::Ready { previous_month: true, year: 2025, month: 12 });
        assert_eq!(recap_state("2026-12-15", 7, 50), RecapState::Missing(3));
        assert_eq!(recap_state("2026-12-01", 30, 2), RecapState::NotUntil { month: 12 });
        assert_eq!(recap_state("", 30, 30), RecapState::NoPlays);
    }
}
