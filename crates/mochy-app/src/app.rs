//! eframe application: state, message pump, layout, actions, shortcuts.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align, Color32, Id, Key, Layout, Modifiers, RichText, TextureHandle, Ui, vec2};
use mochy_core::models::Song;
use mochy_core::settings::AppSettings;
use mochy_storage::SettingsStore;

use crate::actions::{Action, Ctx, LoadState};
use crate::controller::{CtlCfg, PlayState, PlayerController, apply_audio_lab};
use crate::ui::i18n::tr;
use crate::db::DbWorker;
use crate::images::{ImageCache, THUMB_PX};
use crate::media_keys::{MediaKey, MediaKeys};
use crate::nav::{LibTab, Nav, Route};
use crate::pages::detail::DetailEvent;
use crate::pages::library::{LibEvent, LibUi};
use crate::pages::now_playing::{NpUi, SideData};
use crate::pages::search::{SearchEvent, SearchState};
use crate::pages::settings::{SettingsCtx, SettingsEvent};
use crate::pages::{self, Data, NowInfo, SideTab};
use crate::services::{AppMsg, Bus, LibraryMsg, ScanMsg, Services};
use crate::ui::audio_lab::AudioLabView;
use crate::ui::lyrics_view::{LyricsState, LyricsView};
use crate::ui::theme;
use crate::widgets::{self, icons, icons::Icon};

pub(crate) const ICON_PNG: &[u8] = include_bytes!("../assets/icon/icon.png");
const SETTINGS_DEBOUNCE: Duration = Duration::from_millis(400);
const TOAST_SECS: f32 = 4.0;

pub fn run(rt: tokio::runtime::Handle, instance: Option<crate::tray::Instance>) -> eframe::Result {
    let store = SettingsStore::open_default();
    // UI agent: no settings file yet = first run (shows the setup once).
    let first_run = !store.path().exists();
    let mut settings = match store.load() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("settings load failed ({e}); using defaults");
            AppSettings::default()
        }
    };
    crate::ui::onboarding::init(&mut settings, first_run);
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Mochy Music")
        .with_app_id("mochy-music")
        // No OS title bar: the app draws its own caption buttons (ui/window_chrome.rs).
        .with_decorations(false)
        .with_min_inner_size([900.0, 600.0])
        .with_inner_size(if settings.misc.window_width >= 900.0 && settings.misc.window_height >= 600.0 {
            [settings.misc.window_width, settings.misc.window_height]
        } else {
            [1280.0, 820.0]
        })
        .with_maximized(settings.misc.window_maximized);
    // Debug screenshots: `MOCHY_SHOTS_SIZE=1900x1000` picks the window size.
    if cfg!(debug_assertions)
        && std::env::var_os("MOCHY_SHOTS").is_some()
        && let Some((w, h)) = std::env::var("MOCHY_SHOTS_SIZE").ok().and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
        })
    {
        vp = vp.with_inner_size([w, h]).with_maximized(false);
    }
    if let Some(icon) = load_icon() {
        vp = vp.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    eframe::run_native(
        "Mochy Music",
        options,
        Box::new(move |cc| Ok(Box::new(MochyApp::new(cc, rt, store, settings, instance)) as Box<dyn eframe::App>)),
    )
}

fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}

struct Toast {
    text: String,
    at: Instant,
}

#[allow(clippy::large_enum_variant)]
enum Dialog {
    NewPlaylist { name: String, add: Option<Song> },
    Rename { id: String, name: String },
    ConfirmDelete { id: String, name: String },
}

pub struct MochyApp {
    svc: Services,
    rx: Receiver<AppMsg>,
    settings: AppSettings,
    /// Last state persisted / applied (change detection).
    settings_seen: AppSettings,
    settings_dirty: Option<Instant>,
    player: PlayerController,
    muted_from: Option<f32>,
    images: ImageCache,
    nav: Nav,
    data: Data,
    search: SearchState,
    lib: LibUi,
    np: NpUi,
    np_open: bool,
    /// Slide of the Now Playing sheet (spring, 0 hidden … 1 open).
    np_sheet: crate::ui::sheet::Sheet,
    /// Page transitions of the main content / the settings pane (ui/motion.rs).
    page_motion: crate::ui::motion::Motion,
    settings_pane: crate::ui::motion::Motion,
    /// The route and history position last drawn (to tell forward from back).
    last_page: Option<(Route, usize)>,
    np_tab: SideTab,
    side_panel: Option<SideTab>,
    lyrics: LyricsState,
    lyrics_for: Option<String>,
    lyrics_view: LyricsView,
    audio_lab_view: AudioLabView,
    accent: Color32,
    accent_target: Color32,
    accent_applied: (Color32, bool),
    art_colors: Option<(String, Color32, (Color32, Color32))>,
    /// Colour map of the current cover (Home backdrop / radio card).
    art_field: Option<std::sync::Arc<pages::art_field::ArtField>>,
    media: Option<MediaKeys>,
    toasts: Vec<Toast>,
    actions: Vec<Action>,
    last_uid: Option<u64>,
    devices: Option<Vec<String>>,
    ytm_status: Option<Result<(), String>>,
    db_error: Option<String>,
    scan_cancel: Arc<AtomicBool>,
    log_file: Option<PathBuf>,
    dialog: Option<Dialog>,
    logo: Option<TextureHandle>,
    detail_arc: Option<(String, Arc<Vec<Song>>)>,
    window_seen: (f32, f32, bool),
    started: Instant,
    copy_request: Option<String>,
    /// `MOCHY_SHOTS=<dir>`: visual-check automation (screenshot pages, then exit).
    shots: Option<ShotRunner>,
    /// Discord presence, scrobbling, playlist importer.
    integrations: crate::integrations::Integrations,
    /// Explore / browse / library parity / stats state.
    browse: crate::browse::BrowseState,
    /// Podcasts tab + show pages.
    podcast: crate::podcast::PodcastState,
    /// SoundCloud tab.
    soundcloud: crate::soundcloud::SoundCloudState,
    /// YouTube audio tab + channel / series pages.
    listen: crate::listen::ListenState,
    /// Notification-area icon (run in background).
    tray: crate::tray::Tray,
    /// Window hidden to the tray; the app keeps playing.
    hidden_to_tray: bool,
    /// Quit was chosen (tray menu): let the close go through.
    quitting: bool,
    /// Signed-in YouTube account (sign-in window, sync, youtube.com mixes).
    account: crate::account::YtAccount,
    /// Auto-updater state & centered modal.
    update_state: crate::updater::UpdateState,
    update_modal_open: bool,
    /// Staging folder + version of a downloaded update, applied in `on_exit`.
    pending_update: Option<(PathBuf, String)>,
    /// Id of the current download attempt (messages with another id are stale).
    update_dl_id: u64,
    /// Cancel flag of the running download.
    update_cancel: Option<Arc<AtomicBool>>,
    /// The user clicked "Check for updates" while a check was already running.
    update_check_manual: bool,
    /// Floating desktop lyrics window.
    floating: crate::ui::floating_lyrics::FloatingLyrics,
    // --- Mix It (custom playlist transitions) ---
    mixit: crate::mixit::ui::MixItUi,
    // --- profiles: the Mochy page, profile page, sheets, "who's listening?" ---
    profile: crate::profile::ProfileUi,
}

