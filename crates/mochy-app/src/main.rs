#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mochy Music desktop — app shell.
//!
//! CLI:
//!   mochy-app                      start the GUI
//!   mochy-app --smoke [QUERY] [--secs N]
//!                                  headless integration run: DB, YTM home,
//!                                  search QUERY, resolve + play the first
//!                                  song for N seconds, lyrics; logs events.

mod account;
mod actions;
mod app;
mod backup;
mod browse;
mod controller;
mod db;
mod downloads;
mod images;
mod integrations;
mod local_scan;
mod logging;
mod listen;
mod lyrics;
mod lyrics_extras;
mod media_keys;
// Mix It (custom playlist transitions)
mod mixit;
// Modules (Settings → Modules)
mod modules;
mod nav;
mod pages;
mod playlist_cover;
mod podcast;
// Profiles and the Mochy page
mod profile;
mod queue;
mod services;
mod smoke;
mod soundcloud;
mod songedit;
mod stream_facts;
mod taste;
mod tray;
mod ui;
mod updater;
mod widgets;

fn main() {
    if let Some(code) = updater::maybe_handle_cli() {
        std::process::exit(code);
    }

    // Debug builds: `--update-modal-demo <dir>` renders the update sheet's
    // states to PNGs (no settings, database or network touched).
    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == "--update-modal-demo") {
            let dir = args.get(i + 1).map(std::path::PathBuf::from).unwrap_or_else(|| "update-modal-shots".into());
            ui::update_modal::demo::run(dir, app::ICON_PNG);
            return;
        }
        if let Some(i) = args.iter().position(|a| a == "--floating-lyrics-demo") {
            let dir = args.get(i + 1).map(std::path::PathBuf::from).unwrap_or_else(|| "floating-lyrics-shots".into());
            ui::floating_lyrics::demo::run(dir, app::ICON_PNG);
            return;
        }
    }

    // Single instance for the GUI (before logging, so a second launch doesn't
    // touch the running app's log): it asks the running app to show itself.
    let gui = !std::env::args().any(|a| a == "--smoke") && std::env::var_os("MOCHY_SHOTS").is_none();
    // --- backups: "Restart now" after a restore waits for the old window to close ---
    if gui {
        backup::startup_cli();
    }
    // --- end backups ---
    let instance = if gui {
        match tray::claim_single_instance() {
            Some(i) => Some(i),
            None => return,
        }
    } else {
        None
    };
    // --- profiles: pick the open profile's data folder before anything opens a file ---
    mochy_storage::profiles::init();
    let log_path = logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), log = ?log_path, "Mochy Music starting");
    // --- backups: swap in a staged restore before the database and settings open ---
    if gui {
        backup::apply_pending_restore();
    }
    // --- end backups ---


    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("mochy-rt")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("failed to start tokio runtime: {e}");
            std::process::exit(1);
        }
    };

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--smoke") {
        let mut query = "daft punk get lucky".to_string();
        let mut secs = 15u64;
        let mut it = args[i + 1..].iter();
        while let Some(a) = it.next() {
            if a == "--secs" {
                secs = it.next().and_then(|s| s.parse().ok()).unwrap_or(secs);
            } else if !a.starts_with("--") {
                query = a.clone();
            }
        }
        let code = smoke::run(rt.handle().clone(), &query, secs);
        rt.shutdown_timeout(std::time::Duration::from_secs(2));
        std::process::exit(code);
    }

    if let Err(e) = app::run(rt.handle().clone(), instance) {
        tracing::error!("eframe error: {e}");
    }
    tracing::info!("Mochy Music exiting");
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
}
