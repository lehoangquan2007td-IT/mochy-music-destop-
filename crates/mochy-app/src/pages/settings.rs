//! Settings, laid out like the Android app's (`MochySettingsScreen`): a list
//! of category bubbles (Audio Lab, Playback, Now playing, App behaviour,
//! Customisation, Storage, Integrations, Modules, About), each opening its
//! own page. The groups themselves are the same as before.

use std::path::PathBuf;

use egui::{Color32, Rect, RichText, Stroke, Ui, UiBuilder, pos2, vec2};
use mochy_core::settings::{AppSettings, AudioQuality, Language};
use mochy_lyrics::ProviderId;

use crate::nav::{Route, SettingsPage};
use crate::ui::controls;
use crate::ui::i18n::tr;
use crate::ui::motion::{Kind, Motion};
use crate::ui::settings_search as search;
use crate::widgets::icons::{self, Icon};
use crate::widgets::{TEXT, TEXT_DIM};

pub enum SettingsEvent {
    RefreshDevices,
    SetOutputDevice(Option<String>),
    ClearArtCache,
    OpenDir(PathBuf),
    CheckUpdates,
    /// Open a page (a settings category, or the Audio Lab).
    Navigate(Route),
    /// From a settings page back to the list.
    BackToList,
}

pub struct SettingsCtx<'a> {
    pub devices: Option<&'a Vec<String>>,
    pub log_file: Option<&'a PathBuf>,
    pub ytm_status: Option<&'a Result<(), String>>,
    pub db_error: Option<&'a String>,
    pub checking_updates: bool,
}

/// A settings group (title + card), filtered by the settings search.
fn group(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    crate::ui::settings_search::group(ui, title, body);
}

/// Settings → Floating lyrics: on/off, layout, theme, picture, size.
fn floating_lyrics_section(ui: &mut Ui, f: &mut mochy_core::settings::FloatingLyricsSettings) {
    f.sanitize();
    controls::switch(ui, &mut f.enabled, tr("Show floating lyrics on the desktop"));
    hint(ui, tr("Also from Now Playing (Floating lyrics) and the tray menu."));
    let enabled = f.enabled;
    controls::reveal(ui, "floating_lyrics_options", enabled, |ui| floating_lyrics_options(ui, f));
}