impl MochyApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        _store: SettingsStore,
        settings: AppSettings,
        instance: Option<crate::tray::Instance>,
    ) -> Self {
        let ctx = cc.egui_ctx.clone();
        let (bus, rx) = Bus::new();
        bus.set_ctx(ctx.clone());

        // UI agent: custom fonts (recover missing imports) before the theme installs them.
        let mut settings = settings;
        crate::ui::fonts::init(&mut settings.fonts);
        let accent = initial_accent(&settings);
        theme::apply(&ctx, accent, settings.appearance.pure_black);

        let db_bus = bus.clone();
        let db = DbWorker::spawn(move |r| {
            if let Err(e) = r {
                db_bus.toast(format!("Database error: {e}"));
                db_bus.send(AppMsg::Toast("Using a temporary in-memory database".into()));
            }
        });
        let svc = Services::new(rt, bus.clone(), db);

        // Audio engine + event forwarder.
        let (etx, erx) = std::sync::mpsc::channel();
        let engine = match mochy_audio::spawn_engine(etx) {
            Ok(e) => Some(e),
            Err(e) => {
                tracing::error!("audio engine failed to start: {e}");
                bus.toast(format!("Audio engine failed: {e}"));
                None
            }
        };
        {
            let bus = bus.clone();
            std::thread::Builder::new()
                .name("mochy-engine-events".into())
                .spawn(move || {
                    while let Ok(ev) = erx.recv() {
                        bus.send(AppMsg::Engine(ev));
                    }
                })
                .ok();
        }
        if let Some(e) = &engine {
            if settings.playback.output_device.is_some() {
                e.send(mochy_audio::Command::SetOutputDevice { name: settings.playback.output_device.clone() });
            }
            apply_audio_lab(e, &settings.audio_lab);
            crate::controller::apply_transition_settings(e, &settings);
        }

        let mut player = PlayerController::new(Some(svc.clone()), engine, CtlCfg::from_settings(&settings));
        player.set_volume(settings.playback.player_volume);
        player.set_repeat(settings.playback.repeat_mode);
        player.set_shuffle(settings.playback.shuffle_mode);
        player.load_song_tunings();
        if settings.misc.persistent_queue {
            player.request_restore();
        }

        if let Some(i) = &instance {
            i.listen(bus.clone());
        }
        let tray = crate::tray::Tray::new(bus.clone(), ICON_PNG);
        // Media keys (needs the native window handle on Windows).
        let hwnd = native_hwnd(cc);
        if let Some(h) = hwnd {
            crate::ui::window_chrome::round_corners(h);
        }
        let media = match MediaKeys::new(bus.clone(), hwnd) {
            Ok(m) => {
                tracing::info!("OS media controls attached");
                Some(m)
            }
            Err(e) => {
                tracing::warn!("OS media controls unavailable: {e}");
                None
            }
        };

        let logo = load_icon().map(|i| {
            let img = egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
            ctx.load_texture("mochy_logo", img, egui::TextureOptions::LINEAR)
        });

        crate::downloads::init(svc.clone(), ctx.clone(), &settings);
        crate::songedit::init(&svc);
        // Taste profile: first compute on the DB thread (queued behind its open).
        crate::taste::refresh(&svc, settings.taste.excluded_playlists.clone());
        crate::widgets::menus::set_taste_excluded(&ctx, &settings.taste.excluded_playlists);
        let images = ImageCache::new(svc.clone());
        let window_seen = (settings.misc.window_width, settings.misc.window_height, settings.misc.window_maximized);
        let mut app = Self {
            rx,
            settings_seen: settings.clone(),
            settings,
            settings_dirty: None,
            player,
            muted_from: None,
            images,
            nav: Nav::default(),
            data: Data::default(),
            search: SearchState::default(),
            lib: LibUi::default(),
            np: NpUi::default(),
            np_open: false,
            np_sheet: Default::default(),
            page_motion: Default::default(),
            settings_pane: Default::default(),
            last_page: None,
            np_tab: SideTab::Lyrics,
            side_panel: None,
            lyrics: LyricsState::Idle,
            lyrics_for: None,
            lyrics_view: LyricsView::default(),
            audio_lab_view: AudioLabView::default(),
            accent,
            accent_target: accent,
            accent_applied: (accent, false),
            art_colors: None,
            art_field: None,
            media,
            toasts: Vec::new(),
            actions: Vec::new(),
            last_uid: None,
            devices: None,
            ytm_status: None,
            db_error: None,
            scan_cancel: Arc::new(AtomicBool::new(false)),
            log_file: Some(crate::logging::log_file()),
            dialog: None,
            logo,
            detail_arc: None,
            window_seen,
            started: Instant::now(),
            copy_request: None,
            integrations: crate::integrations::Integrations::new(svc.clone()),
            // Applies the stored YouTube session before the first Home load below.
            account: crate::account::YtAccount::new(svc.clone()),
            tray,
            hidden_to_tray: false,
            quitting: false,
            update_state: crate::updater::UpdateState::Idle,
            update_modal_open: false,
            pending_update: None,
            update_dl_id: 0,
            update_cancel: None,
            update_check_manual: false,
            floating: Default::default(),
            mixit: crate::mixit::ui::MixItUi::new(Some(svc.clone())),
            profile: crate::profile::ProfileUi::new(svc.clone()),
            shots: std::env::var_os("MOCHY_SHOTS").map(|d| ShotRunner { dir: d.into(), started: std::time::Instant::now(), step: 0, taken: false, video_started: false, prep: None, prepped: None }),
            svc,
            browse: Default::default(),
            podcast: Default::default(),
            soundcloud: Default::default(),
            listen: Default::default(),
        };
        app.accent_applied.1 = app.settings.appearance.pure_black;
        app.load_home();
        app.refresh_library();
        app.refresh_devices();
        // Result of an update that just ran (the helper relaunched us).
        if let Some(message) = crate::updater::take_last_error() {
            app.update_state = crate::updater::UpdateState::Error { info: None, message };
            app.update_modal_open = true;
        } else if crate::updater::launched_after_update() {
            app.toast(format!("{} v{}", tr("Updated to"), crate::updater::CURRENT_VERSION));
        }
        #[cfg(debug_assertions)]
        let preview = std::env::args().any(|a| a == "--preview-update") || std::env::var_os("MOCHY_PREVIEW_UPDATE").is_some();
        #[cfg(not(debug_assertions))]
        let preview = false;
        if preview {
            // Same sample release as `--update-modal-demo` (empty URL = simulated download).
            #[cfg(debug_assertions)]
            {
                app.update_state = crate::updater::UpdateState::Available(crate::ui::update_modal::demo::sample());
            }
            app.update_modal_open = true;
        } else if app.settings.updates.auto_check && app.shots.is_none() && !app.update_modal_open {
            app.check_updates(false);
        }
        app
    }

    // ---------------------------------------------------------------------
    // Requests
    // ---------------------------------------------------------------------

    fn load_home(&mut self) {
        // Home feed with chips + continuation lives in `BrowseState`.
        self.browse.load_home(&self.svc);
    }

    fn refresh_library(&self) {
        let bus = self.svc.bus.clone();
        self.svc.db.run(move |db| {
            use crate::db::log_err;
            if let Some(v) = log_err("liked_songs", db.liked_songs()) {
                bus.send(AppMsg::Library(LibraryMsg::Liked(v)));
            }
            if let Some(v) = log_err("recent_history", db.recent_history(200)) {
                bus.send(AppMsg::Library(LibraryMsg::History(v)));
            }
            if let Some(v) = log_err("most_played", db.most_played(100)) {
                bus.send(AppMsg::Library(LibraryMsg::MostPlayed(v)));
            }
            if let Some(v) = log_err("all_songs", db.all_songs()) {
                let mut local: Vec<Song> = v.into_iter().filter(|s| s.is_local()).collect();
                local.sort_by_key(|a| a.title.to_lowercase());
                bus.send(AppMsg::Library(LibraryMsg::Local(local)));
            }
            if let Some(v) = log_err("playlists", db.playlists()) {
                for p in &v {
                    if let Some(s) = log_err("playlist_songs", db.playlist_songs(&p.id)) {
                        bus.send(AppMsg::Library(LibraryMsg::PlaylistSongs { id: p.id.clone(), songs: s }));
                    }
                }
                bus.send(AppMsg::Library(LibraryMsg::Playlists(v)));
            }
            if let Some(v) = log_err("search_history", db.search_history(30)) {
                bus.send(AppMsg::Library(LibraryMsg::SearchHistory(v)));
            }
        });
        self.browse.refresh_library(&self.svc);
    }

    fn refresh_playlists(&self) {
        let bus = self.svc.bus.clone();
        self.svc.db.run(move |db| {
            if let Some(v) = crate::db::log_err("playlists", db.playlists()) {
                bus.send(AppMsg::Library(LibraryMsg::Playlists(v)));
            }
        });
    }

    fn refresh_playlist_songs(&self, id: &str) {
        let bus = self.svc.bus.clone();
        let id = id.to_string();
        self.svc.db.run(move |db| {
            if let Some(s) = crate::db::log_err("playlist_songs", db.playlist_songs(&id)) {
                bus.send(AppMsg::Library(LibraryMsg::PlaylistSongs { id, songs: s }));
            }
        });
    }

    fn refresh_devices(&self) {
        let bus = self.svc.bus.clone();
        std::thread::spawn(move || bus.send(AppMsg::OutputDevices(mochy_audio::output_devices())));
    }

    fn ensure_route_data(&mut self) {
        match self.nav.current().clone() {
            Route::Album(id) if !self.data.albums.contains_key(&id) => {
                self.data.albums.insert(id.clone(), LoadState::Loading);
                let i2 = id.clone();
                self.svc.ytm_call("album", move |c| async move { c.album(&i2).await }, move |result| AppMsg::Album { id, result });
            }
            Route::Artist(id) if !self.data.artists.contains_key(&id) => {
                self.data.artists.insert(id.clone(), LoadState::Loading);
                let i2 = id.clone();
                self.svc.ytm_call("artist", move |c| async move { c.artist(&i2).await }, move |result| AppMsg::Artist { id, result });
            }
            Route::Playlist(id) if !self.data.playlists_remote.contains_key(&id) => {
                self.data.playlists_remote.insert(id.clone(), LoadState::Loading);
                let i2 = id.clone();
                self.svc.ytm_call("playlist", move |c| async move { c.playlist(&i2).await }, move |result| AppMsg::Playlist { id, result });
            }
            Route::LocalPlaylist(id) if !self.data.playlist_songs.contains_key(&id) => {
                self.refresh_playlist_songs(&id);
            }
            r @ (Route::Podcasts | Route::PodcastShow(_)) => self.podcast.ensure(&r, &self.svc),
            r @ (Route::SoundCloud | Route::SoundCloudUser(_) | Route::SoundCloudSet(_)) => self.soundcloud.ensure(&r, &self.svc),
            r @ (Route::Listen | Route::ListenChannel(_) | Route::ListenPlaylist(_)) => self.listen.ensure(&r, &self.svc),
            r => self.browse.ensure(&r, &self.svc),
        }
    }

    fn ensure_related(&mut self) {
        let Some(vid) = self.player.current().and_then(|s| s.video_id.clone()) else { return };
        if self.data.related.contains_key(&vid) {
            return;
        }
        self.data.related.insert(vid.clone(), LoadState::Loading);
        let v2 = vid.clone();
        self.svc.ytm_call("related", move |c| async move { c.related(&v2).await }, move |result| AppMsg::Related { video_id: vid, result });
    }

    fn ensure_lyrics(&mut self) {
        if !self.settings.lyrics.show {
            return;
        }
        let Some(song) = self.player.current().cloned() else { return };
        if self.lyrics_for.as_deref() == Some(song.id.as_str()) {
            return;
        }
        self.lyrics_for = Some(song.id.clone());
        self.lyrics = LyricsState::Loading;
        crate::lyrics::spawn_load(&self.svc, song, crate::lyrics::provider_order(&self.settings.lyrics));
    }

    /// Search for `q` (Android `commit`): into the history, then a pasted
    /// link plays / opens, anything else opens its results — in place of the
    /// results shown, so back returns to the search page.
    fn submit_search(&mut self, q: String) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        let bus = self.svc.bus.clone();
        let q_db = q.clone();
        self.svc.db.run(move |db| {
            crate::db::log_err("add_search_history", db.add_search_history(&q_db));
            if let Some(v) = crate::db::log_err("search_history", db.search_history(30)) {
                bus.send(AppMsg::Library(LibraryMsg::SearchHistory(v)));
            }
        });
        self.search.active = false;
        use crate::pages::search::logic::Link;
        match crate::pages::search::logic::parse_link(&q) {
            Some(Link::Video(id)) => {
                // What the link pointed at, when it has been fetched already.
                let song = match &self.search.link {
                    Some((lq, Some(e))) if *lq == q => match &e.item {
                        mochy_core::models::ShelfItem::Song(s) => Some(s.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let song = song.unwrap_or_else(|| {
                    let mut s = mochy_core::models::Song::remote(id.clone(), tr("Loading…"));
                    s.thumbnail_url = Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"));
                    s
                });
                self.apply(Action::PlaySong(song));
            }
            Some(Link::Artist(id)) => self.apply(Action::Navigate(Route::Artist(id))),
            Some(Link::Album(id)) => self.apply(Action::Navigate(Route::Album(id))),
            None => {
                let r = Route::SearchResults(q);
                if matches!(self.nav.current(), Route::SearchResults(_)) {
                    self.nav.replace(r);
                } else {
                    self.nav.go(r);
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // Messages
    // ---------------------------------------------------------------------

    fn pump(&mut self, ctx: &egui::Context) {
        let mut n = 0;
        while let Ok(msg) = self.rx.try_recv() {
            self.on_msg(ctx, msg);
            n += 1;
            if n > 500 {
                ctx.request_repaint();
                break;
            }
        }
    }

    fn on_msg(&mut self, ctx: &egui::Context, msg: AppMsg) {
        match msg {
            AppMsg::Engine(ev) => {
                if matches!(ev, mochy_audio::Event::Finished | mochy_audio::Event::NextStarted { .. }) {
                    // History changed.
                    self.browse.mark_stale();
                    self.profile.plays_changed();
                    self.refresh_library_soon();
                }
                self.player.on_engine(ev);
            }
            AppMsg::YtmReady(r) => {
                if r.is_ok() && self.browse.home_failed() {
                    self.load_home();
                }
                self.ytm_status = Some(r);
            }
            AppMsg::SearchPage(m) => self.search.on_msg(m),
            AppMsg::Album { id, result } => {
                let r = result.map(|(al, mut songs)| {
                    for s in &mut songs {
                        if s.album_id.is_none() {
                            s.album_id = Some(al.id.clone());
                        }
                        if s.album_name.is_none() {
                            s.album_name = Some(al.title.clone());
                        }
                        if s.thumbnail_url.is_none() {
                            s.thumbnail_url = al.thumbnail_url.clone();
                        }
                    }
                    (al, songs)
                });
                self.data.albums.insert(id, LoadState::from_result(r));
            }
            AppMsg::Artist { id, result } => {
                self.data.artists.insert(id, LoadState::from_result(result));
            }
            AppMsg::Playlist { id, result } => {
                self.data.playlists_remote.insert(id, LoadState::from_result(result));
            }
            AppMsg::Related { video_id, result } => {
                self.data.related.insert(video_id, LoadState::from_result(result));
            }
            AppMsg::Prepared { generation, uid, result } => {
                crate::downloads::observe_prepared(&self.player, uid, &result);
                self.player.on_prepared(generation, uid, result)
            }
            AppMsg::Backup { uid, result } => self.player.on_backup(uid, result),
            AppMsg::Prefetched { video_id, stream } => self.player.on_prefetched(video_id, stream),
            AppMsg::Radio { seed, result, play_after } => self.player.on_radio(seed, result, play_after),
            AppMsg::QueueRestored { songs, index } => self.player.on_restored(songs, index),
            AppMsg::Lyrics { song_id, state } => {
                if self.lyrics_for.as_deref() == Some(song_id.as_str()) {
                    self.lyrics = state;
                }
            }
            AppMsg::Image(m) => self.images.on_msg(ctx, m),
            AppMsg::Library(m) => match m {
                LibraryMsg::Liked(v) => {
                    self.data.liked_ids = v.iter().map(|s| s.id.clone()).collect::<std::collections::HashSet<_>>();
                    self.data.liked = Arc::new(v);
                }
                LibraryMsg::History(v) => self.data.history = Arc::new(v),
                LibraryMsg::MostPlayed(v) => self.data.most_played = Arc::new(v),
                LibraryMsg::Local(v) => self.data.local = Arc::new(v),
                LibraryMsg::Playlists(v) => self.data.playlists = v,
                LibraryMsg::PlaylistSongs { id, songs } => {
                    self.data.playlist_songs.insert(id, Arc::new(songs));
                }
                LibraryMsg::SearchHistory(v) => self.data.search_history = v,
            },
            AppMsg::Scan(m) => match m {
                ScanMsg::Started(dir) => {
                    self.lib.scanning = true;
                    self.lib.scan_status = Some(crate::ui::i18n::scan_dir(&dir.display().to_string()));
                }
                ScanMsg::Progress { scanned, added } => {
                    self.lib.scan_status = Some(crate::ui::i18n::scan_progress(scanned, added));
                }
                ScanMsg::Done { added } => {
                    self.lib.scanning = false;
                    self.lib.scan_status = Some(crate::ui::i18n::scan_added(added));
                    self.refresh_library();
                }
                ScanMsg::Cancelled => {
                    self.lib.scanning = false;
                    self.lib.scan_status = Some(tr("Scan cancelled").into());
                    self.refresh_library();
                }
            },
            AppMsg::MediaKey(k) => self.on_media_key(ctx, k),
            AppMsg::Tray(c) => self.on_tray(ctx, c),
            AppMsg::OutputDevices(d) => {
                tracing::info!(count = d.len(), "output devices");
                self.devices = Some(d);
            }
            AppMsg::Toast(t) => self.toast(t),
            AppMsg::Account(m) => {
                let fx = self.account.on_msg(m);
                self.run_account_effects(fx);
            }
            AppMsg::Browse(m) => {
                let effects = self.browse.on_msg(ctx, m, &self.svc);
                self.run_browse_effects(effects);
            }
            AppMsg::Update(m) => self.on_update_msg(ctx, m),
            AppMsg::Podcast(m) => self.podcast.on_msg(m, &self.svc),
            AppMsg::Listen(m) => self.listen.on_msg(m, &self.svc),
            AppMsg::SoundCloud(m) => match self.soundcloud.on_msg(m, &self.svc) {
                Some(crate::soundcloud::SclEffect::Relinked(list)) => {
                    for (id, artists) in list {
                        self.player.queue.for_each_song_mut(&id, |s| s.artists = artists.clone());
                    }
                    self.refresh_library();
                }
                Some(crate::soundcloud::SclEffect::Navigate(r)) => self.apply(Action::Navigate(r)),
                None => {}
            },
        }
    }

    fn refresh_library_soon(&mut self) {
        // Cheap enough to just do now (one DB round trip).
        self.refresh_library();
    }

    fn run_account_effects(&mut self, fx: Vec<crate::account::AccountEffect>) {
        use crate::account::AccountEffect;
        for e in fx {
            match e {
                AccountEffect::ReloadHome => self.load_home(),
                AccountEffect::RefreshLibrary => self.refresh_library(),
                AccountEffect::Toast(t) => self.toast(t),
            }
        }
    }

    fn toast(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::info!("toast: {text}");
        self.toasts.push(Toast { text, at: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn on_media_key(&mut self, ctx: &egui::Context, k: MediaKey) {
        match k {
            MediaKey::Play => self.player.play(),
            MediaKey::Pause => self.player.pause(),
            MediaKey::Toggle => self.player.toggle(),
            MediaKey::Next => self.player.next(),
            MediaKey::Previous => self.player.prev(),
            MediaKey::Stop => self.player.pause(),
            MediaKey::SeekBy(d) => self.player.seek(self.player.pos + d),
            MediaKey::SetPosition(p) => self.player.seek(p),
            MediaKey::Raise => self.show_window(ctx),
        }
    }

    // ---------------------------------------------------------------------
    // Actions
    // ---------------------------------------------------------------------

    fn apply_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            self.apply(a);
        }
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Navigate(r) => {
                // a SoundCloud uploader's "artist" page is their SoundCloud profile
                let r = crate::soundcloud::reroute(r);
                // a YouTube audio channel's "artist" page is the channel
                let r = crate::listen::reroute(r);
                // an uploader saved before uploaders were linked: look them up, then open the profile
                if let Route::Artist(aid) | Route::LibraryArtist(aid) = &r
                    && let Some(track) = crate::soundcloud::track_for_artist(aid, self.player.queue.songs().chain(self.soundcloud.top.iter()))
                {
                    self.soundcloud.apply(crate::soundcloud::SclAction::OpenUploader(track), &r, &self.svc);
                    return;
                }
                // Clicking Search while it is open puts the cursor in the field
                // (Android: a second tap on the Search tab).
                if r == Route::Search && matches!(self.nav.current(), Route::Search) {
                    self.search.focus_request = true;
                    self.search.active = true;
                    return;
                }
                if matches!(r, Route::Library(_)) {
                    self.refresh_library();
                }
                if let Route::LocalPlaylist(id) = &r {
                    self.refresh_playlist_songs(id);
                }
                // Retry failed detail pages on navigation.
                match &r {
                    Route::Album(id) if matches!(self.data.albums.get(id), Some(LoadState::Failed(_))) => {
                        self.data.albums.remove(id);
                    }
                    Route::Artist(id) if matches!(self.data.artists.get(id), Some(LoadState::Failed(_))) => {
                        self.data.artists.remove(id);
                    }
                    Route::Playlist(id) if matches!(self.data.playlists_remote.get(id), Some(LoadState::Failed(_))) => {
                        self.data.playlists_remote.remove(id);
                    }
                    _ => {}
                }
                // A settings category opens in place of the one open, so back goes to the list (Android `openSettingsPage`).
                if matches!((self.nav.current(), &r), (Route::Library(_), Route::Library(_)) | (Route::SettingsPage(_), Route::SettingsPage(_))) {
                    self.nav.replace(r);
                } else {
                    self.nav.go(r);
                }
            }
            Action::Back => {
                // the profile screens close their sheet / page / pulled header first
                if !self.profile.back(matches!(self.nav.current(), Route::Mochy)) {
                    self.nav.back();
                }
            }
            Action::Forward => self.nav.forward(),
            Action::PlayList { songs, start, shuffle } => {
                // Mix It: a queue started from a local playlist page follows that playlist's transitions
                let mixit_playlist = match self.nav.current() {
                    Route::LocalPlaylist(id) if self.data.playlist_songs.get(id).is_some_and(|l| Arc::ptr_eq(l, &songs)) => Some(id.clone()),
                    _ => None,
                };
                let list = songs.as_ref().clone();
                if shuffle {
                    let start = if list.len() > 1 { pseudo_rand(list.len()) } else { 0 };
                    self.player.play_songs(list, start, true);
                    self.settings.playback.shuffle_mode = true;
                } else {
                    self.player.play_songs(list, start, self.player.queue.shuffle());
                }
                self.player.set_mixit_playlist(mixit_playlist.map(|id| (id, self.mixit.store.clone())));
            }
            Action::PlaySong(s) | Action::StartRadio(s) => {
                self.player.set_mixit_playlist(None);
                // with its radio (a SoundCloud song: its SoundCloud station);
                // a local file just plays
                self.player.play_with_radio(s);
            }
            Action::PlayNext(s) => {
                self.toast(format!("{}: {}", tr("Playing next"), s.title));
                self.player.play_next(s);
            }
            Action::AddToQueue(v) => {
                self.toast(if v.len() == 1 { format!("{}: {}", tr("Added to queue"), v[0].title) } else { crate::ui::i18n::added_to_queue(v.len()) });
                self.player.add_to_queue(v);
            }
            Action::ToggleLike(s) => {
                let like = !self.data.liked_ids.contains(&s.id);
                self.integrations.on_like(&s, like);
                if like {
                    self.data.liked_ids.insert(s.id.clone());
                } else {
                    self.data.liked_ids.remove(&s.id);
                }
                self.player.queue.for_each_song_mut(&s.id, |x| x.liked = like);
                let bus = self.svc.bus.clone();
                self.svc.db.run(move |db| {
                    crate::db::ensure_song(db, &s);
                    crate::db::log_err("set_liked", db.set_liked(&s.id, like));
                    if like {
                        crate::db::log_err("set_in_library", db.set_in_library(&s.id, true));
                    }
                    if let Some(v) = crate::db::log_err("liked_songs", db.liked_songs()) {
                        bus.send(AppMsg::Library(LibraryMsg::Liked(v)));
                    }
                });
            }
            Action::AddToPlaylist { playlist_id, song } => {
                let name = self.data.playlists.iter().find(|p| p.id == playlist_id).map(|p| p.name.clone()).unwrap_or_default();
                self.toast(format!("{} {name}", tr("Added to")));
                let bus = self.svc.bus.clone();
                self.svc.db.run(move |db| {
                    crate::db::ensure_song(db, &song);
                    crate::db::log_err("add_to_playlist", db.add_to_playlist(&playlist_id, &song, None));
                    if let Some(s) = crate::db::log_err("playlist_songs", db.playlist_songs(&playlist_id)) {
                        bus.send(AppMsg::Library(LibraryMsg::PlaylistSongs { id: playlist_id, songs: s }));
                    }
                });
            }
            Action::NewPlaylist(add) => self.dialog = Some(Dialog::NewPlaylist { name: String::new(), add }),
            Action::RemoveFromPlaylist { playlist_id, song_id } => {
                let bus = self.svc.bus.clone();
                self.svc.db.run(move |db| {
                    crate::db::log_err("remove_from_playlist", db.remove_from_playlist(&playlist_id, &song_id));
                    if let Some(s) = crate::db::log_err("playlist_songs", db.playlist_songs(&playlist_id)) {
                        bus.send(AppMsg::Library(LibraryMsg::PlaylistSongs { id: playlist_id, songs: s }));
                    }
                });
            }
            Action::RenamePlaylist(id) => {
                let name = self.data.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                self.dialog = Some(Dialog::Rename { id, name });
            }
            Action::DeletePlaylist(id) => {
                let name = self.data.playlists.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
                self.dialog = Some(Dialog::ConfirmDelete { id, name });
            }
            Action::ChangePlaylistCover(id) => crate::playlist_cover::pick(&self.svc, id),
            Action::RemovePlaylistCover(id) => crate::playlist_cover::remove(&self.svc, id),
            Action::ToggleTasteExclude(id) => {
                // Saved and applied (profile refresh) by `settings_housekeeping`.
                let ex = &mut self.settings.taste.excluded_playlists;
                match ex.iter().position(|x| *x == id) {
                    Some(i) => {
                        ex.remove(i);
                    }
                    None => ex.push(id),
                }
            }
            Action::SetNowPlaying(open) => {
                self.np_open = open;
                if open {
                    self.np.scroll_to_current = true;
                }
            }
            Action::QueuePlay(i) => self.player.play_index(i),
            Action::QueueRemove(i) => self.player.remove(i),
            Action::QueueMove { from, to } => self.player.move_entry(from, to),
            Action::QueueClear => self.player.clear_queue(),
            Action::Seek(t) => self.player.seek(t),
            Action::CopyText(t) => {
                self.copy_request = Some(t);
                self.toast(tr("Link copied"));
            }
            Action::Toggle => self.player.toggle(),
            Action::Next => self.player.next(),
            Action::Prev => self.player.prev(),
            Action::SetVolume(v) => {
                self.muted_from = None;
                self.player.set_volume(v);
                self.settings.playback.player_volume = v;
            }
            Action::ToggleMute => {
                if let Some(v) = self.muted_from.take() {
                    self.player.set_volume(v);
                } else {
                    self.muted_from = Some(self.player.volume);
                    let keep = self.player.volume;
                    self.player.set_volume(0.0);
                    self.player.volume = keep;
                }
            }
            Action::ToggleShuffle => {
                let on = !self.player.queue.shuffle();
                self.player.set_shuffle(on);
                self.settings.playback.shuffle_mode = on;
            }
            Action::CycleRepeat => {
                self.settings.playback.repeat_mode = self.player.cycle_repeat();
            }
            Action::ToggleSidePanel(tab) => {
                if self.side_panel == Some(tab) {
                    self.side_panel = None;
                } else {
                    self.side_panel = Some(tab);
                    self.np.scroll_to_current = true;
                }
            }
            Action::LyricsOffset(delta) => {
                if let Some(id) = self.player.current().map(|s| s.id.clone()) {
                    let mut new_offset = 0;
                    self.player.queue.for_each_song_mut(&id, |s| {
                        s.lyrics_offset_ms += delta;
                        new_offset = s.lyrics_offset_ms;
                    });
                    self.svc.db.run(move |db| {
                        crate::db::log_err("set_lyrics_offset", db.set_lyrics_offset(&id, new_offset));
                    });
                }
            }
            Action::FloatingLyrics { unlock } => self.floating_lyrics_cmd(unlock),
            Action::Transitions(t) => crate::ui::transitions_ui::apply(&mut self.player, &mut self.settings, t),
            Action::Browse(a) => {
                let effects = self.browse.apply(a, &self.svc, &self.data);
                self.run_browse_effects(effects);
            }
            Action::Podcast(a) => {
                let route = self.nav.current().clone();
                self.podcast.apply(a, &route, &self.svc);
            }
            Action::SoundCloud(a) => {
                let route = self.nav.current().clone();
                self.soundcloud.apply(a, &route, &self.svc);
            }
            Action::Listen(a) => {
                let route = self.nav.current().clone();
                for a in self.listen.apply(a, &route, &self.svc) {
                    self.apply(a);
                }
            }
        }
    }

    fn handle_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else { return };
        let mut close = false;
        let mut confirm = false;
        let title = match dialog {
            Dialog::NewPlaylist { .. } => tr("New playlist"),
            Dialog::Rename { .. } => tr("Rename playlist"),
            Dialog::ConfirmDelete { .. } => tr("Delete playlist"),
        };
        let modal = egui::Modal::new(Id::unique("mochy_dialog")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new(title).size(18.0).strong());
            ui.add_space(8.0);
            match dialog {
                Dialog::NewPlaylist { name, .. } | Dialog::Rename { name, .. } => {
                    let r = ui.add(egui::TextEdit::singleline(name).hint_text(tr("Playlist name")).desired_width(f32::INFINITY));
                    r.request_focus();
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !name.trim().is_empty() {
                        confirm = true;
                    }
                }
                Dialog::ConfirmDelete { name, .. } => {
                    ui.label(crate::ui::i18n::delete_confirm(name));
                }
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let ok = match dialog {
                    Dialog::ConfirmDelete { .. } => tr("Delete"),
                    Dialog::Rename { .. } => tr("Rename"),
                    Dialog::NewPlaylist { .. } => tr("Create"),
                };
                if ui.button(ok).clicked() {
                    confirm = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() {
            close = true;
        }
        if confirm {
            let d = self.dialog.take().expect("dialog");
            let bus = self.svc.bus.clone();
            match d {
                Dialog::NewPlaylist { name, add } => {
                    let name = name.trim().to_string();
                    if name.is_empty() {
                        return;
                    }
                    self.toast(format!("{} {name}", tr("Created playlist")));
                    self.svc.db.run(move |db| {
                        if let Some(id) = crate::db::log_err("create_playlist", db.create_playlist(&name))
                            && let Some(song) = add
                        {
                            crate::db::ensure_song(db, &song);
                            crate::db::log_err("add_to_playlist", db.add_to_playlist(&id, &song, None));
                            if let Some(s) = crate::db::log_err("playlist_songs", db.playlist_songs(&id)) {
                                bus.send(AppMsg::Library(LibraryMsg::PlaylistSongs { id, songs: s }));
                            }
                        }
                        if let Some(v) = crate::db::log_err("playlists", db.playlists()) {
                            bus.send(AppMsg::Library(LibraryMsg::Playlists(v)));
                        }
                    });
                }
                Dialog::Rename { id, name } => {
                    let name = name.trim().to_string();
                    self.svc.db.run(move |db| {
                        crate::db::log_err("rename_playlist", db.rename_playlist(&id, &name));
                        if let Some(v) = crate::db::log_err("playlists", db.playlists()) {
                            bus.send(AppMsg::Library(LibraryMsg::Playlists(v)));
                        }
                    });
                }
                Dialog::ConfirmDelete { id, name } => {
                    self.toast(format!("{} {name}", tr("Deleted")));
                    if matches!(self.nav.current(), Route::LocalPlaylist(x) if *x == id) {
                        self.nav.go(Route::Library(LibTab::Playlists));
                    }
                    self.data.playlist_songs.remove(&id);
                    self.svc.db.run(move |db| {
                        crate::db::log_err("delete_playlist", db.delete_playlist(&id));
                        crate::playlist_cover::delete_files(&id, None);
                        if let Some(v) = crate::db::log_err("playlists", db.playlists()) {
                            bus.send(AppMsg::Library(LibraryMsg::Playlists(v)));
                        }
                    });
                }
            }
            self.refresh_playlists();
        } else if close {
            self.dialog = None;
        }
    }

    fn check_updates(&mut self, manual: bool) {
        use crate::updater::UpdateState;
        match self.update_state {
            // A check is already running: remember the click so its result is reported.
            UpdateState::Checking => {
                self.update_check_manual |= manual;
                return;
            }
            UpdateState::Downloading { .. } => return,
            _ => {}
        }
        self.update_state = UpdateState::Checking;
        self.update_check_manual = manual;
        let bus = self.svc.bus.clone();
        self.svc.spawn(async move {
            crate::updater::check_for_updates(bus, manual).await;
        });
    }

    fn start_update_download(&mut self, info: crate::updater::ReleaseInfo) {
        if let Some(c) = self.update_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.update_dl_id += 1;
        let id = self.update_dl_id;
        let cancel = Arc::new(AtomicBool::new(false));
        self.update_cancel = Some(cancel.clone());
        self.update_state = crate::updater::UpdateState::Downloading {
            info: info.clone(),
            downloaded: 0,
            total: (info.size_bytes > 0).then_some(info.size_bytes),
        };
        let bus = self.svc.bus.clone();
        // Debug preview (`--preview-update`): the sample release has no URL, so
        // only animate the progress and end with a notice — nothing is installed.
        #[cfg(debug_assertions)]
        if info.download_url.is_empty() {
            self.svc.spawn(async move {
                use crate::updater::UpdateMsg;
                let total = info.size_bytes.max(1);
                for i in 0..=60u64 {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    bus.send(AppMsg::Update(UpdateMsg::Progress { id, downloaded: total * i / 60, total: Some(total) }));
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
                let message = "Preview only: no real update was downloaded or installed.".to_string();
                bus.send(AppMsg::Update(UpdateMsg::Error { id, message }));
            });
            return;
        }
        self.svc.spawn(async move {
            crate::updater::download_and_prepare(bus, info, id, cancel).await;
        });
    }

    /// Cancel the running download and go back to the "update available" view.
    fn cancel_update_download(&mut self) {
        use crate::updater::UpdateState;
        if let Some(c) = self.update_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.update_dl_id += 1; // ignore whatever the cancelled task still sends
        if let UpdateState::Downloading { info, .. } = std::mem::take(&mut self.update_state) {
            self.update_state = UpdateState::Available(info);
        }
    }

    fn on_update_msg(&mut self, ctx: &egui::Context, msg: crate::updater::UpdateMsg) {
        use crate::updater::{UpdateMsg, UpdateState};
        match msg {
            UpdateMsg::Checked { manual, result } => {
                let manual = manual || std::mem::take(&mut self.update_check_manual);
                match result {
                Ok(Some(info)) => {
                    let skipped = !manual
                        && self.settings.updates.ignored_version.as_deref() == Some(info.version.as_str());
                    if skipped {
                        self.update_state = UpdateState::Idle;
                    } else {
                        self.update_state = UpdateState::Available(info);
                        self.update_modal_open = true;
                    }
                }
                Ok(None) => {
                    self.update_state = UpdateState::Idle;
                    if manual {
                        self.toast(tr("You are on the latest version"));
                    }
                }
                Err(e) => {
                    if manual {
                        self.update_state = UpdateState::Error { info: None, message: e };
                        self.update_modal_open = true;
                    } else {
                        self.update_state = UpdateState::Idle;
                    }
                }
                }
            }
            UpdateMsg::Progress { id, .. } | UpdateMsg::ReadyToInstall { id, .. } | UpdateMsg::Error { id, .. }
                if id != self.update_dl_id => {}
            UpdateMsg::Progress { downloaded, total, .. } => {
                if let UpdateState::Downloading { downloaded: d, total: t, .. } = &mut self.update_state {
                    *d = downloaded;
                    *t = total;
                }
            }
            UpdateMsg::ReadyToInstall { staging, version, .. } => {
                self.update_cancel = None;
                self.pending_update = Some((staging, version));
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            UpdateMsg::Error { message, .. } => {
                self.update_cancel = None;
                let info = match std::mem::take(&mut self.update_state) {
                    UpdateState::Downloading { info, .. } | UpdateState::Available(info) => Some(info),
                    UpdateState::Error { info, .. } => info,
                    _ => None,
                };
                self.update_state = UpdateState::Error { info, message };
                self.update_modal_open = true;
            }
        }
    }

    fn handle_update_modal(&mut self, ctx: &egui::Context) {
        use crate::ui::update_modal::{self, ModalAction};
        if !self.update_modal_open {
            return;
        }
        match update_modal::show(ctx, &self.update_state, self.accent, self.logo.as_ref()) {
            ModalAction::None => {}
            ModalAction::Download(info) => self.start_update_download(info),
            ModalAction::Cancel => self.cancel_update_download(),
            ModalAction::Skip(version) => {
                self.settings.updates.ignored_version = Some(version);
                self.close_update_modal();
            }
            ModalAction::Close => self.close_update_modal(),
        }
    }

    fn close_update_modal(&mut self) {
        self.update_modal_open = false;
        if matches!(self.update_state, crate::updater::UpdateState::Error { .. }) {
            self.update_state = crate::updater::UpdateState::Idle;
        }
    }

    // ---------------------------------------------------------------------
    // Per-frame housekeeping
    // ---------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // "who's listening?" covers the app: nothing behind it reacts
        if self.profile.blocking() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        let mut acts = Vec::new();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::F) {
                acts.push(0);
            }
            if i.consume_key(Modifiers::COMMAND, Key::ArrowRight) {
                acts.push(1);
            }
            if i.consume_key(Modifiers::COMMAND, Key::ArrowLeft) {
                acts.push(2);
            }
            if i.consume_key(Modifiers::COMMAND, Key::ArrowUp) {
                acts.push(3);
            }
            if i.consume_key(Modifiers::COMMAND, Key::ArrowDown) {
                acts.push(4);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowLeft) || i.pointer.button_pressed(egui::PointerButton::Extra1) {
                acts.push(9);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowRight) || i.pointer.button_pressed(egui::PointerButton::Extra2) {
                acts.push(10);
            }
            if !typing {
                if i.consume_key(Modifiers::NONE, Key::Space) {
                    acts.push(5);
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    acts.push(6);
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    acts.push(7);
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    acts.push(8);
                }
            }
            if i.consume_key(Modifiers::NONE, Key::MediaPlayPause) {
                acts.push(5);
            }
            if i.consume_key(Modifiers::NONE, Key::MediaTrackNext) {
                acts.push(1);
            }
            if i.consume_key(Modifiers::NONE, Key::MediaTrackPrevious) {
                acts.push(2);
            }
        });
        for a in acts {
            match a {
                0 => {
                    self.np_open = false;
                    self.nav.go(Route::Search);
                    self.search.focus_request = true;
                    self.search.active = true;
                }
                1 => self.player.next(),
                2 => self.player.prev(),
                3 => self.apply(Action::SetVolume((self.player.volume + 0.05).min(1.0))),
                4 => self.apply(Action::SetVolume((self.player.volume - 0.05).max(0.0))),
                5 => self.player.toggle(),
                6 => self.player.seek(self.player.pos + 5.0),
                7 => self.player.seek(self.player.pos - 5.0),
                8 => {
                    if self.np_open {
                        self.np_open = false;
                    } else if self.profile.back(matches!(self.nav.current(), Route::Mochy)) {
                    } else if self.side_panel.is_some() {
                        self.side_panel = None;
                    }
                }
                9 => {
                    if !self.profile.back(matches!(self.nav.current(), Route::Mochy)) {
                        self.nav.back();
                    }
                }
                10 => self.nav.forward(),
                _ => {}
            }
        }
    }

    fn settings_housekeeping(&mut self, ctx: &egui::Context) {
        crate::modules::frame(ctx, &mut self.settings); // modules: debounced saves + looks
        if self.settings != self.settings_seen {
            let old = std::mem::replace(&mut self.settings_seen, self.settings.clone());
            self.settings_dirty = Some(Instant::now());
            self.player.cfg = CtlCfg::from_settings(&self.settings);
            crate::downloads::on_settings(&self.settings);
            if let Some(e) = self.player.engine() {
                crate::controller::apply_transition_settings(e, &self.settings);
            }
            if old.audio_lab.normalize_replay_gain != self.settings.audio_lab.normalize_replay_gain
                || old.audio_lab.normalize_preamp_db != self.settings.audio_lab.normalize_preamp_db
            {
                // Takes effect from the next track (gain is computed at load).
                tracing::debug!("replay gain settings changed");
            }
            if old.lyrics.provider_order != self.settings.lyrics.provider_order || (!old.lyrics.show && self.settings.lyrics.show) {
                self.lyrics_for = None;
            }
            if old.taste.excluded_playlists != self.settings.taste.excluded_playlists {
                crate::widgets::menus::set_taste_excluded(ctx, &self.settings.taste.excluded_playlists);
                crate::taste::refresh(&self.svc, self.settings.taste.excluded_playlists.clone());
            }
        }
        if let Some(t) = self.settings_dirty {
            if t.elapsed() >= SETTINGS_DEBOUNCE {
                self.settings_dirty = None;
                self.save_settings();
            } else {
                ctx.request_repaint_after(SETTINGS_DEBOUNCE);
            }
        }
    }

    fn save_settings(&self) {
        let s = self.settings.clone();
        self.svc.db.run(move |_| {
            if let Err(e) = SettingsStore::open_default().save(&s) {
                tracing::warn!("settings save failed: {e}");
            }
        });
    }

    fn window_housekeeping(&mut self, ctx: &egui::Context) {
        let (rect, maximized) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().maximized));
        let max = maximized.unwrap_or(false);
        let (mut w, mut h) = (self.window_seen.0, self.window_seen.1);
        if !max && let Some(r) = rect {
            w = r.width().round();
            h = r.height().round();
        }
        if (w, h, max) != self.window_seen {
            self.window_seen = (w, h, max);
            // Don't record the transient size of the very first frames.
            if self.started.elapsed() > Duration::from_secs(1) {
                self.settings.misc.window_width = w;
                self.settings.misc.window_height = h;
                self.settings.misc.window_maximized = max;
            }
        }
    }

    fn theme_housekeeping(&mut self, ctx: &egui::Context) {
        // Colors from the current artwork.
        let src = self.player.current().and_then(crate::images::song_src);
        if let Some(src) = &src {
            let key = src.key(THUMB_PX);
            if self.art_colors.as_ref().map(|a| &a.0) != Some(&key) {
                // Request (no-op if loaded) so the small copy exists.
                let _ = self.images.get(src, THUMB_PX);
                if let Some(small) = self.images.small(src, THUMB_PX) {
                    let a = theme::extract_accent(&small.rgba, small.w, small.h);
                    let g = theme::extract_gradient(&small.rgba, small.w, small.h);
                    self.art_colors = Some((key, a, g));
                    self.art_field = pages::art_field::ArtField::from_rgba(&small.rgba, small.w, small.h).map(std::sync::Arc::new);
                }
            }
        } else {
            self.art_colors = None;
            self.art_field = None;
        }
        let ap = &self.settings.appearance;
        // a built-in look's accent (Sakura Mist, Cyber Indigo) wins over the theme
        let look_accent = crate::ui::looks::Look::from_ids(&ap.looks).accent;
        self.accent_target = if let Some(a) = look_accent {
            a
        } else if ap.dynamic_theme {
            self.art_colors.as_ref().map(|a| a.1).unwrap_or(theme::DEFAULT_ACCENT)
        } else {
            ap.selected_theme_color.map(rgb_u32).unwrap_or(theme::DEFAULT_ACCENT)
        };
        if self.accent != self.accent_target {
            let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
            let speed = 5.0 * ap.animation_speed.max(0.1);
            let t = 1.0 - (-dt * speed).exp();
            let next = widgets::lerp_color(self.accent, self.accent_target, t.max(0.04));
            let close = |a: u8, b: u8| a.abs_diff(b) <= 2;
            self.accent = if next == self.accent
                || (close(next.r(), self.accent_target.r()) && close(next.g(), self.accent_target.g()) && close(next.b(), self.accent_target.b()))
            {
                self.accent_target
            } else {
                next
            };
            ctx.request_repaint();
        }
        // theme::apply only when settled (it may rebuild fonts/visuals).
        let want = (self.accent, self.settings.appearance.pure_black || crate::ui::looks::Look::from_ids(&self.settings.appearance.looks).black);
        if self.accent == self.accent_target && want != self.accent_applied {
            theme::apply(ctx, want.0, want.1);
            self.accent_applied = want;
        }
    }

    fn track_change_housekeeping(&mut self) {
        let uid = self.player.queue.current().map(|e| e.uid);
        if uid == self.last_uid {
            return;
        }
        self.last_uid = uid;
        crate::songedit::apply_queue(&mut self.player.queue);
        self.np.scroll_to_current = true;
        if self.lyrics_for.as_deref() != self.player.current().map(|s| s.id.as_str()) {
            self.lyrics = LyricsState::Idle;
            self.lyrics_for = None;
        }
    }

    fn media_housekeeping(&mut self) {
        let Some(m) = &mut self.media else { return };
        match self.player.current() {
            Some(s) => {
                let cover = s.thumbnail_url.as_deref().map(|u| crate::images::upgrade_thumbnail(u, 544));
                m.set_track(&s.id, &s.title, &widgets::artists_line(s), s.album_name.as_deref(), cover.as_deref(), self.player.duration);
                let playing = match self.player.state {
                    PlayState::Playing => Some(true),
                    PlayState::Idle | PlayState::Ended => None,
                    _ => Some(false),
                };
                m.set_playback(playing, self.player.pos);
            }
            None => m.set_playback(None, 0.0),
        }
    }

    fn now_info(&self) -> NowInfo {
        NowInfo {
            song: self.player.current().cloned(),
            state: self.player.state.clone(),
            playing: self.player.is_playing(),
            pos: self.player.pos,
            duration: self.player.duration.unwrap_or(0.0),
            volume: self.player.volume,
            muted: self.muted_from.is_some(),
            shuffle: self.player.queue.shuffle(),
            repeat: self.player.queue.repeat,
            format: self.player.format.clone(),
        }
    }

    fn gradient_colors(&self) -> (Color32, Color32) {
        self.art_colors.as_ref().map(|a| a.2).unwrap_or((Color32::from_rgb(0x59, 0x59, 0x59), Color32::from_rgb(0x0D, 0x0D, 0x0D)))
    }

    // ---------------------------------------------------------------------
    // Drawing
    // ---------------------------------------------------------------------

    fn draw(&mut self, ui: &mut Ui) {
        let now = self.now_info();
        crate::ui::looks::update(&self.settings);
        let look = crate::ui::looks::current();
        let bg = if self.settings.appearance.pure_black || look.black { Color32::BLACK } else { Color32::from_rgb(0x0B, 0x0B, 0x0C) };
        let radius = self.settings.appearance.thumbnail_corner_radius;
        let current_id = now.song.as_ref().map(|s| s.id.clone());

        let needs_lyrics = (self.np_open && self.np_tab == SideTab::Lyrics) || (!self.np_open && self.side_panel == Some(SideTab::Lyrics));
        let needs_related = (self.np_open && self.np_tab == SideTab::Related) || (!self.np_open && self.side_panel == Some(SideTab::Related));
        if needs_lyrics {
            self.ensure_lyrics();
        }
        self.lyrics_view.update_extras(&self.svc, &self.settings.lyrics, &self.lyrics, self.player.current(), ui.ctx());
        if needs_related {
            self.ensure_related();
        }
        self.ensure_route_data();
        let related_key = now.song.as_ref().and_then(|s| s.video_id.clone());
        let grad = self.gradient_colors();

        let mut cx = Ctx {
            images: &mut self.images,
            actions: &mut self.actions,
            liked: &self.data.liked_ids,
            playlists: &self.data.playlists,
            accent: self.accent,
            radius,
            current_id: current_id.as_deref(),
            playing: now.playing,
        };

        // ---- Now Playing sheet ------------------------------------------------------
        // Slides up from the bottom over a dimming page when opened and back
        // down when closed (spring motion, see `ui::sheet`). Fully open it is
        // drawn on the background layer like a page, instead of the main UI.
        let full = ui.max_rect();
        let s = self.np_sheet.step(ui.ctx(), self.np_open, self.settings.appearance.animation_speed, pages::player_styles::animations());
        if s > 0.0 {
            let settled = self.np_open && s >= 1.0;
            let sheet_layer = egui::LayerId::new(egui::Order::Foreground, Id::unique("np_sheet_layer"));
            let layer = if settled { egui::LayerId::background() } else { sheet_layer };
            if !settled {
                let top = full.top() + (1.0 - s) * full.height();
                ui.ctx().set_transform_layer(sheet_layer, egui::emath::TSTransform::from_translation(vec2(0.0, top - full.top())));
                // Dim the page under the sheet and keep clicks off it meanwhile.
                let dim_layer = egui::LayerId::new(egui::Order::Middle, Id::unique("np_sheet_dim"));
                let mut dim = ui.new_child(egui::UiBuilder::new().id_salt("np_sheet_dim").layer_id(dim_layer).max_rect(full));
                dim.set_clip_rect(full);
                let _ = dim.interact(full, Id::unique("np_sheet_block"), egui::Sense::click_and_drag());
                let p = dim.painter();
                p.rect_filled(full, 0.0, Color32::from_black_alpha((150.0 * s) as u8));
                // Soft shadow over the sheet's top edge.
                let mut m = egui::Mesh::default();
                let sh = egui::Rect::from_min_max(egui::pos2(full.left(), top - 28.0), egui::pos2(full.right(), top));
                m.colored_vertex(sh.left_top(), Color32::TRANSPARENT);
                m.colored_vertex(sh.right_top(), Color32::TRANSPARENT);
                m.colored_vertex(sh.left_bottom(), Color32::from_black_alpha(110));
                m.colored_vertex(sh.right_bottom(), Color32::from_black_alpha(110));
                m.add_triangle(0, 1, 2);
                m.add_triangle(1, 3, 2);
                p.add(egui::Shape::mesh(m));
            }
            let mut sheet = ui.new_child(egui::UiBuilder::new().id_salt("np_sheet").layer_id(layer).max_rect(full));
            sheet.set_clip_rect(full);
            let d = SideData {
                queue: &self.player.queue,
                lyrics: &self.lyrics,
                related: related_key.as_ref().and_then(|k| self.data.related.get(k)),
                lyrics_scale: self.settings.lyrics.text_size,
                lyrics_enabled: self.settings.lyrics.show,
                lyrics_global_offset_ms: self.settings.lyrics.global_offset_ms,
                floating_lyrics: (self.settings.lyrics.floating.enabled, self.settings.lyrics.floating.locked),
            };
            pages::now_playing::expanded(&mut sheet, &mut cx, &now, &d, &mut self.np_tab, &mut self.np, &mut self.lyrics_view, grad);
            if settled {
                return;
            }
        }

        // ---- bottom bar --------------------------------------------------------
        egui::Panel::bottom("player_bar")
            .exact_size(pages::player_bar::BAR_H)
            .frame(egui::Frame::new().fill(if look.black {
                Color32::BLACK
            } else if look.glass {
                Color32::from_rgb(0x12, 0x13, 0x1A)
            } else {
                widgets::lerp_color(bg, Color32::from_rgb(0x1A, 0x1A, 0x1C), 0.8)
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                // Thin accent progress line on top of the bar.
                let r = ui.max_rect();
                if look.glass {
                    // Liquid Glass: a frosted gradient bar with a lit rim
                    crate::ui::looks::vertical_gradient(ui, r, Color32::from_rgb(24, 26, 35), Color32::from_rgb(14, 15, 21));
                } else if look.black {
                    ui.painter().hline(r.x_range(), r.top() + 0.5, egui::Stroke::new(1.0, Color32::from_white_alpha(28)));
                }
                let frac = if now.duration > 0.0 { (now.pos / now.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
                let mut line = egui::Rect::from_min_size(r.min, vec2(r.width(), 1.0));
                ui.painter().rect_filled(line, 0.0, Color32::from_white_alpha(14));
                line.set_right(r.left() + r.width() * frac);
                ui.painter().rect_filled(line, 0.0, widgets::accent_light(self.accent).gamma_multiply(0.7));
                pages::player_bar::show(ui, &mut cx, &now, self.side_panel);
            });

        // ---- sidebar -------------------------------------------------------------
        egui::Panel::left("sidebar")
            .exact_size(232.0)
            .frame(egui::Frame::new().fill(if look.black { Color32::BLACK } else { widgets::lerp_color(bg, Color32::from_rgb(0x12, 0x12, 0x14), 0.9) }).inner_margin(egui::Margin::symmetric(10, 4)))
            .show_separator_line(look.black)
            .show(ui, |ui| {
                let r = ui.max_rect().expand2(vec2(10.0, 4.0));
                crate::ui::window_chrome::drag_area(ui, egui::Rect::from_min_size(r.min, vec2(r.width(), crate::ui::window_chrome::DRAG_H)), "sidebar");
                if let Some((top, bottom)) = look.sidebar {
                    // Sakura Mist: a plum gradient behind the sidebar
                    let r = ui.max_rect().expand2(vec2(10.0, 4.0));
                    crate::ui::looks::vertical_gradient(ui, r, top, bottom);
                } else if look.glass {
                    let r = ui.max_rect().expand2(vec2(10.0, 4.0));
                    crate::ui::looks::vertical_gradient(ui, r, Color32::from_rgb(22, 24, 33), Color32::from_rgb(12, 13, 18));
                }
                pages::sidebar::show(ui, &mut cx, self.nav.current(), &self.data.playlists, self.logo.as_ref());
            });

        // ---- right side panel (lyrics / queue / related) ------------------------
        if let Some(mut tab) = self.side_panel {
            egui::Panel::right("side_panel")
                .default_size(380.0)
                .size_range(300.0..=560.0)
                .resizable(true)
                .frame(egui::Frame::new().fill(widgets::lerp_color(bg, Color32::from_rgb(0x14, 0x14, 0x16), 0.9)).inner_margin(egui::Margin { left: 14, right: 14, top: 54, bottom: 14 }))
                .show(ui, |ui| {
                    // The caption buttons sit above the tabs: that strip moves the window.
                    let r = ui.max_rect();
                    crate::ui::window_chrome::drag_area(ui, egui::Rect::from_min_max(egui::pos2(r.left() - 14.0, r.top() - 54.0), egui::pos2(r.right() + 14.0, r.top())), "side_panel");
                    ui.horizontal(|ui| {
                        pages::now_playing::tabs(ui, &mut tab);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icons::icon_button(ui, Icon::Close, 28.0, false, cx.accent).clicked() {
                                cx.act(Action::ToggleSidePanel(tab));
                            }
                        });
                    });
                    ui.add_space(10.0);
                    let d = SideData {
                        queue: &self.player.queue,
                        lyrics: &self.lyrics,
                        related: related_key.as_ref().and_then(|k| self.data.related.get(k)),
                        lyrics_scale: self.settings.lyrics.text_size,
                        lyrics_enabled: self.settings.lyrics.show,
                        lyrics_global_offset_ms: self.settings.lyrics.global_offset_ms,
                        floating_lyrics: (self.settings.lyrics.floating.enabled, self.settings.lyrics.floating.locked),
                    };
                    pages::now_playing::tab_content(ui, &mut cx, tab, &now, &d, &mut self.np, &mut self.lyrics_view);
                });
            if self.side_panel.is_some() {
                self.side_panel = Some(tab);
            }
        }

        // ---- main content -----------------------------------------------------------
        let side_open = self.side_panel.is_some();
        let mut lib_ev = None;
        let mut search_ev = Vec::new();
        let mut settings_ev = Vec::new();
        let mut detail_ev = None;
        let mut home_retry = false;
        let mut lab_changed = false;
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(bg).inner_margin(egui::Margin { left: 28, right: 20, top: 12, bottom: 0 }))
            .show(ui, |ui| {
                // Home: the playing song's colours behind the top of the page.
                if matches!(self.nav.current(), Route::Home) {
                    let m = ui.max_rect();
                    let panel = egui::Rect::from_min_max(m.min - vec2(28.0, 12.0), m.max + vec2(20.0, 0.0));
                    pages::home_hero::backdrop(ui, panel, bg, self.art_field.as_deref().filter(|_| now.song.is_some()));
                }
                // The empty space of the top bar moves the window (no OS title bar).
                let m = ui.max_rect();
                crate::ui::window_chrome::drag_area(
                    ui,
                    egui::Rect::from_min_size(m.min - vec2(28.0, 12.0), vec2(m.width() + 48.0, crate::ui::window_chrome::DRAG_H)),
                    "central",
                );
                // Top bar: back / forward.
                ui.horizontal(|ui| {
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.add_enabled_ui(self.nav.can_back(), |ui| {
                        if icons::icon_button(ui, Icon::Back, 32.0, false, cx.accent).on_hover_text("Back (Alt+←)").clicked() {
                            cx.act(Action::Back);
                        }
                    });
                    ui.add_enabled_ui(self.nav.can_forward(), |ui| {
                        if icons::icon_button(ui, Icon::Forward, 32.0, false, cx.accent).on_hover_text("Forward (Alt+→)").clicked() {
                            cx.act(Action::Forward);
                        }
                    });
                    if let Some(Err(e)) = &self.ytm_status {
                        ui.add_space(12.0);
                        ui.label(RichText::new(format!("Offline: {}", short(e, 80))).size(12.0).color(Color32::from_rgb(0xFF, 0x9A, 0x9A)));
                    }
                    // Top-right corner: the profile avatar (the Mochy page, like
                    // Android) and, beside it, the YouTube account button.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Leave the corner to the window's caption buttons (unless
                        // the side panel is open and holds them instead).
                        ui.add_space(if side_open { 8.0 } else { crate::ui::window_chrome::reserved_width() - 20.0 });
                        crate::profile::avatar_button(ui, &mut cx, 32.0);
                        ui.add_space(10.0);
                        crate::account::corner_button(ui, &mut cx);
                    });
                });
                ui.add_space(6.0);
                let route = self.nav.current().clone();
                // ---- page motion (Android NavHost transitions, ui/motion.rs) ----
                let area = ui.available_rect_before_wrap();
                let wide_settings = pages::settings::is_wide(area.width());
                let key = match &route {
                    // On a wide window the settings list stays put; its pane animates the page change.
                    Route::Settings | Route::SettingsPage(_) if wide_settings => "settings".to_owned(),
                    // Same for the search pane: the tiles / results beside it slide on their own.
                    Route::Search | Route::SearchResults(_) if pages::search::is_wide(area.width()) => "search".to_owned(),
                    // Library tabs fade (the page itself stays).
                    Route::Library(_) => "library".to_owned(),
                    r => format!("{r:?}"),
                };
                let pos = self.nav.pos();
                let last = self.last_page.replace((route.clone(), pos));
                self.page_motion.track(ui.ctx(), &key, || last.clone().map(|(from, from_pos)| page_kind(&from, from_pos, &route, pos)));
                if let Some((from, _)) = &last
                    && matches!(from, Route::Library(_))
                    && matches!(route, Route::Library(_))
                    && *from != route
                {
                    self.page_motion.restart(ui.ctx(), crate::ui::motion::Kind::Fade);
                }
                let frame = self.page_motion.frame(ui.ctx(), area.width(), self.settings.appearance.animation_speed);
                let settings_page = match &route {
                    Route::Settings => Some(None),
                    Route::SettingsPage(p) => Some(Some(*p)),
                    _ => None,
                };
                crate::ui::motion::apply(ui, area.expand2(vec2(28.0, 0.0)), frame, |ui| {
                if route == Route::Mochy {
                    // The Mochy page lays out its own scrolling (pull-down header, profile page).
                    let update = match &self.update_state {
                        crate::updater::UpdateState::Available(i) | crate::updater::UpdateState::Downloading { info: i, .. } => {
                            Some(format!("{} {}", tr("Version available:"), i.version))
                        }
                        _ => None,
                    };
                    let args = crate::profile::PageArgs { history: &self.data.history, playlists: &self.data.playlists, liked_count: self.data.liked.len(), update };
                    self.profile.show_page(ui, &mut cx, &args);
                    return;
                }
                if let Some(page) = settings_page {
                    // Settings lay out their own scrolling (list + page side by side on a wide window).
                    settings_ev = pages::settings::show(
                        ui,
                        &mut self.settings,
                        SettingsCtx {
                            devices: self.devices.as_ref(),
                            log_file: self.log_file.as_ref(),
                            ytm_status: self.ytm_status.as_ref(),
                            db_error: self.db_error.as_ref(),
                            checking_updates: matches!(self.update_state, crate::updater::UpdateState::Checking),
                        },
                        page,
                        &mut self.settings_pane,
                    );
                    return;
                }
                // Search lays out its own scrolling too (the title collapses into the field).
                if matches!(route, Route::Search | Route::SearchResults(_)) {
                    let env = pages::search::Env {
                        history: &self.data.search_history,
                        library: pages::search::Library {
                            // Library lists for the offline search (local files first).
                            songs: [&self.data.local, &self.browse.lib.songs, &self.data.liked],
                            albums: &self.browse.lib.albums,
                            artists: &self.browse.lib.artists,
                            playlists: &self.data.playlists,
                        },
                        moods: self.browse.moods.as_ref(),
                        bg,
                        speed: self.settings.appearance.animation_speed,
                        results_for: match &route {
                            Route::SearchResults(q) => Some(q.as_str()),
                            _ => None,
                        },
                    };
                    search_ev = pages::search::show(ui, &mut cx, &mut self.search, &env);
                    return;
                }
                let mut page_scroll = egui::ScrollArea::vertical().id_salt(("page", format!("{route:?}"))).auto_shrink([false, false]);
                // Screenshot runs may ask for a scrolled page (`search_shot_setup`).
                let shot_scroll = f32::from_bits(crate::pages::search::SHOT_SCROLL.load(Ordering::Relaxed));
                if self.shots.is_some() && shot_scroll > 0.0 {
                    page_scroll = page_scroll.vertical_scroll_offset(shot_scroll);
                }
                page_scroll.show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - 8.0);
                    match &route {
                        Route::Home => home_retry = pages::home::show(ui, &mut cx, &self.data, &self.browse, &now, grad),
                        Route::Search | Route::SearchResults(_) => {}
                        Route::Library(tab) => lib_ev = pages::library::show(ui, &mut cx, *tab, &self.data, &self.lib, &mut self.browse),
                        Route::LocalPlaylist(id) => {
                            let pl = self.data.playlists.iter().find(|p| p.id == *id);
                            self.mixit.sync_settings(&self.settings);
                            pages::detail::local_playlist(ui, &mut cx, pl, self.data.playlist_songs.get(id), &mut self.browse, &mut self.mixit);
                        }
                        Route::Album(id) => detail_ev = pages::detail::album(ui, &mut cx, self.data.albums.get(id), &mut self.detail_arc),
                        Route::Artist(id) => detail_ev = pages::detail::artist(ui, &mut cx, self.data.artists.get(id), &mut self.detail_arc),
                        Route::Playlist(id) => detail_ev = pages::detail::playlist(ui, &mut cx, self.data.playlists_remote.get(id), &mut self.detail_arc),
                        Route::AudioLab => {
                            if let Some(e) = self.player.engine() {
                                self.audio_lab_view.set_spectrum(e.spectrum());
                            }
                            lab_changed = self.audio_lab_view.show(ui, &mut self.settings.audio_lab, cx.accent);
                            if self.player.is_playing() {
                                crate::ui::pace::animate_after(ui.ctx(), Duration::from_millis(33));
                            }
                        }
                        Route::Settings | Route::SettingsPage(_) | Route::Mochy => {}
                        // ---- library/explore/stats ----
                        Route::Explore => pages::explore::explore(ui, &mut cx, &self.browse),
                        Route::MoodsGenres => pages::explore::moods(ui, &mut cx, &self.browse),
                        Route::Charts | Route::NewReleases | Route::Browse { .. } | Route::ArtistMore { .. } => {
                            pages::explore::browse_page(ui, &mut cx, &self.browse, &route)
                        }
                        Route::HomeSection(key) => pages::explore::home_section(ui, &mut cx, &self.browse, &self.data, key),
                        Route::LibraryArtist(id) => pages::library_views::local_artist(ui, &mut cx, &self.browse, id),
                        Route::LibraryAlbum(id) => pages::library_views::local_album(ui, &mut cx, &self.browse, id),
                        Route::Stats => pages::stats::show(ui, &mut cx, &mut self.browse),
                        Route::Taste => pages::taste::show(ui, &mut cx, &self.browse),
                        Route::Podcasts => crate::podcast::ui::tab(ui, &mut cx, &mut self.podcast),
                        Route::PodcastShow(id) => crate::podcast::ui::show_page(ui, &mut cx, &self.podcast, id),
                        Route::SoundCloud => crate::soundcloud::ui::page(ui, &mut cx, &mut self.soundcloud),
                        Route::SoundCloudUser(id) => crate::soundcloud::ui::user_page(ui, &mut cx, &self.soundcloud, *id),
                        Route::SoundCloudSet(key) => crate::soundcloud::ui::set_page(ui, &mut cx, &self.soundcloud, key),
                        Route::Listen => crate::listen::ui::tab(ui, &mut cx, &mut self.listen),
                        Route::ListenChannel(id) => crate::listen::ui::channel_page(ui, &mut cx, &self.listen, id),
                        Route::ListenPlaylist(id) => crate::listen::ui::playlist_page(ui, &mut cx, &self.listen, id),
                    }
                });
                });
            });

        // ---- page events --------------------------------------------------------------
        if home_retry {
            self.load_home();
        }
        if lab_changed && let Some(e) = self.player.engine() {
            apply_audio_lab(e, &self.settings.audio_lab);
        }
        if let Some(DetailEvent::Retry) = detail_ev {
            match self.nav.current().clone() {
                Route::Album(id) => {
                    self.data.albums.remove(&id);
                }
                Route::Artist(id) => {
                    self.data.artists.remove(&id);
                }
                Route::Playlist(id) => {
                    self.data.playlists_remote.remove(&id);
                }
                _ => {}
            }
        }
        for e in search_ev {
            match e {
                SearchEvent::Submit(q) => self.submit_search(q),
                SearchEvent::DeleteHistory(q) => {
                    self.data.search_history.retain(|h| *h != q);
                    self.svc.db.run(move |db| {
                        crate::db::log_err("remove_search_history", db.remove_search_history(&q));
                    });
                }
                SearchEvent::Back => {
                    if matches!(self.nav.previous(), Some(Route::Search)) {
                        self.nav.back();
                    } else {
                        self.nav.go(Route::Search);
                    }
                }
            }
        }
        match lib_ev {
            Some(LibEvent::AddFolder) => self.pick_folder(),
            Some(LibEvent::CancelScan) => self.scan_cancel.store(true, Ordering::Relaxed),
            Some(LibEvent::Refresh) => self.refresh_library(),
            None => {}
        }
        for e in settings_ev {
            match e {
                SettingsEvent::RefreshDevices => {
                    self.devices = None;
                    self.refresh_devices();
                }
                SettingsEvent::SetOutputDevice(name) => {
                    tracing::info!(?name, "output device selected");
                    self.player.send(mochy_audio::Command::SetOutputDevice { name });
                }
                SettingsEvent::ClearArtCache => self.clear_art_cache(),
                SettingsEvent::OpenDir(p) => open_dir(&p),
                SettingsEvent::CheckUpdates => self.check_updates(true),
                SettingsEvent::Navigate(r) => self.apply(Action::Navigate(r)),
                SettingsEvent::BackToList => {
                    if matches!(self.nav.previous(), Some(Route::Settings)) {
                        self.nav.back();
                    } else {
                        self.nav.go(Route::Settings);
                    }
                }
            }
        }
    }

    fn pick_folder(&mut self) {
        let svc = self.svc.clone();
        self.scan_cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.scan_cancel.clone();
        // rfd's blocking dialog runs on its own thread so the UI keeps painting.
        std::thread::spawn(move || {
            match rfd::FileDialog::new().set_title("Add music folder").pick_folder() {
                Some(dir) => crate::local_scan::spawn_scan(svc, dir, cancel),
                None => tracing::debug!("folder picker cancelled"),
            }
        });
    }

    fn clear_art_cache(&mut self) {
        self.images.clear();
        let bus = self.svc.bus.clone();
        std::thread::spawn(move || {
            let dir = mochy_storage::art_cache_dir();
            let r = std::fs::remove_dir_all(&dir).and_then(|_| std::fs::create_dir_all(&dir));
            bus.toast(match r {
                Ok(()) => "Artwork cache cleared".to_string(),
                Err(e) => format!("Couldn't clear cache: {e}"),
            });
        });
    }

    fn draw_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.at.elapsed().as_secs_f32() < TOAST_SECS);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let bottom = if self.np_open { 24.0 } else { pages::player_bar::BAR_H + 16.0 };
        egui::Area::new(Id::unique("mochy_toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-20.0, -bottom))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                for t in &self.toasts {
                    let age = t.at.elapsed().as_secs_f32();
                    let alpha = ((TOAST_SECS - age) / 0.4).clamp(0.0, 1.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(0x26, 0x26, 0x2A).gamma_multiply(alpha))
                        .corner_radius(12)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.label(RichText::new(&t.text).color(Color32::WHITE.gamma_multiply(alpha)));
                        });
                    ui.add_space(6.0);
                }
            });
    }
}

