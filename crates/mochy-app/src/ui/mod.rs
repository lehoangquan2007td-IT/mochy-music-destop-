//! UI modules. Ownership (parallel development):
//! - `audio_lab`, `lyrics_view`, `theme` — reusable widgets (Audio Lab / lyrics / palette).
//! - everything else in mochy-app — app shell, state, pages, player controller.

pub mod audio_lab;
pub mod i18n;
pub mod lyrics_view;
pub mod pace;
pub mod theme;
pub mod transitions_ui;
// ---- UI agent: fonts, settings search, first-run setup ----
pub mod fonts;
pub mod fonts_ui;
pub mod onboarding;
pub mod settings_search;
pub mod sheet;
// ---- update notification sheet ----
pub mod update_modal;
// ---- floating desktop lyrics ----
pub mod floating_lyrics;
// ---- settings hub: page motion + Android-style controls ----
pub mod controls;
pub mod looks;
pub mod motion;
pub mod window_chrome;
// ---- customisation page ----
pub mod customisation;
