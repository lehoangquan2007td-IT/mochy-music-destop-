//! A compiled Liveprog script (port of Android `fx/liveprog.cpp`).
//!
//! Threading contract, the same as on Android:
//! - [`Program::compile`] and dropping a [`Program`] take a process-wide
//!   lock (EEL's compiler touches shared tables) and allocate: do both off
//!   the audio thread.
//! - [`Program::process`] and [`Program::set_values`] only run the script:
//!   no locks, no allocation on Mochy's side. (A script that touches a new
//!   region of EEL memory makes EEL allocate that block once; `@init` runs
//!   at compile time, so buffers sized there are in place before playback.)

use std::cell::Cell;
use std::ffi::CString;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;

use crate::ffi;
use crate::script::{self, is_blank};

const CONSOLE_LIMIT: usize = 16 * 1024;

static START: Once = Once::new();
// compiling and freeing touch the engine's shared tables, so one at a time
static COMPILE_LOCK: Mutex<()> = Mutex::new(());

fn start() {
    START.call_once(|| unsafe { ffi::NSEEL_start() });
}

thread_local! {
    // eel's printf has no idea which script called it, so whoever runs a script says so first
    static SPEAKING: Cell<*const Report> = const { Cell::new(std::ptr::null()) };
}

pub(crate) fn print_to_speaker(text: &str) {
    SPEAKING.with(|s| {
        let p = s.get();
        if !p.is_null() {
            // SAFETY: set only for the duration of a script call by a holder of an Arc<Report>.
            unsafe { (*p).print(text) };
        }
    });
}

struct Speaking;

impl Speaking {
    fn new(report: &Report) -> Self {
        SPEAKING.with(|s| s.set(report as *const Report));
        Speaking
    }
}

impl Drop for Speaking {
    fn drop(&mut self) {
        SPEAKING.with(|s| s.set(std::ptr::null()));
    }
}

/// Why a script stopped on its own while playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// It kept producing NaN / infinity; those samples were muted.
    BadNumbers,
    /// It took more than 60% of real time for a second: paused before the song stutters.
    TooSlow,
}

/// What the console and the editor see of one script, shared by every
/// compiled copy of it.
pub struct Report {
    console: Mutex<String>,
    problem: AtomicU8,
    paused: AtomicBool,
}

impl Default for Report {
    fn default() -> Self {
        Report { console: Mutex::new(String::with_capacity(CONSOLE_LIMIT + 1024)), problem: AtomicU8::new(0), paused: AtomicBool::new(false) }
    }
}

impl Report {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Appends script output. Never waits and never grows the buffer: the
    /// playback thread drops a line rather than block on the UI.
    fn print(&self, text: &str) {
        let Ok(mut console) = self.console.try_lock() else { return };
        if console.len() + text.len() > console.capacity() {
            // keep the newer half, cut on a character boundary
            let mut cut = console.len().saturating_sub(CONSOLE_LIMIT / 2);
            while cut < console.len() && !console.is_char_boundary(cut) {
                cut += 1;
            }
            console.drain(..cut);
        }
        if console.len() + text.len() <= console.capacity() {
            console.push_str(text);
        }
    }

    /// Takes everything printed since the last call.
    pub fn take_console(&self) -> String {
        let Ok(mut console) = self.console.lock() else { return String::new() };
        let out = console.clone();
        console.clear();
        out
    }

