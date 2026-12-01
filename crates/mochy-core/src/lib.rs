//! mochy-core — shared models, settings, EQ definitions and errors for the
//! Mochy Music desktop port. Contract crate: all other crates depend on these
//! types; do not rename public items without coordinating.
//!
//! Spec of record: `docs/PORT_SPEC.md` (extracted from the Android sources).

pub mod autoeq;
pub mod eq;
pub mod error;
pub mod ids;
pub mod integrations;
// ---- Audio Lab mixer (Android fx engine) ----
pub mod mixer;
pub mod models;
pub mod player_look;
pub mod settings;
pub mod download_settings;
// --- backups (Settings → Backup & restore) ---
pub mod backup_settings;
// --- end backups ---
// Mix It (custom playlist transitions)
pub mod mixit;
// Audio Lab: 3D Sims (Stage), 8D audio, Liveprog
pub mod lab_extras;
pub mod stage;
// ---- UI agent: custom fonts (Android AppFonts) ----
pub mod fonts;

pub use error::{CoreError, Result};