impl eframe::App for MochyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        self.background_housekeeping(ctx);
        self.player.tick();
        self.track_change_housekeeping();
        // YouTube audio: remember where a long video is (resume later)
        if self.player.is_playing()
            && let Some(s) = self.player.current().filter(|s| crate::listen::is_listen(s))
        {
            crate::listen::store::note(s, self.player.pos, self.player.duration);
        }
        // SoundCloud songs saved before their uploader was kept: link it (once per track)
        self.soundcloud.relink(self.player.queue.songs(), &self.svc);
        self.media_housekeeping();
        if self.integrations.frame(ctx, &self.player, &mut self.settings) {
            self.refresh_library();
        }
        // --- backups: scheduled cloud backup; "Restart now" after a restore ---
        if crate::backup::frame(ctx, &self.svc, &mut self.settings) {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // --- end backups ---
        let results_for = match self.nav.current() {
            Route::SearchResults(q) => Some(q.clone()),
            _ => None,
        };
        crate::pages::search::tick(ctx, &mut self.search, &self.svc, results_for.as_deref());
        self.settings_housekeeping(ctx);
        // "Made for you" mixes: load the cache, regenerate when stale.
        crate::taste::mixes::tick(&self.svc);
        if self.player.is_playing() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        // Floating lyrics live in a child viewport that needs `ui` passes even
        // while the main window is hidden in the tray or minimized.
        if self.settings.lyrics.floating.enabled {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
    }

    /// Transparent clear colour, so the floating lyrics window can be
    /// see-through (the main window paints its own opaque panels).
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // UI language, pushed before drawing so every tr() this frame agrees.
        crate::ui::i18n::set_lang(self.settings.appearance.language);
        // Hidden in the tray: this pass only runs for the floating lyrics
        // (`RequestPaintWhileHidden` in `logic`), so skip the whole app UI.
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.hidden_to_tray || minimized {
            self.profile.frame(&ctx, false, self.settings.appearance.animation_speed);
            self.floating_lyrics_frame(&ctx);
            self.apply_actions();
            return;
        }
        crate::ui::pace::update(&ctx);
        crate::pages::player_styles::begin_frame(&ctx, &mut self.settings, self.player.current(), self.player.volume);
        self.images.begin_frame();
        self.browse.publish_saved(&ctx);
        self.shortcuts(&ctx);
        self.window_housekeeping(&ctx);
        self.theme_housekeeping(&ctx);
        crate::ui::fonts::sync(&ctx, &mut self.settings.fonts); // UI agent: custom fonts
        crate::ui::transitions_ui::set_snapshot(self.player.transition_snapshot(&self.settings));
        self.profile.frame(&ctx, true, self.settings.appearance.animation_speed);
        self.draw(ui);
        self.profile_overlays(&ctx);
        self.handle_dialog(&ctx);
        self.handle_update_modal(&ctx);
        // Mix It: the transition editor window and what it asks for.
        self.mixit.show_editor(&ctx, self.accent);
        for r in self.mixit.take_requests() {
            match r {
                crate::mixit::ui::MixItRequest::Preview { playlist_id, songs, index, at_secs } => {
                    self.player.play_songs(songs.as_ref().clone(), index, false);
                    self.player.set_mixit_playlist(Some((playlist_id, self.mixit.store.clone())));
                    self.player.seek_when_started(at_secs);
                }
            }
        }
        // UI agent: first-run setup (only until finished or skipped).
        if let Some(crate::ui::onboarding::SetupEvent::OpenSettings(q)) = crate::ui::onboarding::show(&ctx, &mut self.settings) {
            self.nav.go(Route::Settings);
            crate::ui::settings_search::set_query(&ctx, q);
        }
        // Once (after updating, or after the first-run setup): open the ID card's
        // page with "Edit profile" up, to pick a name and a picture.
        if !self.settings.misc.profile_intro_done
            // (screenshot runs skip it; `MOCHY_SHOTS_INTRO=1` shows it, debug builds)
            && (self.shots.is_none() || cfg!(debug_assertions) && std::env::var_os("MOCHY_SHOTS_INTRO").is_some())
            && !crate::ui::onboarding::is_open(&self.settings)
            && !self.profile.blocking()
        {
            self.settings.misc.profile_intro_done = true;
            if self.profile.start_intro() {
                self.nav.go(Route::Mochy);
            }
        }
        // Song editing (songedit): edit window, then refresh what an edit touched.
        crate::songedit::ui::show(&ctx, &self.svc, &mut self.images);
        let edited = crate::songedit::take_changed();
        if !edited.is_empty() {
            crate::songedit::apply_queue(&mut self.player.queue);
            if self.lyrics_for.as_ref().is_some_and(|id| edited.contains(id)) {
                self.lyrics_for = None;
            }
            self.refresh_library();
        }
        self.integrations.ui(&ctx);
        let account_fx = self.account.frame(&self.settings);
        self.run_account_effects(account_fx);
        self.draw_toasts(&ctx);
        // Frameless window: caption buttons on top of everything, then the
        // invisible resize band along the edges.
        crate::ui::window_chrome::caption_buttons(&ctx);
        crate::ui::window_chrome::resize_edges(&ctx);
        if let Some(t) = self.copy_request.take() {
            ctx.copy_text(t);
        }
        self.floating_lyrics_frame(&ctx);
        self.apply_actions();
        self.run_shots(&ctx);
        // Settings changed by actions (volume/shuffle) are picked up next frame.
        if self.settings != self.settings_seen {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        tracing::info!("shutting down");
        crate::listen::store::flush();
        self.player.shutdown();
        // Save synchronously so nothing is lost.
        if let Err(e) = SettingsStore::open_default().save(&self.settings) {
            tracing::warn!("settings save on exit failed: {e}");
        }
        // Give the DB worker a moment to flush queued jobs (queue / play record).
        let done = self.svc.db.query(|_| ());
        let _ = self.svc.rt.block_on(async { tokio::time::timeout(Duration::from_secs(2), done).await });
        if let Some((staging, version)) = self.pending_update.take() {
            if let Err(e) = crate::updater::spawn_apply_update(&staging, &version) {
                tracing::error!("failed to launch updater helper: {e}");
            }
        }
        // --- backups: relaunch after "Restart now" (the restore is applied at startup) ---
        crate::backup::on_exit();
        // --- end backups ---
        // --- profiles: relaunch as the profile that was switched to ---
        crate::profile::on_exit();

    }
}