    pub fn problem(&self) -> Option<Problem> {
        match self.problem.load(Ordering::Relaxed) {
            1 => Some(Problem::BadNumbers),
            2 => Some(Problem::TooSlow),
            _ => None,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Lets a paused script run again and forgets its problem.
    pub fn resume(&self) {
        self.problem.store(0, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
    }
}

/// Why a script did not build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// There is no `@sample` section (or it is empty).
    MissingSample,
    /// EEL could not allocate a VM.
    NoMemory,
    /// EEL's own message, e.g. `"3: syntax error"`.
    Compile(String),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileError::MissingSample => f.write_str("Missing @sample section"),
            CompileError::NoMemory => f.write_str("Out of memory"),
            CompileError::Compile(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CompileError {}

/// One compiled script with its own EEL VM.
pub struct Program {
    vm: ffi::VmCtx,
    init: ffi::CodeHandle,
    sample: ffi::CodeHandle,
    slider: ffi::CodeHandle,
    block: ffi::CodeHandle,
    spl0: *mut f32,
    spl1: *mut f32,
    srate: *mut f32,
    samplesblock: *mut f32,
    vars: Vec<*mut f32>,
    report: Arc<Report>,
    rate: f64,
    slow_frames: u64,
    bad_samples: u64,
}

// SAFETY: a Program owns its VM and code; EEL VMs can move between threads
// as long as only one runs them at a time (`&mut self` everywhere).
unsafe impl Send for Program {}

impl Program {
    /// Builds `source` with the knob variables `vars` set to `values`, then
    /// runs `@init` and `@slider` once. Allocates and locks: not for the audio thread.
    pub fn compile(source: &str, vars: &[String], values: &[f32], rate: f64, report: Arc<Report>) -> Result<Program, CompileError> {
        start();
        let parts = script::split(source);
        if is_blank(&parts.sample) {
            return Err(CompileError::MissingSample);
        }
        let guard = COMPILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let built = Self::compile_locked(&parts, vars, values, rate, report);
        drop(guard);
        // a half-built program is freed after the lock is let go (its Drop takes the lock itself)
        built.map_err(|(e, partial)| {
            drop(partial);
            e
        })
    }

    fn compile_locked(
        parts: &script::Sections,
        vars: &[String],
        values: &[f32],
        rate: f64,
        report: Arc<Report>,
    ) -> Result<Program, (CompileError, Option<Program>)> {
        // SAFETY: plain C calls on a VM this function owns until it is wrapped below.
        let vm = unsafe { ffi::NSEEL_VM_alloc() };
        if vm.is_null() {
            return Err((CompileError::NoMemory, None));
        }
        let reg = |name: &str| -> *mut f32 {
            let c = CString::new(name).unwrap_or_default();
            unsafe { ffi::NSEEL_VM_regvar(vm, c.as_ptr()) }
        };
        let mut p = Program {
            vm,
            init: std::ptr::null_mut(),
            sample: std::ptr::null_mut(),
            slider: std::ptr::null_mut(),
            block: std::ptr::null_mut(),
            srate: reg("srate"),
            spl0: reg("spl0"),
            spl1: reg("spl1"),
            samplesblock: reg("samplesblock"),
            vars: Vec::with_capacity(vars.len()),
            report,
            rate,
            slow_frames: 0,
            bad_samples: 0,
        };
        let num_ch = reg("num_ch");
        unsafe {
            if !p.srate.is_null() {
                *p.srate = rate as f32;
            }
            if !num_ch.is_null() {
                *num_ch = 2.0;
            }
        }
        for (i, name) in vars.iter().enumerate() {
            let var = if name.is_empty() { std::ptr::null_mut() } else { reg(name) };
            if !var.is_null()
                && let Some(v) = values.get(i)
            {
                unsafe { *var = *v };
            }
            p.vars.push(var);
        }
        let build = |code: &str, line: i32, common: bool| -> Result<ffi::CodeHandle, CompileError> {
            if is_blank(code) {
                return Ok(std::ptr::null_mut());
            }
            let c = CString::new(code.replace('\0', " ")).unwrap_or_default();
            let flags = if common { ffi::COMPILE_COMMONFUNCS } else { 0 };
            let h = unsafe { ffi::NSEEL_code_compile_ex(vm, c.as_ptr(), line, flags) };
            if h.is_null() {
                let msg = unsafe {
                    let e = ffi::NSEEL_code_getcodeerror(vm);
                    if e.is_null() { "?".to_string() } else { std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned() }
                };
                return Err(CompileError::Compile(msg));
            }
            Ok(h)
        };
        // functions written in @init are usable everywhere, as in jamesdsp
        let init = script::with_values(&parts.init, vars, values);
        let built = (|| {
            p.init = build(&init, parts.init_line, true)?;
            p.sample = build(&parts.sample, parts.sample_line, false)?;
            p.slider = build(&parts.slider, parts.slider_line, false)?;
            p.block = build(&parts.block, parts.block_line, false)?;
            Ok::<(), CompileError>(())
        })();
        if let Err(e) = built {
            return Err((e, Some(p)));
        }

        {
            let _speaking = Speaking::new(&p.report);
            unsafe {
                if !p.init.is_null() {
                    ffi::NSEEL_code_execute(p.init);
                }
                // knobs win over whatever @init left behind, then @slider works out what follows from them
                for (var, v) in p.vars.iter().zip(values) {
                    if !var.is_null() {
                        **var = *v;
                    }
                }
                if !p.slider.is_null() {
                    ffi::NSEEL_code_execute(p.slider);
                }
            }
        }
        Ok(p)
    }

    pub fn report(&self) -> &Arc<Report> {
        &self.report
    }

    pub fn has_slider(&self) -> bool {
        !self.slider.is_null()
    }

    /// New knob values; runs `@slider` so the script works out the rest. Real-time safe.
    pub fn set_values(&mut self, values: &[f32]) {
        for (var, v) in self.vars.iter().zip(values) {
            if !var.is_null() {
                unsafe { **var = *v };
            }
        }
        if !self.slider.is_null() {
            let _speaking = Speaking::new(&self.report);
            unsafe { ffi::NSEEL_code_execute(self.slider) };
        }
    }

    /// Runs `@block` once and `@sample` per frame over interleaved stereo, in place.
    /// Non-finite output is muted; a script that can't keep up pauses itself.
    pub fn process(&mut self, buf: &mut [f32]) {
        if self.report.is_paused() {
            return;
        }
        let frames = buf.len() / 2;
        if frames == 0 {
            return;
        }
        let began = Instant::now();
        let _speaking = Speaking::new(&self.report);
        unsafe {
            if !self.block.is_null() {
                if !self.samplesblock.is_null() {
                    *self.samplesblock = frames as f32;
                }
                ffi::NSEEL_code_execute(self.block);
            }
            for frame in buf.chunks_exact_mut(2) {
                *self.spl0 = frame[0];
                *self.spl1 = frame[1];
                ffi::NSEEL_code_execute(self.sample);
                let (l, r) = (*self.spl0, *self.spl1);
                // a script that divides by zero once would otherwise silence everything after it for good
                if l.is_finite() && r.is_finite() {
                    frame[0] = l;
                    frame[1] = r;
                } else {
                    frame[0] = 0.0;
                    frame[1] = 0.0;
                    *self.spl0 = 0.0;
                    *self.spl1 = 0.0;
                    self.bad_samples += 1;
                }
            }
        }
        if self.bad_samples > self.rate as u64 {
            self.report.problem.store(1, Ordering::Relaxed);
            self.bad_samples = 0;
        }
        // more than 60% of the block's own time for a second's worth of blocks means it can't keep up
        let spent = began.elapsed().as_secs_f64();
        let budget = frames as f64 / self.rate;
        self.slow_frames = if spent > budget * 0.6 { self.slow_frames + frames as u64 } else { 0 };
        if self.slow_frames > self.rate as u64 {
            self.report.paused.store(true, Ordering::Relaxed);
            self.report.problem.store(2, Ordering::Relaxed);
            self.slow_frames = 0;
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _guard = COMPILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            for code in [self.init, self.sample, self.slider, self.block] {
                if !code.is_null() {
                    ffi::NSEEL_code_free(code);
                }
            }
            if !self.vm.is_null() {
                ffi::NSEEL_VM_free(self.vm);
            }
        }
    }
}

/// Checks a script without running it on audio, for the editor.
pub fn check(source: &str) -> Result<(), CompileError> {
    Program::compile(source, &[], &[], 48_000.0, Report::new()).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAIN: &str = "dB:-6<-30,15,1>Volume\n@init\ndB = -6;\ngain = 10^(dB/20);\n@slider\ngain = 10^(dB/20);\n@sample\nspl0 *= gain;\nspl1 *= gain;\n";

    #[test]
    fn runs_a_gain_script() {
        let info = script::parse(GAIN);
        let mut p = Program::compile(GAIN, &info.vars(), &[-6.0206], 48_000.0, Report::new()).expect("builds");
        let mut buf = [1.0f32, -1.0, 0.5, 0.25];
        p.process(&mut buf);
        assert!((buf[0] - 0.5).abs() < 1e-3, "{buf:?}");
        assert!((buf[1] + 0.5).abs() < 1e-3);
        p.set_values(&[0.0]);
        let mut buf = [0.3f32, 0.3];
        p.process(&mut buf);
        assert!((buf[0] - 0.3).abs() < 1e-4, "{buf:?}");
    }

    #[test]
    fn reports_compile_errors() {
        assert_eq!(check("@init\nx=1;\n"), Err(CompileError::MissingSample));
        match check("@sample\nspl0 = (;\n") {
            Err(CompileError::Compile(m)) => assert!(!m.is_empty()),
            other => panic!("expected a compile error, got {other:?}"),
        }
        assert_eq!(check("@sample\nspl0 = spl1;\n"), Ok(()));
    }

    #[test]
    fn mutes_bad_numbers_and_keeps_state_and_block() {
        let src = "@init\nn = 0;\n@block\nblocks += 1;\n@sample\nn += 1;\nspl0 = 1/0;\nspl1 = n;\n";
        let mut p = Program::compile(src, &[], &[], 48_000.0, Report::new()).unwrap();
        let mut buf = [0.0f32; 8];
        p.process(&mut buf);
        assert_eq!(buf[0], 0.0);
        // the bad left side mutes the frame, but the script's own counter keeps going
        let mut buf = [0.0f32; 2];
        p.process(&mut buf);
        assert_eq!(buf, [0.0, 0.0]);
    }

    #[test]
    fn printf_reaches_the_console() {
        let src = "@init\nprintf(\"hello %d\\n\", 42);\n@sample\n";
        let report = Report::new();
        let p = Program::compile(&src.replace("@sample\n", "@sample\nspl0=spl0;\n"), &[], &[], 48_000.0, report.clone());
        assert!(p.is_ok(), "{:?}", p.err());
        assert!(report.take_console().contains("hello 42"));
        assert!(report.take_console().is_empty());
    }

    #[test]
    fn sandbox_leaves_out_file_builtins() {
        // fopen is one of the builtins the sandbox removes, so it doesn't compile
        assert!(check("@sample\nh = fopen(\"x.txt\", \"r\");\n").is_err());
    }

    #[test]
    fn memory_and_functions_work() {
        let src = "@init\nfunction twice(x) ( x * 2 );\nbuf = 0; buf[100] = 0.25;\n@sample\nspl0 = twice(buf[100]);\nspl1 = spl0;\n";
        let mut p = Program::compile(src, &[], &[], 44_100.0, Report::new()).unwrap();
        let mut buf = [0.0f32; 2];
        p.process(&mut buf);
        assert!((buf[0] - 0.5).abs() < 1e-6 && (buf[1] - 0.5).abs() < 1e-6, "{buf:?}");
    }
}
