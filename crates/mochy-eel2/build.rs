//! Builds JamesDSP's EEL2 (csrc/, as shipped in Mochy Music for Android
//! at third_party/jamesdsp_eel2) into a static library. Same flags as the
//! Android CMake build: the sandbox define leaves out EEL's file, folder,
//! thread and sleep builtins, and CUSTOM_CMD routes printf to the host.

use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "c") {
            out.push(p);
        }
    }
}

const PTHREAD_SHIM: [&str; 21] = [
    "pthread_cond_broadcast",
    "pthread_cond_destroy",
    "pthread_cond_init",
    "pthread_cond_signal",
    "pthread_cond_timedwait",
    "pthread_cond_wait",
    "pthread_create",
    "pthread_detach",
    "pthread_exit",
    "pthread_join",
    "pthread_mutex_destroy",
    "pthread_mutex_init",
    "pthread_mutex_lock",
    "pthread_mutex_unlock",
    "pthread_rwlock_destroy",
    "pthread_rwlock_init",
    "pthread_rwlock_rdlock",
    "pthread_rwlock_tryrdlock",
    "pthread_rwlock_trywrlock",
    "pthread_rwlock_unlock",
    "pthread_rwlock_wrlock",
];

fn main() {
    let root = Path::new("csrc");
    let mut files = Vec::new();
    collect(root, &mut files);
    files.sort();
    let mut build = cc::Build::new();
    build
        .files(&files)
        .include(root)
        .define("CUSTOM_CMD", None)
        .define("MOCHY_EEL_SANDBOX", None)
        .opt_level(2)
        .warnings(false)
        .flag_if_supported("-std=gnu11")
        .flag_if_supported("-w")
        .flag_if_supported("-Wno-error=implicit-function-declaration")
        .flag_if_supported("-Wno-error=int-conversion")
        .flag_if_supported("-Wno-error=incompatible-pointer-types")
        .flag_if_supported("-Wno-error=implicit-int");
    // On Windows EEL brings its own pthread shim (cpthread.c); MinGW links
    // winpthreads too, so the shim's functions get a private prefix.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        for f in PTHREAD_SHIM {
            build.define(f, Some(format!("mochy_eel_{f}").as_str()));
        }
    }
    build.compile("mochy_eel2");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