fn initial_accent(s: &AppSettings) -> Color32 {
    if !s.appearance.dynamic_theme
        && let Some(c) = s.appearance.selected_theme_color
    {
        return rgb_u32(c);
    }
    theme::DEFAULT_ACCENT
}

fn rgb_u32(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() }
}

fn pseudo_rand(n: usize) -> usize {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    (t as usize) % n.max(1)
}

fn open_dir(p: &std::path::Path) {
    let _ = std::fs::create_dir_all(p);
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(p).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(p).spawn();
    if let Err(e) = r {
        tracing::warn!("open dir failed: {e}");
    }
}

/// Native window handle for SMTC (Windows); `None` elsewhere.
fn native_hwnd(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = cc.window_handle().ok()?;
    match h.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

/// Screenshot automation for visual checks (`MOCHY_SHOTS=<dir>`).
struct ShotRunner {
    dir: std::path::PathBuf,
    started: std::time::Instant,
    step: usize,
    taken: bool,
    /// `MOCHY_SHOTS_VIDEO` was started (once, even over a restored queue).
    video_started: bool,
    /// A profile-screen state to set up for the current shot (applied next frame).
    prep: Option<String>,
    prepped: Option<usize>,
}

impl MochyApp {
    fn run_shots(&mut self, ctx: &egui::Context) {
        // profile screens: the state a shot needs (see `ProfileUi::debug_shot`)
        if let Some(name) = self.shots.as_mut().and_then(|s| s.prep.take()) {
            #[cfg(debug_assertions)]
            self.profile.debug_shot(&name);
            #[cfg(not(debug_assertions))]
            let _ = name;
        }
        let Some(sr) = self.shots.as_mut() else { return };
        // (name, route, seconds to wait before the shot — Home waits for network/art)
        let genre = Route::Browse { id: "FEmusic_moods_and_genres_category".into(), params: Some("ggMPOg1uX1JOQWZFeDByc2Jm".into()) };
        let results = Route::SearchResults("imagine dragons".into());
        let steps: Vec<(&str, Route, f32)> = vec![
            ("home", Route::Home, 12.0),
            ("search", Route::Search, 10.0),
            // ---- search page states (debug set-up below) ----
            ("search_history", Route::Search, 3.0),
            ("search_typing", Route::Search, 6.0),
            ("search_results", results.clone(), 9.0),
            ("search_filter", results.clone(), 7.0),
            ("search_genre", genre.clone(), 10.0),
            ("search_genre_community", genre.clone(), 4.0),
            ("search_narrow", Route::Search, 4.0),
            ("search_typing_narrow", Route::Search, 6.0),
            ("search_results_narrow", results.clone(), 6.0),
            ("search_scrolled_narrow", results.clone(), 4.0),
            ("library", Route::Library(LibTab::History), 3.0),
            ("audio_lab", Route::AudioLab, 3.0),
            ("settings", Route::Settings, 3.0),
            ("now_playing", Route::Home, 8.0),
            // ---- library/explore/stats ----
            ("explore", Route::Explore, 8.0),
            ("moods", Route::MoodsGenres, 5.0),
            ("charts", Route::Charts, 6.0),
            ("mood_page", genre, 7.0),
            ("lib_songs", Route::Library(LibTab::Songs), 3.0),
            ("lib_albums", Route::Library(LibTab::Albums), 3.0),
            ("lib_artists", Route::Library(LibTab::Artists), 3.0),
            ("lib_recent", Route::Library(LibTab::RecentlyAdded), 3.0),
            ("stats", Route::Stats, 4.0),
            ("recap", Route::Stats, 3.0),
            ("taste", Route::Taste, 4.0),
            // ---- podcasts ----
            ("podcasts", Route::Podcasts, 10.0),
            ("podcast_show", Route::PodcastShow("MPSPPLd9hCvj34W5hZxGsu5etKF6bZ9w4Ap2hl".into()), 10.0),
            ("soundcloud", Route::SoundCloud, 10.0),
            ("soundcloud_user", Route::SoundCloudUser(158041479), 10.0),
            ("soundcloud_discover", Route::SoundCloud, 10.0),
            ("soundcloud_set", Route::SoundCloudSet("soundcloud:system-playlists:trending-by-genre:all-genres".into()), 10.0),
            // ---- YouTube audio ----
            ("listen", Route::Listen, 10.0),
            ("listen_chinese", Route::Listen, 12.0),
            ("listen_chinese2", Route::Listen, 3.0),
            ("listen_channel", Route::ListenChannel(std::env::var("MOCHY_SHOTS_CHANNEL").unwrap_or_else(|_| "UCff5IhR2h6P0YlqxW8tLMTg".into())), 8.0),
            ("listen_channel_scrolled", Route::ListenChannel(std::env::var("MOCHY_SHOTS_CHANNEL").unwrap_or_else(|_| "UCff5IhR2h6P0YlqxW8tLMTg".into())), 4.0),
            ("listen_playlist", Route::ListenPlaylist("PL6ohHrHbM3xUJpydjDRfWrQLe78ciginM".into()), 8.0),
            // ---- settings hub ----
            ("settings_playback", Route::SettingsPage(crate::nav::SettingsPage::Playback), 3.0),
            ("settings_now_playing", Route::SettingsPage(crate::nav::SettingsPage::NowPlaying), 3.0),
            ("settings_customisation", Route::SettingsPage(crate::nav::SettingsPage::Customisation), 3.0),
            // ---- customisation: a playlist header (`MOCHY_SHOTS_PLAYLIST_STYLE=flow|classic|minimal`) ----
            ("playlist", Route::Playlist("VLPLtJCksbabIPyfutcI3Kx9mg6h87p2DXzE".into()), 9.0),
            // modules: `MOCHY_SHOTS_MODULE_ZIPS` / `MOCHY_SHOTS_MODULE` (see modules/mod.rs)
            ("settings_modules", Route::SettingsPage(crate::nav::SettingsPage::Modules), 3.0),
            // ---- profiles: the Mochy page, the profile page and its morph, the sheets, the picker ----
            ("mochy", Route::Mochy, 4.0),
            ("mochy_expanded", Route::Mochy, 4.0),
            ("mochy_invalid", Route::Mochy, 3.0),
            ("profile_morph", Route::Mochy, 3.0),
            ("profile_page", Route::Mochy, 4.0),
            ("edit_profile", Route::Mochy, 3.0),
            ("profiles_sheet", Route::Mochy, 3.0),
            ("passcode", Route::Mochy, 3.0),
            ("create_profile", Route::Mochy, 3.0),
            ("devs", Route::Mochy, 3.0),
            ("whos_listening", Route::Mochy, 4.0),
            ("whos_unlock", Route::Mochy, 4.0),
            // the one-time ID card intro (needs `MOCHY_SHOTS_INTRO=1` and a fresh data dir)
            ("intro", Route::Mochy, 4.0),
        ];
        ctx.request_repaint_after(Duration::from_millis(100));
        // `MOCHY_SHOTS_ONLY=now_playing,settings`: just those shots.
        if let Ok(only) = std::env::var("MOCHY_SHOTS_ONLY") {
            while sr.step < steps.len() && !only.split(',').any(|n| n.trim() == steps[sr.step].0) {
                sr.step += 1;
            }
        }
        if sr.step >= steps.len() {
            if sr.started.elapsed().as_secs_f32() > 1.0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let (name, route, wait) = steps[sr.step].clone();
        if sr.prepped != Some(sr.step) {
            sr.prepped = Some(sr.step);
            sr.prep = Some(name.to_string());
        }
        self.np_open = name == "now_playing";
        if self.np_open {
            self.np_tab = SideTab::Lyrics;
        }
        // Start a song for the Now Playing shot (`MOCHY_SHOTS_VIDEO=<videoId>`).
        if !sr.video_started
            && let Ok(vid) = std::env::var("MOCHY_SHOTS_VIDEO")
        {
            sr.video_started = true;
            let mut song = mochy_core::models::Song::remote(vid.clone(), "Loading…");
            song.thumbnail_url = Some(format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"));
            self.player.play_with_radio(song);
        }
        if self.nav.current() != &route {
            self.nav.go(route);
        }
        search_shot_setup(ctx, name, &mut self.search, &mut self.data);
        if name == "recap" && self.browse.stats.recap.is_none() {
            self.browse.stats.recap = Some(crate::browse::RecapUi { page: 1, page_started: Instant::now() });
        }
        let t = sr.started.elapsed().as_secs_f32();
        if !sr.taken && t >= wait {
            sr.taken = true;
            let path = sr.dir.join(format!("{name}.png"));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.size;
                let mut buf = Vec::with_capacity(w * h * 4);
                for p in &img.pixels {
                    buf.extend_from_slice(&p.to_array());
                }
                if let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                    let _ = rgba.save(&path);
                }
            })));
        } else if sr.taken && t >= wait + 0.7 {
            sr.step += 1;
            sr.taken = false;
            sr.started = std::time::Instant::now();
        }
    }
}