fn floating_lyrics_options(ui: &mut Ui, f: &mut mochy_core::settings::FloatingLyricsSettings) {
    use mochy_core::settings::{FloatingArtwork, FloatingDevice, FloatingLayout, FloatingLyricsSettings as F, FloatingTheme};
    controls::switch(ui, &mut f.locked, tr("Lock (no moving, buttons hidden)"));

    ui.add_space(6.0);
    ui.label(RichText::new(tr("Layout")).strong().color(TEXT));
    ui.horizontal(|ui| {
        ui.selectable_value(&mut f.layout, FloatingLayout::Bar, tr("Bar"));
        ui.selectable_value(&mut f.layout, FloatingLayout::Wide, tr("Wide card"));
        ui.selectable_value(&mut f.layout, FloatingLayout::Tall, tr("Tall card"));
    });

    ui.add_space(6.0);
    ui.label(RichText::new(tr("Style")).strong().color(TEXT));
    let accent = ui.visuals().selection.bg_fill;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
        for t in FloatingTheme::ALL {
            if crate::ui::floating_lyrics::theme_swatch(ui, t, accent, f.theme == t).clicked() {
                f.theme = t;
            }
        }
    });

    ui.add_space(6.0);
    match f.layout {
        FloatingLayout::Bar => {
            ui.horizontal(|ui| {
                ui.label(tr("Window width"));
                ui.add(egui::Slider::new(&mut f.width, F::WIDTH_MIN..=F::WIDTH_MAX).step_by(10.0).suffix(" px"));
            });
            controls::switch(ui, &mut f.two_lines, tr("Show the next line"));
            if f.theme != FloatingTheme::TextOnly {
                controls::switch(ui, &mut f.show_cover, tr("Show the cover"));
            }
        }
        FloatingLayout::Wide | FloatingLayout::Tall => {
            ui.horizontal(|ui| {
                ui.label(tr("Picture"));
                ui.selectable_value(&mut f.artwork, FloatingArtwork::Cover, tr("Album cover"));
                ui.selectable_value(&mut f.artwork, FloatingArtwork::Vinyl, tr("Vinyl record"));
                ui.selectable_value(&mut f.artwork, FloatingArtwork::Backdrop, tr("Cover as background"));
                ui.selectable_value(&mut f.artwork, FloatingArtwork::Hidden, tr("None"));
            });
            if f.layout == FloatingLayout::Tall {
                ui.horizontal(|ui| {
                    ui.label(tr("Frame"));
                    ui.selectable_value(&mut f.device, FloatingDevice::Plain, tr("No frame"));
                    ui.selectable_value(&mut f.device, FloatingDevice::Phone, tr("Phone"));
                    ui.selectable_value(&mut f.device, FloatingDevice::Pod, tr("Music player"));
                });
            }
            let (size, lo, hi) = if f.layout == FloatingLayout::Wide {
                (&mut f.wide_size, F::WIDE_MIN, F::WIDE_MAX)
            } else {
                (&mut f.tall_size, F::TALL_MIN, F::TALL_MAX)
            };
            ui.horizontal(|ui| {
                ui.label(tr("Card width"));
                ui.add(egui::Slider::new(&mut size[0], lo[0]..=hi[0]).step_by(10.0).suffix(" px"));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Card height"));
                ui.add(egui::Slider::new(&mut size[1], lo[1]..=hi[1]).step_by(10.0).suffix(" px"));
            });
            hint(ui, tr("While unlocked, drag the bottom-right corner of the card to resize it."));
        }
    }
    ui.horizontal(|ui| {
        ui.label(tr("Text size"));
        ui.add(egui::Slider::new(&mut f.font_size, F::FONT_MIN..=F::FONT_MAX).step_by(1.0).suffix(" pt"));
    });
    if f.theme != FloatingTheme::TextOnly {
        ui.horizontal(|ui| {
            ui.label(tr("Background opacity"));
            ui.add(egui::Slider::new(&mut f.opacity, 0.2..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
        });
    }
    ui.horizontal(|ui| {
        if f.position.is_some() && ui.small_button(tr("Reset position")).clicked() {
            f.position = None;
        }
        let d = F::default();
        let sized = match f.layout {
            FloatingLayout::Bar => f.width != d.width || f.font_size != d.font_size,
            FloatingLayout::Wide => f.wide_size != d.wide_size,
            FloatingLayout::Tall => f.tall_size != d.tall_size,
        };
        if sized && ui.small_button(tr("Reset size")).clicked() {
            match f.layout {
                FloatingLayout::Bar => {
                    f.width = d.width;
                    f.font_size = d.font_size;
                }
                FloatingLayout::Wide => f.wide_size = d.wide_size,
                FloatingLayout::Tall => f.tall_size = d.tall_size,
            }
        }
    });
    hint(ui, tr("Hover the floating lyrics to drag them or use their buttons. Locked, they stay put; rest the mouse on the small padlock in their corner to unlock."));
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT_DIM));
}

fn quality_label(q: AudioQuality) -> &'static str {
    tr(match q {
        AudioQuality::Auto => "Auto",
        AudioQuality::Low => "Low",
        AudioQuality::Medium => "Medium",
        AudioQuality::High => "High",
        AudioQuality::Lossless => "Lossless",
        AudioQuality::HiResLossless => "Hi-Res Lossless",
        AudioQuality::DolbyAtmos => "Dolby Atmos",
    })
}

/// Language picker: options stay in their own language (standard practice).
fn language_picker(ui: &mut Ui, s: &mut AppSettings) {
    ui.horizontal(|ui| {
        ui.label(tr("Language"));
        let current = match s.appearance.language {
            Language::En => "English",
            Language::Vi => "Tiếng Việt",
        };
        egui::ComboBox::from_id_salt("ui_language").selected_text(current).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.appearance.language, Language::En, "English");
            ui.selectable_value(&mut s.appearance.language, Language::Vi, "Tiếng Việt");
        });
    });
}

/// Width from which the settings list stays at the left and its pages open
/// beside it (Android `SettingsPane` on a wide screen).
const WIDE: f32 = 860.0;

