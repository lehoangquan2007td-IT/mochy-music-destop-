//! Modules for Mochy desktop — a port of the Android app's modules
//! (`app/src/main/kotlin/com/mochyy/mochymusic/modules/`).
//!
//! A module adds something to the app without an app update: song sources,
//! lyrics and song info from a small web service, Liveprog audio effects,
//! and looks (accent, pure black, cover corners, a font). Modules come from
//! a pasted link (a service, a manifest, or a GitHub project's release zip)
//! or a local `.zip`, and are always described by a `manifest.json`.
//!
//! Nothing a module brings runs as code: services only answer JSON, looks are
//! values, and Liveprog scripts run in the sandboxed EEL2 engine. Modules
//! with Android code (`"code"`), AGSL shaders, custom players/pages and JS
//! scripts are Android-only and are refused or skipped here.
//!
//! This crate has no UI; `mochy-app` draws the Modules page.

pub mod archive;
pub mod builtin;
pub mod github;
pub mod guard;
pub mod install;
pub mod looks;
pub mod manifest;
pub mod matcher;
pub mod playback;
pub mod registry;
pub mod sanitize;
pub mod sources;
pub mod web;

pub use install::{CheckError, Ready};
pub use manifest::{FieldKind, Manifest, Setting};
pub use registry::{Art, Feature, Installed, ModuleScript, Registry, Section, Source, Update};
pub use sources::SongSource;
pub use web::{CatalogTrack, ModuleStream, StreamKind, Target, TrackMetadata, TrackQuery};