// ---- search: screenshot set-up (debug runs with `MOCHY_SHOTS`) ----
/// Put the search page in the state a shot shows: typing view with
/// history / a typed query, a filter picked, a narrow window, scrolled.
fn search_shot_setup(ctx: &egui::Context, name: &str, st: &mut SearchState, data: &mut pages::Data) {
    {
        if !name.starts_with("search") {
            // the SoundCloud page scrolled down to SoundCloud's Discover rows
            let scroll: f32 = match name {
                "soundcloud_discover" => 1250.0,
                // the YouTube audio tab scrolled to its Chinese story block
                "listen_chinese" => 2050.0,
                "listen_chinese2" => 2750.0,
                // the channel page's video grid, a few rows down
                "listen_channel_scrolled" => 900.0,
                _ => 0.0,
            };
            crate::pages::search::SHOT_SCROLL.store(scroll.to_bits(), std::sync::atomic::Ordering::Relaxed);
            return;
        }
        // Narrow shots use the smallest window (phone layout), the rest the default one.
        let want_w = if name.ends_with("_narrow") { 920.0 } else { 1280.0 };
        let w = ctx.input(|i| i.viewport().inner_rect.map_or(0.0, |r| r.width()));
        if (w - want_w).abs() > 2.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(want_w, 820.0)));
        }
        match name {
            "search_history" => {
                if data.search_history.is_empty() {
                    data.search_history = ["sơn tùng m-tp", "imagine dragons", "lofi chill", "đen vâu"].iter().map(|s| s.to_string()).collect();
                }
                if st.recent.items.is_empty() {
                    use crate::pages::search::logic::{Entry, RecentSearch};
                    use mochy_core::models::{Artist, ShelfItem, Song};
                    let mut song = Song::remote("Kx7B-XvmFtE", "Believer");
                    song.artists = vec![mochy_core::models::ArtistRef::new("Imagine Dragons")];
                    song.thumbnail_url = Some("https://i.ytimg.com/vi/Kx7B-XvmFtE/hqdefault.jpg".into());
                    let artist = Artist { id: "UC0aXrjVxG5pZr99v77wZdPQ".into(), name: "Imagine Dragons".into(), ..Default::default() };
                    st.recent.add(RecentSearch::from_entry(&Entry::new(ShelfItem::Artist(artist), None)));
                    st.recent.add(RecentSearch::from_entry(&Entry::new(ShelfItem::Song(song), None)));
                }
                st.active = true;
                st.query.clear();
            }
            "search_typing" | "search_typing_narrow" => {
                st.active = true;
                if st.query != "son tung" {
                    st.query = "son tung".into();
                    st.edited();
                }
            }
            "search_filter" => st.filter = crate::pages::search::Filter::Music,
            "search_results" | "search_results_narrow" => st.filter = crate::pages::search::Filter::All,
            "search_narrow" => {
                st.active = false;
                st.query.clear();
            }
            _ => {}
        }
        // Scroll the results so the title has collapsed into the field.
        let scroll: f32 = match name {
            "search_scrolled_narrow" => 260.0,
            "search_genre_community" => 420.0,
            _ => 0.0,
        };
        crate::pages::search::SHOT_SCROLL.store(scroll.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}