fn page_title(p: SettingsPage) -> &'static str {
    tr(match p {
        SettingsPage::Playback => "Playback",
        SettingsPage::NowPlaying => "Now playing",
        SettingsPage::Behaviour => "App behaviour",
        SettingsPage::Customisation => "Customisation",
        SettingsPage::Storage => "Storage",
        SettingsPage::Integrations => "Integrations",
        SettingsPage::Modules => "Modules",
        SettingsPage::About => "About",
    })
}

fn page_icon(p: SettingsPage) -> Icon {
    match p {
        SettingsPage::Playback => Icon::Play,
        SettingsPage::NowPlaying => Icon::Lyrics,
        SettingsPage::Behaviour => Icon::Settings,
        SettingsPage::Customisation => Icon::Palette,
        SettingsPage::Storage => Icon::Storage,
        SettingsPage::Integrations => Icon::Link,
        SettingsPage::Modules => Icon::Puzzle,
        SettingsPage::About => Icon::Info,
    }
}

/// Whether the settings list and its page share the window (decides whether
/// the main page motion or the settings pane animates a category change).
pub fn is_wide(width: f32) -> bool {
    width >= WIDE
}

/// Settings: the list of categories, and the page of the one picked. On a
/// wide window the list stays at the left and the page opens beside it with
/// its own slide (`pane`); on a narrow one each is a page of its own (the
/// main page motion animates between them).
pub fn show(ui: &mut Ui, s: &mut AppSettings, sc: SettingsCtx, page: Option<SettingsPage>, pane: &mut Motion) -> Vec<SettingsEvent> {
    let mut ev = Vec::new();
    let full = ui.available_rect_before_wrap();
    let searching = search::active(ui.ctx());
    let speed = s.appearance.animation_speed;
    if is_wide(full.width()) {
        let list_w = (full.width() * 0.38).clamp(300.0, 400.0);
        let list_rect = Rect::from_min_size(full.min, vec2(list_w, full.height()));
        let page_rect = Rect::from_min_max(pos2(list_rect.right() + 1.0, full.top()), full.max);

        let mut list = ui.new_child(UiBuilder::new().max_rect(list_rect).id_salt("settings_list"));
        egui::ScrollArea::vertical().id_salt("settings_list_scroll").auto_shrink([false, false]).show(&mut list, |ui| {
            ui.set_max_width(list_w - 18.0);
            hub(ui, page.filter(|_| !searching), false, &mut ev);
        });
        ui.painter().vline(list_rect.right(), full.y_range(), Stroke::new(0.8, Color32::from_white_alpha(26)));

        let key = match (searching, page) {
            (true, _) => "search".to_owned(),
            (false, Some(p)) => format!("{p:?}"),
            (false, None) => "none".to_owned(),
        };
        pane.track(ui.ctx(), &key, || Some(Kind::Slide { dir: 1.0 }));
        let frame = pane.frame(ui.ctx(), page_rect.width(), speed);
        let inner = Rect::from_min_max(page_rect.min + vec2(26.0, 0.0), page_rect.max);
        let mut pu = ui.new_child(UiBuilder::new().max_rect(inner).id_salt("settings_page"));
        crate::ui::motion::apply(&mut pu, page_rect, frame, |ui| {
            egui::ScrollArea::vertical().id_salt(("settings_page_scroll", &key)).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width() - 8.0);
                if searching {
                    results(ui, s, &sc, &mut ev);
                } else if let Some(p) = page {
                    page_header(ui, p, false, &mut ev);
                    page_body(ui, p, s, &sc, &mut ev);
                } else {
                    placeholder(ui);
                }
            });
        });
        ui.advance_cursor_after_rect(full);
    } else {
        let key = format!("{page:?}");
        egui::ScrollArea::vertical().id_salt(("settings_narrow", key)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            match page {
                None => {
                    hub(ui, None, true, &mut ev);
                    if searching {
                        results(ui, s, &sc, &mut ev);
                    }
                }
                Some(p) => {
                    page_header(ui, p, true, &mut ev);
                    page_body(ui, p, s, &sc, &mut ev);
                }
            }
        });
    }
    ev
}

