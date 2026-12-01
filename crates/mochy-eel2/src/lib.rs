//! mochy-eel2 — Liveprog for Audio Lab: JamesDSP's EEL2 script engine.
//!
//! `csrc/` is `third_party/jamesdsp_eel2` from Mochy Music for Android
//! (EEL2 by Cockos / Nullsoft, extended by James Fung for libjamesdsp),
//! compiled by `build.rs` with the same sandbox the Android build uses: the
//! builtins that read or write files, list folders, start threads or sleep
//! are left out, so a downloaded script can only work on audio.
//!
//! Licenses: the NS-EEL2 core files are under the zlib-style Cockos /
//! Nullsoft license; libjamesdsp's additions are GPL-2.0 (see
//! `csrc/LICENSE-libjamesdsp-GPL2`, no "version 2 only" restriction) and
//! HPFloat is GPL-2.0-or-later, libsamplerate is BSD-2-Clause, dr_wav /
//! dr_flac / stb_sprintf are public domain (MIT-0 alternative). All are
//! compatible with the desktop app's GPL-3.0-or-later.
//!
//! [`script`] reads a script's knobs and sections (pure Rust);
//! [`Program`] compiles and runs one.

mod ffi;
mod program;
pub mod script;

pub use program::{CompileError, Problem, Program, Report, check};
pub use script::{Knob, ScriptInfo, parse};