// ---- library/explore/stats ----
impl MochyApp {
    /// Run what `BrowseState` asked for after an action or a message.
    fn run_browse_effects(&mut self, effects: Vec<crate::browse::Effect>) {
        use crate::browse::Effect;
        for e in effects {
            match e {
                Effect::Act(a) => self.apply(a),
                Effect::PlayNext(songs) => {
                    self.toast(if songs.len() == 1 { format!("{}: {}", tr("Playing next"), songs[0].title) } else { format!("{}: {}", tr("Playing next"), crate::ui::i18n::songs_count(songs.len())) });
                    for s in songs.into_iter().rev() {
                        self.player.play_next(s);
                    }
                }
                Effect::Toast(t) => self.toast(t),
            }
        }
    }
}

// ---- floating desktop lyrics ----
impl MochyApp {
    /// Feed the floating lyrics window and handle what was clicked in it.
    fn floating_lyrics_frame(&mut self, ctx: &egui::Context) {
        use crate::ui::floating_lyrics::FloatAction;
        use mochy_core::settings::FloatingLyricsSettings;
        let mut cfg = self.settings.lyrics.floating.clone();
        cfg.sanitize();
        if cfg.enabled {
            self.ensure_lyrics();
        }
        let song = self.player.current().cloned();
        let cover = if cfg.enabled && cfg.show_cover {
            song.as_ref().and_then(crate::images::song_src).and_then(|src| self.images.get(&src, THUMB_PX))
        } else {
            None
        };
        let offset = song.as_ref().map_or(0, |s| s.lyrics_offset_ms) + self.settings.lyrics.global_offset_ms;
        self.floating.frame(
            ctx,
            &cfg,
            self.settings.lyrics.show,
            &self.lyrics,
            song.as_ref(),
            self.player.pos,
            self.player.duration.unwrap_or(0.0),
            self.player.is_playing(),
            offset,
            cover,
            self.accent,
        );
        let out = self.floating.take();
        let f = &mut self.settings.lyrics.floating;
        if let Some(p) = out.moved_to
            && f.enabled
            && f.position != Some(p)
        {
            f.position = Some(p);
        }
        if let Some(size) = out.resized_to
            && f.enabled
        {
            match f.layout {
                mochy_core::settings::FloatingLayout::Wide => f.wide_size = size,
                mochy_core::settings::FloatingLayout::Tall => f.tall_size = size,
                mochy_core::settings::FloatingLayout::Bar => {}
            }
            f.sanitize();
        }
        for a in out.actions {
            match a {
                FloatAction::Prev => self.player.prev(),
                FloatAction::Toggle => self.player.toggle(),
                FloatAction::Next => self.player.next(),
                FloatAction::Bigger | FloatAction::Smaller => {
                    let f = &mut self.settings.lyrics.floating;
                    let step = if a == FloatAction::Bigger { 2.0 } else { -2.0 };
                    f.font_size = (f.font_size + step).clamp(FloatingLyricsSettings::FONT_MIN, FloatingLyricsSettings::FONT_MAX);
                }
                FloatAction::Lock => {
                    self.settings.lyrics.floating.locked = true;
                    self.toast(tr("Floating lyrics locked — hover the small padlock in their corner to unlock"));
                }
                FloatAction::Close => self.settings.lyrics.floating.enabled = false,
                FloatAction::ShowApp => self.show_window(ctx),
                FloatAction::Unlock => self.settings.lyrics.floating.locked = false,
            }
        }
    }