/// The list: big title, search, then one bubble per category.
fn hub(ui: &mut Ui, selected: Option<SettingsPage>, narrow: bool, ev: &mut Vec<SettingsEvent>) {
    ui.add_space(4.0);
    ui.label(RichText::new(tr("Settings")).font(crate::ui::theme::heading(ui.ctx(), 34.0)).strong().color(TEXT));
    ui.add_space(10.0);
    search::search_box(ui);
    if narrow && search::active(ui.ctx()) {
        return;
    }
    ui.add_space(16.0);
    ui.spacing_mut().item_spacing.y = 12.0;
    let id = ui.scope_id().with("settings_bubbles");
    if controls::category_bubble(ui, id.with("lab"), Icon::AudioLab, "Audio Lab", false, narrow).clicked() {
        ev.push(SettingsEvent::Navigate(Route::AudioLab));
    }
    for p in SettingsPage::ALL {
        if controls::category_bubble(ui, id.with(p), page_icon(p), page_title(p), selected == Some(p), narrow).clicked() {
            search::set_query(ui.ctx(), "");
            ev.push(SettingsEvent::Navigate(Route::SettingsPage(p)));
        }
    }
    ui.add_space(24.0);
}

/// A page's title; on a narrow window with a way back to the list.
fn page_header(ui: &mut Ui, p: SettingsPage, back: bool, ev: &mut Vec<SettingsEvent>) {
    ui.add_space(4.0);
    if back {
        let r = ui
            .horizontal(|ui| {
                let (b, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                icons::paint(ui.painter(), b, Icon::Back, TEXT_DIM);
                ui.label(RichText::new(tr("Settings")).size(14.0).color(TEXT_DIM));
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            ev.push(SettingsEvent::BackToList);
        }
        ui.add_space(2.0);
    }
    ui.label(RichText::new(page_title(p)).font(crate::ui::theme::heading(ui.ctx(), 34.0)).strong().color(TEXT));
    ui.add_space(6.0);
}

/// The space beside the list before a category is picked.
fn placeholder(ui: &mut Ui) {
    let h = ui.available_height().max(320.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), h), egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.add_space(h * 0.32);
        let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), egui::Sense::hover());
        icons::paint(ui.painter(), r, Icon::Settings, Color32::from_white_alpha(90));
        ui.add_space(14.0);
        ui.label(RichText::new(tr("Pick a category on the left to see its settings.")).size(15.0).color(Color32::from_white_alpha(128)));
    });
}