    /// Now Playing button / tray menu: toggle the floating lyrics, or unlock them.
    fn floating_lyrics_cmd(&mut self, unlock: bool) {
        let f = &mut self.settings.lyrics.floating;
        if unlock {
            f.enabled = true;
            f.locked = false;
        } else {
            f.enabled = !f.enabled;
        }
    }
}

// ---- run in background (tray) ----
impl MochyApp {
    /// Close → hide to tray when background mode is on; keep the tray icon in sync.
    fn background_housekeeping(&mut self, ctx: &egui::Context) {
        let enabled = self.settings.misc.run_in_background;
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if enabled && self.tray.is_active() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.hidden_to_tray = true;
                self.np_open = false;
                tracing::info!("window hidden to the notification area");
            }
        }
        let now = self.player.current().map(|s| {
            let artist = s.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
            if artist.is_empty() { s.title.clone() } else { format!("{} · {}", s.title, artist) }
        });
        let playing = self.player.is_playing();
        self.tray.sync(enabled, now, playing);
        // Background mode switched off while hidden: bring the window back.
        if !enabled && self.hidden_to_tray {
            self.show_window(ctx);
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden_to_tray = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn on_tray(&mut self, ctx: &egui::Context, cmd: crate::tray::TrayCmd) {
        use crate::tray::TrayCmd;
        match cmd {
            TrayCmd::Show => self.show_window(ctx),
            TrayCmd::Toggle => self.player.toggle(),
            TrayCmd::Next => self.player.next(),
            TrayCmd::Prev => self.player.prev(),
            TrayCmd::FloatingLyrics => self.floating_lyrics_cmd(false),
            TrayCmd::FloatingLyricsUnlock => self.floating_lyrics_cmd(true),
            TrayCmd::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
        }
    }
}