/// Search results: every page's matching groups under the page's name.
fn results(ui: &mut Ui, s: &mut AppSettings, sc: &SettingsCtx, ev: &mut Vec<SettingsEvent>) {
    for p in SettingsPage::ALL {
        let id = egui::Id::unique(("settings_result_page", p));
        let had: bool = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(true);
        if had {
            ui.add_space(14.0);
            let r = ui
                .horizontal(|ui| {
                    let (b, _) = ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                    ui.painter().circle_filled(b.center(), 14.0, controls::ICON_BG);
                    icons::paint(ui.painter(), b.shrink(7.0), page_icon(p), Color32::WHITE);
                    ui.label(RichText::new(page_title(p)).font(crate::ui::theme::subheading(ui.ctx(), 16.0)).strong().color(TEXT));
                    ui.label(RichText::new("›").size(18.0).color(TEXT_DIM));
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() {
                search::set_query(ui.ctx(), "");
                ev.push(SettingsEvent::Navigate(Route::SettingsPage(p)));
            }
        }
        let before = search::shown_now(ui.ctx());
        page_body(ui, p, s, sc, ev);
        let found = search::shown_now(ui.ctx()) > before;
        if found != had {
            ui.ctx().data_mut(|d| d.insert_temp(id, found));
            ui.ctx().request_repaint();
        }
    }
    ui.add_space(30.0);
}

/// The groups of one page. Everything here goes through `group()` /
/// `search::section`, so the settings search can filter it.
fn page_body(ui: &mut Ui, p: SettingsPage, s: &mut AppSettings, sc: &SettingsCtx, ev: &mut Vec<SettingsEvent>) {
    match p {
        SettingsPage::Playback => playback_page(ui, s, sc, ev),
        SettingsPage::NowPlaying => {
            crate::pages::player_styles::now_playing_section(ui, s);
            lyrics_group(ui, s);
            group(ui, tr("Floating lyrics"), |ui| floating_lyrics_section(ui, &mut s.lyrics.floating));
        }
        SettingsPage::Behaviour => behaviour_page(ui, s, sc, ev),
        SettingsPage::Customisation => customisation_page(ui, s),
        SettingsPage::Storage => {
            search::section(ui, "downloads", "offline cache", |ui| crate::downloads::ui::settings_section(ui, s));
            storage_group(ui, sc, ev);
            search::section(ui, "backup", "backup restore webdav cloud zip", |ui| crate::backup::settings_section(ui, s));
        }
        SettingsPage::Integrations => {
            search::section(ui, "account", "youtube google sign in", |ui| crate::account::settings_section(ui, s));
            search::section(ui, "integrations", "discord last.fm listenbrainz scrobble import", |ui| crate::integrations::settings_section(ui, s));
        }
        SettingsPage::Modules => modules_page(ui, s),
        SettingsPage::About => about_group(ui),
    }
    ui.add_space(30.0);
}

fn playback_page(ui: &mut Ui, s: &mut AppSettings, sc: &SettingsCtx, ev: &mut Vec<SettingsEvent>) {
    group(ui, tr("Playback"), |ui| {
        ui.horizontal(|ui| {
            ui.label(tr("Audio quality"));
            egui::ComboBox::from_id_salt("quality").selected_text(quality_label(s.playback.audio_quality)).show_ui(ui, |ui| {
                for q in [AudioQuality::Auto, AudioQuality::Low, AudioQuality::Medium, AudioQuality::High] {
                    ui.selectable_value(&mut s.playback.audio_quality, q, quality_label(q));
                }
            });
        });
        controls::switch(ui, &mut s.playback.audio_normalization, tr("Normalize volume (YouTube loudness)"));
        controls::switch(ui, &mut s.audio_lab.normalize_replay_gain, tr("Use ReplayGain tags for local files"));
        controls::switch(ui, &mut s.playback.auto_skip_next_on_error, tr("Skip to the next song when a stream fails"));
        controls::switch(ui, &mut s.taste.rerank_radio, tr("Use your taste to order radio"));
        // ---- autoplay (Android cc63155d) ----
        controls::switch(ui, &mut s.playback.autoplay, tr("Autoplay similar songs when a playlist or album ends"));
        hint(ui, tr("A song's radio (playing a single song, Start radio) keeps going either way."));
        // ---- end autoplay ----
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(tr("Output device"));
            let current = s.playback.output_device.clone();
            let label = current.clone().unwrap_or_else(|| tr("System default").into());
            egui::ComboBox::from_id_salt("outdev").selected_text(label).width(280.0).show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), tr("System default")).clicked() && current.is_some() {
                    s.playback.output_device = None;
                    ev.push(SettingsEvent::SetOutputDevice(None));
                }
                match sc.devices {
                    None => {
                        ui.label(tr("Loading devices…"));
                    }
                    Some(list) if list.is_empty() => {
                        ui.label(RichText::new(tr("No devices reported by the engine")).color(TEXT_DIM));
                    }
                    Some(list) => {
                        for d in list {
                            let sel = current.as_deref() == Some(d.as_str());
                            if ui.selectable_label(sel, d).clicked() && !sel {
                                s.playback.output_device = Some(d.clone());
                                ev.push(SettingsEvent::SetOutputDevice(Some(d.clone())));
                            }
                        }
                    }
                }
            });
            if ui.button(tr("Refresh")).clicked() {
                ev.push(SettingsEvent::RefreshDevices);
            }
        });
    });
    search::section(ui, "transitions", "crossfade crossmix fade", |ui| crate::ui::transitions_ui::transitions_section(ui, s));
}

fn behaviour_page(ui: &mut Ui, s: &mut AppSettings, sc: &SettingsCtx, ev: &mut Vec<SettingsEvent>) {
    group(ui, tr("App behaviour"), |ui| {
        language_picker(ui, s);
        controls::switch(ui, &mut s.misc.persistent_queue, tr("Restore the queue on startup"));
        controls::switch(ui, &mut s.misc.run_in_background, tr("Run in background"));
        hint(ui, tr("Closing the window keeps the music playing; Mochy stays in the notification area (tray). Click its icon to reopen, right-click for controls and Quit."));
    });
    group(ui, tr("Updates"), |ui| {
        controls::switch(ui, &mut s.updates.auto_check, tr("Automatically check for updates on startup"));
        ui.horizontal(|ui| {
            let label = if sc.checking_updates { tr("Checking for updates…") } else { tr("Check for updates") };
            if ui.add_enabled(!sc.checking_updates, egui::Button::new(label)).clicked() {
                ev.push(SettingsEvent::CheckUpdates);
            }
            hint(ui, &format!("{} v{}", tr("Current version:"), env!("CARGO_PKG_VERSION")));
        });
        hint(ui, tr("Updating only replaces the app executable; your login session and Audio Lab settings are preserved."));
    });
}

/// Settings → Customisation (Android `CustomisationScreen`).
fn customisation_page(ui: &mut Ui, s: &mut AppSettings) {
    group(ui, tr("Theme"), |ui| {
        controls::switch(ui, &mut s.appearance.dynamic_theme, tr("Dynamic theme (accent from artwork)"));
        let fixed = !s.appearance.dynamic_theme;
        controls::reveal(ui, "custom_accent", fixed, |ui| {
            ui.horizontal(|ui| {
                let mut custom = s.appearance.selected_theme_color.is_some();
                if ui.checkbox(&mut custom, tr("Custom accent color")).changed() {
                    s.appearance.selected_theme_color = if custom { Some(0x8E8E8E) } else { None };
                }
                if let Some(c) = s.appearance.selected_theme_color {
                    let mut rgb = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                        s.appearance.selected_theme_color = Some(((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | rgb[2] as u32);
                    }
                }
            });
        });
        if s.appearance.dynamic_theme {
            hint(ui, tr("Turn off the dynamic theme to pick a fixed accent color."));
        }
        controls::switch(ui, &mut s.appearance.pure_black, tr("Pure black background"));
        ui.horizontal(|ui| {
            ui.label(tr("Cover corner radius"));
            ui.add(egui::Slider::new(&mut s.appearance.thumbnail_corner_radius, 0.0..=32.0).suffix(" px"));
        });
    });
    crate::ui::fonts_ui::settings_section(ui, s); // UI agent: custom fonts
    crate::pages::player_styles::appearance_section(ui, s);
}

/// Settings → Modules.
fn modules_page(ui: &mut Ui, _s: &mut AppSettings) {
    group(ui, tr("Modules"), |ui| {
        hint(ui, tr("Modules add song sources, lyrics, audio effects and looks to Mochy."));
    });
}

fn lyrics_group(ui: &mut Ui, s: &mut AppSettings) {
    group(ui, tr("Lyrics"), |ui| {
        controls::switch(ui, &mut s.lyrics.show, tr("Show lyrics"));
        ui.horizontal(|ui| {
            ui.label(tr("Text size"));
            ui.add(egui::Slider::new(&mut s.lyrics.text_size, 0.6..=2.0).step_by(0.05).suffix("×"));
        });
        ui.horizontal(|ui| {
            ui.label(tr("Lyric sync offset (all songs)"));
            if ui.small_button("−0.5 s").clicked() {
                s.lyrics.global_offset_ms = (s.lyrics.global_offset_ms - 500).max(-10_000);
            }
            ui.label(RichText::new(format!("{:+} ms", s.lyrics.global_offset_ms)).color(TEXT));
            if ui.small_button("+0.5 s").clicked() {
                s.lyrics.global_offset_ms = (s.lyrics.global_offset_ms + 500).min(10_000);
            }
            if s.lyrics.global_offset_ms != 0 && ui.small_button(tr("Reset")).clicked() {
                s.lyrics.global_offset_ms = 0;
            }
        });
        hint(ui, tr("Lyrics run ahead of the vocals? Press − to delay them (Bluetooth / TV setups)."));
        crate::lyrics_extras::settings_ui::lyrics_extras_section(ui, s);
        ui.label(RichText::new(tr("Providers (top = highest priority)")).color(TEXT));
        provider_editor(ui, s);
    });
}

fn storage_group(ui: &mut Ui, sc: &SettingsCtx, ev: &mut Vec<SettingsEvent>) {
    group(ui, tr("Storage"), |ui| {
        let rows = [
            (tr("Data"), mochy_storage::data_dir()),
            (tr("Database"), mochy_storage::db_path()),
            (tr("Cache"), mochy_storage::cache_dir()),
            (tr("Artwork cache"), mochy_storage::art_cache_dir()),
        ];
        egui::Grid::new("paths").num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
            for (name, p) in rows {
                ui.label(RichText::new(name).color(TEXT_DIM));
                ui.label(RichText::new(p.display().to_string()).monospace().size(12.0));
                let dir = if p.is_dir() { p.clone() } else { p.parent().map(|x| x.to_path_buf()).unwrap_or(p.clone()) };
                if ui.small_button(tr("Open")).clicked() {
                    ev.push(SettingsEvent::OpenDir(dir));
                }
                ui.end_row();
            }
            if let Some(l) = sc.log_file {
                ui.label(RichText::new(tr("Log file")).color(TEXT_DIM));
                ui.label(RichText::new(l.display().to_string()).monospace().size(12.0));
                if ui.small_button(tr("Open")).clicked()
                    && let Some(d) = l.parent()
                {
                    ev.push(SettingsEvent::OpenDir(d.to_path_buf()));
                }
                ui.end_row();
            }
        });
        if ui.button(tr("Clear artwork cache")).clicked() {
            ev.push(SettingsEvent::ClearArtCache);
        }
        if let Some(e) = sc.db_error {
            ui.label(RichText::new(format!("Database error (using a temporary in-memory DB): {e}")).color(Color32::from_rgb(0xFF, 0x8A, 0x8A)));
        }
        match sc.ytm_status {
            Some(Ok(())) => hint(ui, tr("YouTube Music: connected")),
            Some(Err(e)) => {
                ui.label(RichText::new(format!("YouTube Music: {e}")).color(Color32::from_rgb(0xFF, 0x8A, 0x8A)));
            }
            None => hint(ui, tr("YouTube Music: connecting…")),
        }
    });
}