/// How the page change `from` (at history position `from_pos`) → `to` moves,
/// like the Android app: covers grow in / the page under them comes back
/// forward, other pages slide by the sidebar order (or history direction).
fn page_kind(from: &Route, from_pos: usize, to: &Route, to_pos: usize) -> crate::ui::motion::Kind {
    use crate::ui::motion::Kind;
    fn cover(r: &Route) -> bool {
        matches!(r, Route::Album(_) | Route::Artist(_) | Route::Playlist(_) | Route::LocalPlaylist(_) | Route::LibraryAlbum(_) | Route::LibraryArtist(_) | Route::PodcastShow(_) | Route::SoundCloudUser(_) | Route::SoundCloudSet(_) | Route::ListenChannel(_) | Route::ListenPlaylist(_))
    }
    // Sidebar order: Home, SoundCloud, Podcasts, YouTube audio, Explore, Search, Library, Stats, Your taste, Audio Lab, Settings.
    fn order(r: &Route) -> i32 {
        match r.section() {
            0 => 0,
            10 => 1,
            9 => 2,
            11 => 3,
            5 => 4,
            1 => 5,
            2 => 6,
            6 => 7,
            7 => 8,
            3 => 9,
            _ => 10,
        }
    }
    let back = to_pos < from_pos;
    if back && cover(from) {
        return Kind::CoverReturn;
    }
    if !back && cover(to) {
        return Kind::CoverOpen;
    }
    let (a, b) = (order(from), order(to));
    if a != b && to_pos == from_pos + 1 {
        // A sidebar jump slides the way the sidebar goes.
        return Kind::Slide { dir: if b > a { 1.0 } else { -1.0 } };
    }
    Kind::Slide { dir: if back { -1.0 } else { 1.0 } }
}

// ---- profiles ----
impl MochyApp {
    /// The profile sheets and "who's listening?" over the whole window, then
    /// what the profile screens asked for this frame.
    fn profile_overlays(&mut self, ctx: &egui::Context) {
        let current = self.player.current().map(|s| s.id.clone());
        let mut cx = Ctx {
            images: &mut self.images,
            actions: &mut self.actions,
            liked: &self.data.liked_ids,
            playlists: &self.data.playlists,
            accent: self.accent,
            radius: self.settings.appearance.thumbnail_corner_radius,
            current_id: current.as_deref(),
            playing: self.player.is_playing(),
        };
        self.profile.show_overlays(ctx, &mut cx);
        for e in self.profile.take_events() {
            use crate::profile::ProfileEvent;
            match e {
                ProfileEvent::Navigate(r) => self.apply(Action::Navigate(r)),
                ProfileEvent::OpenRecap { previous_month } => {
                    self.browse.set_stats_period(mochy_storage::StatsPeriod::Month, u32::from(previous_month));
                    self.browse.stats.recap = Some(crate::browse::RecapUi { page: 0, page_started: Instant::now() });
                    self.apply(Action::Navigate(Route::Stats));
                }
                ProfileEvent::CheckUpdates => self.check_updates(true),
                ProfileEvent::ShowUpdate => self.update_modal_open = true,
                ProfileEvent::Restart => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ProfileEvent::Toast(t) => self.toast(t),
            }
        }
    }
}