fn about_group(ui: &mut Ui) {
    group(ui, tr("About"), |ui| {
        ui.label(RichText::new(format!("Mochy Music desktop {}", env!("CARGO_PKG_VERSION"))).strong());
        ui.label(tr("A desktop port of the Mochy Music Android app, written in Rust (egui)."));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Based on the original"));
            ui.hyperlink_to("Mochy Music", "https://github.com/realidkroo/Mochy-Music");
            ui.label(tr("project (a Metrolist fork) — all credit for the design and features goes to its authors."));
        });
        ui.label(
            "This program is free software: you can redistribute it and/or modify it under the terms of the GNU General \
             Public License as published by the Free Software Foundation, either version 3 of the License, or (at your \
             option) any later version. It is distributed WITHOUT ANY WARRANTY; see the GNU GPL v3 for details.",
        );
        ui.hyperlink_to("GNU GPL v3", "https://www.gnu.org/licenses/gpl-3.0.html");
        hint(ui, tr("Not affiliated with Google or YouTube."));
    });
}

/// Ordered provider list with enable checkboxes and up/down buttons.
/// Stored as the ordered list of *enabled* provider ids (empty = all, default order).
#[allow(clippy::needless_range_loop)]
fn provider_editor(ui: &mut Ui, s: &mut AppSettings) {
    let implemented: Vec<ProviderId> = ProviderId::all().iter().copied().filter(|p| p.implemented()).collect();
    let enabled: Vec<ProviderId> = crate::lyrics::provider_order(&s.lyrics);
    let mut rows: Vec<(ProviderId, bool)> = enabled.iter().map(|p| (*p, true)).collect();
    for p in &implemented {
        if !enabled.contains(p) {
            rows.push((*p, false));
        }
    }
    let mut changed = false;
    let n = rows.len();
    let mut swap: Option<(usize, usize)> = None;
    for i in 0..n {
        ui.horizontal(|ui| {
            let (p, mut on) = rows[i];
            if ui.checkbox(&mut on, p.display_name()).changed() {
                rows[i].1 = on;
                changed = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(i + 1 < n, egui::Button::new("▼").small()).clicked() {
                    swap = Some((i, i + 1));
                }
                if ui.add_enabled(i > 0, egui::Button::new("▲").small()).clicked() {
                    swap = Some((i, i - 1));
                }
            });
        });
    }
    if let Some((a, b)) = swap {
        rows.swap(a, b);
        changed = true;
    }
    let unimpl: Vec<&str> = ProviderId::all().iter().filter(|p| !p.implemented()).map(|p| p.display_name()).collect();
    hint(ui, &format!("Not available on desktop yet: {}. With none selected, all providers are used.", unimpl.join(", ")));
    if changed {
        s.lyrics.provider_order = rows.iter().filter(|(_, on)| *on).map(|(p, _)| p.id().to_string()).collect();
    }
}
