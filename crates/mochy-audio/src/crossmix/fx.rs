//! Per-lane crossmix renderer (desktop counterpart of
//! `CrossmixTransitionAudioProcessor.kt`): applies a [`FxParams`] snapshot
//! to one side of a hand-over — the deck (spin-back, tape stop, loop roll
//! read from a recording of what just played), filters, bands, the vocal /
//! instrument separator, the bass hand-off, flanger, bit-crush, the gate,
//! echo and reverb sends, the noise riser, width, pan and orbit. Runs on the
//! decode thread in small blocks; parameters are refreshed per block, gain
//! is interpolated per sample and the newer knobs glide sample by sample.
//! Everything is sized in [`LaneFx::new`] / [`LaneFx::enable_deck`]: the
//! per-block path does not allocate (beyond the reverb scratch's first use).

use mochy_core::eq::FilterType;

use super::styles::{Deck, FxParams, OPEN_HZ};
use crate::dsp::{Biquad, Reverb, ReverbParams};

const MAX_ECHO_SECS: f32 = 4.0;
/// How much of what just played the deck keeps (Android `HistorySeconds`).
const HISTORY_SECS: f32 = 8.0;
const DENORMAL: f32 = 1e-20;

#[derive(Clone, Copy, Default)]
struct Stereo {
    l: Biquad,
    r: Biquad,
}

impl Stereo {
    fn set(&mut self, t: FilterType, hz: f32, gain_db: f32, q: f32, sr: f32) {
        let d = Biquad::design(t, hz, gain_db, q, sr);
        for b in [&mut self.l, &mut self.r] {
            b.b0 = d.b0;
            b.b1 = d.b1;
            b.b2 = d.b2;
            b.a1 = d.a1;
            b.a2 = d.a2;
        }
    }
    #[inline]
    fn run(&mut self, l: f32, r: f32) -> (f32, f32) {
        (self.l.process(l as f64) as f32, self.r.process(r as f64) as f32)
    }
    fn reset(&mut self) {
        self.l.reset();
        self.r.reset();
    }
}

/// Topology-preserving state-variable filter (Android `Svf`): stays stable
/// while its cutoff sweeps; gives low, band and high at once.
#[derive(Clone, Copy)]
struct Svf {
    k: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    ic1: f32,
    ic2: f32,
}

impl Default for Svf {
    fn default() -> Self {
        Svf { k: 1.414, a1: 0.0, a2: 0.0, a3: 0.0, ic1: 0.0, ic2: 0.0 }
    }
}

impl Svf {
    fn set(&mut self, hz: f32, q: f32, sr: f32) {
        let fc = hz.clamp(10.0, sr * 0.45);
        let g = (std::f32::consts::PI * fc / sr).tan();
        self.k = 1.0 / q.clamp(0.3, 8.0);
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }
    fn copy_from(&mut self, o: &Svf) {
        self.k = o.k;
        self.a1 = o.a1;
        self.a2 = o.a2;
        self.a3 = o.a3;
    }
    /// `(low, band, high)`.
    #[inline]
    fn tick(&mut self, x: f32) -> (f32, f32, f32) {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1 + DENORMAL;
        self.ic2 = 2.0 * v2 - self.ic2 + DENORMAL;
        (v2, v1, x - self.k * v1 - v2)
    }
    fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }
}

/// The deck: a recording of what just played and where it's being read.
struct DeckState {
    hist_l: Vec<f32>,
    hist_r: Vec<f32>,
    mask: u64,
    write: u64,
    mode: Deck,
    read: f64,
    speed: f64,
    loop_start: f64,
    loop_frames: f64,
    loop_mark: f32,
    fade: f32,
}

impl DeckState {
    fn new(sr: f32) -> Self {
        let frames = ((sr * HISTORY_SECS) as usize).next_power_of_two();
        DeckState {
            hist_l: vec![0.0; frames],
            hist_r: vec![0.0; frames],
            mask: frames as u64 - 1,
            write: 0,
            mode: Deck::Live,
            read: 0.0,
            speed: 1.0,
            loop_start: 0.0,
            loop_frames: 1.0,
            loop_mark: f32::NAN,
            fade: 1.0,
        }
    }

    fn reset(&mut self) {
        self.hist_l.fill(0.0);
        self.hist_r.fill(0.0);
        self.write = 0;
        self.mode = Deck::Live;
        self.loop_mark = f32::NAN;
        self.fade = 1.0;
    }

    /// Decks change on beat boundaries; the read head starts where the music is.
    fn update(&mut self, p: &FxParams, beat: f32, beat_frames: f64) {
        let live = self.write as f64 - 1.0;
        let target = if beat.is_finite() { p.deck } else { Deck::Live };
        match target {
            Deck::Live => {
                if self.mode != Deck::Live {
                    self.mode = Deck::Live;
                    self.fade = 0.0;
                    self.loop_mark = f32::NAN;
                }
            }
            Deck::Loop => {
                let length = (p.deck_amount as f64 * beat_frames).clamp(64.0, self.hist_l.len() as f64 / 2.0);
                if self.mode != Deck::Loop || p.deck_mark != self.loop_mark {
                    // a new loop: from the start of the beat it's marked on, in what's been recorded
                    let back = (beat - p.deck_mark).max(0.0) as f64;
                    self.loop_start = live - back * beat_frames;
                    self.read = live;
                    self.loop_frames = length;
                    if self.mode != Deck::Loop {
                        self.fade = 0.0;
                    }
                    self.mode = Deck::Loop;
                    self.loop_mark = p.deck_mark;
                }
            }
            Deck::SpinBack => {
                if self.mode != Deck::SpinBack {
                    self.read = live;
                    self.mode = Deck::SpinBack;
                    self.fade = 0.0;
                }
                // a hand pulling the record back hard, then letting it coast to a stop
                let t = p.deck_amount as f64;
                self.speed = -(3.2 * (1.0 - t) * (1.0 - t) + 0.02);
            }
            Deck::TapeStop => {
                if self.mode != Deck::TapeStop {
                    self.read = live;
                    self.mode = Deck::TapeStop;
                    self.fade = 0.0;
                }
                let t = p.deck_amount as f64;
                self.speed = (1.0 - t * t.sqrt()).max(0.0);
            }
        }
    }

    /// Four-point Hermite read: clean even when the speed swings through zero.
    #[inline]
    fn read_at(&self, pos: f64) -> (f32, f32) {
        let base = pos.floor();
        let f = (pos - base) as f32;
        let i = base as i64;
        let at = |o: i64, buf: &[f32]| buf[((i + o) as u64 & self.mask) as usize];
        let h = |buf: &[f32]| {
            let (ym1, y0, y1, y2) = (at(-1, buf), at(0, buf), at(1, buf), at(2, buf));
            let c1 = 0.5 * (y1 - ym1);
            let c2 = ym1 - 2.5 * y0 + 2.0 * y1 - 0.5 * y2;
            let c3 = 0.5 * (y2 - ym1) + 1.5 * (y0 - y1);
            ((c3 * f + c2) * f + c1) * f + y0
        };
        (h(&self.hist_l), h(&self.hist_r))
    }

    /// Record the live frame, return what the deck plays now.
    #[inline]
    fn run(&mut self, l: f32, r: f32, sr: f32) -> (f32, f32) {
        let w = (self.write & self.mask) as usize;
        self.hist_l[w] = l;
        self.hist_r[w] = r;
        self.write += 1;
        let (mut ol, mut or) = match self.mode {
            Deck::Live => (l, r),
            Deck::Loop => {
                let lf = self.loop_frames.max(1.0);
                let offset = (self.read - self.loop_start).rem_euclid(lf);
                let (mut a, mut b) = self.read_at(self.loop_start + offset);
                // a 3 ms crossfade over the loop seam
                let seam = 0.003 * sr as f64;
                if offset > lf - seam {
                    let t = ((offset - (lf - seam)) / seam) as f32;
                    let (hl, hr) = self.read_at(self.loop_start + (offset - (lf - seam)));
                    a = a * (1.0 - t) + hl * t;
                    b = b * (1.0 - t) + hr * t;
                }
                self.read += 1.0;
                (a, b)
            }
            Deck::SpinBack | Deck::TapeStop => {
                let out = self.read_at(self.read);
                self.read += self.speed;
                // never read past what has been recorded, nor further back than kept
                let lo = self.write as f64 - self.hist_l.len() as f64 + 8.0;
                self.read = self.read.clamp(lo, self.write as f64 - 1.0);
                out
            }
        };
        if self.fade < 1.0 {
            // switching decks crossfades from the live signal over ~4 ms
            ol = l + (ol - l) * self.fade;
            or = r + (or - r) * self.fade;
            self.fade = (self.fade + 1.0 / (0.004 * sr)).min(1.0);
        }
        (ol, or)
    }
}

pub struct LaneFx {
    sr: f32,
    low_cut: Stereo,
    low_cut_on: bool,
    high_cut: Stereo,
    high_cut_on: bool,
    low_band: Stereo,
    mid_band: Stereo,
    high_band: Stereo,
    bands_on: [bool; 3],
    bass: [Stereo; 2],
    echo: Vec<f32>,
    echo_pos: usize,
    echo_tone: [f32; 2],
    reverb: Reverb,
    reverb_buf: Vec<f32>,
    gain: f32,
    /// Peak of the effect returns in the last block (tails ringing out).
    tail_level: f32,
    // --- deck / separator / gate / flanger / crush / noise / orbit ---
    deck: Option<Box<DeckState>>,
    iso_low: [Svf; 2],
    iso_high: [Svf; 2],
    noise_filter: Svf,
    noise_seed: u32,
    flanger: Vec<f32>,
    flanger_pos: usize,
    flanger_phase: f64,
    crush_hold: [f32; 2],
    crush_counter: f32,
    gate_level: f32,
    started: bool,
    // smoothed (glide toward the block target)
    vocal_cut: f32,
    side_cut: f32,
    flanger_mix: f32,
    crush: f32,
    noise_level: f32,
    pan: f32,
}

impl LaneFx {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        let mut rp = ReverbParams::default();
        rp.enabled = true;
        rp.mix = 1.0;
        rp.dry = 0.0;
        rp.wet = 1.0;
        rp.width = 1.0;
        rp.pre_delay_ms = 10.0;
        rp.low_cut_hz = 200.0;
        rp.damping = 0.5;
        LaneFx {
            sr,
            low_cut: Stereo::default(),
            low_cut_on: false,
            high_cut: Stereo::default(),
            high_cut_on: false,
            low_band: Stereo::default(),
            mid_band: Stereo::default(),
            high_band: Stereo::default(),
            bands_on: [false; 3],
            bass: [Stereo::default(); 2],
            echo: vec![0.0; (sr * MAX_ECHO_SECS) as usize * 2],
            echo_pos: 0,
            echo_tone: [0.0; 2],
            reverb: Reverb::new(sample_rate, rp),
            reverb_buf: Vec::new(),
            gain: 1.0,
            tail_level: 0.0,
            deck: None,
            iso_low: [Svf::default(); 2],
            iso_high: [Svf::default(); 2],
            noise_filter: Svf::default(),
            noise_seed: 0x2545_F491,
            flanger: vec![0.0; ((sr * 0.02) as usize + 4) * 2],
            flanger_pos: 0,
            flanger_phase: 0.0,
            crush_hold: [0.0; 2],
            crush_counter: 0.0,
            gate_level: 1.0,
            started: false,
            vocal_cut: 0.0,
            side_cut: 0.0,
            flanger_mix: 0.0,
            crush: 0.0,
            noise_level: 0.0,
            pan: 0.0,
        }
    }

    /// Keep a recording of what plays so spin-backs, tape stops and loop
    /// rolls can read from it (~8 s, allocated here, off the hot path).
    pub fn enable_deck(&mut self) {
        if self.deck.is_none() {
            self.deck = Some(Box::new(DeckState::new(self.sr)));
        }
    }

    pub fn reset(&mut self) {
        self.low_cut.reset();
        self.high_cut.reset();
        self.low_band.reset();
        self.mid_band.reset();
        self.high_band.reset();
        for b in &mut self.bass {
            b.reset();
        }
        self.echo.fill(0.0);
        self.echo_tone = [0.0; 2];
        self.reverb.reset();
        self.tail_level = 0.0;
        if let Some(d) = &mut self.deck {
            d.reset();
        }
        for f in self.iso_low.iter_mut().chain(self.iso_high.iter_mut()) {
            f.reset();
        }
        self.noise_filter.reset();
        self.flanger.fill(0.0);
        self.flanger_pos = 0;
        self.crush_counter = 0.0;
        self.gate_level = 1.0;
        self.started = false;
    }

    /// Start a ramp at `gain` (no jump on the first block).
    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    pub fn tail_level(&self) -> f32 {
        self.tail_level
    }

    /// Process one interleaved stereo block in place with parameters `p`
    /// (gain ramps from the previous block's to `p.gain × extra_gain`);
    /// `beat_ms` sets the echo time. No transition clock: gate, orbit and
    /// deck stay idle.
    pub fn process(&mut self, buf: &mut [f32], p: &FxParams, extra_gain: f32, beat_ms: f64) {
        self.process_at(buf, p, extra_gain, beat_ms, f32::NAN, 0.0);
    }

    /// [`Self::process`] on the transition clock: `beat` is the transition
    /// beat of the block's first frame, `beat_step` the beats per frame
    /// (gate steps, orbit turns and deck loops follow it).
    pub fn process_at(&mut self, buf: &mut [f32], p: &FxParams, extra_gain: f32, beat_ms: f64, beat: f32, beat_step: f32) {
        let frames = buf.len() / 2;
        if frames == 0 {
            return;
        }
        let sr = self.sr;
        let nyq = sr * 0.45;
        let q = p.resonance.clamp(0.3, 4.0);
        let inv = 1.0 / frames as f32;
        let clocked = beat.is_finite();
        // filters (coefficients per block)
        self.low_cut_on = p.low_cut_hz > 20.0;
        if self.low_cut_on {
            self.low_cut.set(FilterType::HighPass, p.low_cut_hz.min(nyq), 0.0, q, sr);
        }
        self.high_cut_on = p.high_cut_hz < OPEN_HZ.min(nyq);
        if self.high_cut_on {
            self.high_cut.set(FilterType::LowPass, p.high_cut_hz.clamp(30.0, nyq), 0.0, q, sr);
        }
        let db = |g: f32| 20.0 * g.max(0.001).log10();
        self.bands_on = [(p.low_band - 1.0).abs() > 1e-3, (p.mid_band - 1.0).abs() > 1e-3, (p.high_band - 1.0).abs() > 1e-3];
        if self.bands_on[0] {
            self.low_band.set(FilterType::LowShelf, 250.0, db(p.low_band), 0.707, sr);
        }
        if self.bands_on[1] {
            self.mid_band.set(FilterType::Peaking, 1_000.0, db(p.mid_band), 0.7, sr);
        }
        if self.bands_on[2] {
            self.high_band.set(FilterType::HighShelf, 4_000f32.min(nyq), db(p.high_band), 0.707, sr);
        }
        let bass_cut = p.bass_cut.clamp(0.0, 1.0);
        if bass_cut > 0.0 {
            self.bass[0].set(FilterType::HighPass, 200.0, 0.0, 0.54, sr);
            self.bass[1].set(FilterType::HighPass, 200.0, 0.0, 1.31, sr);
        }
        // echo
        let echo_len = self.echo.len() / 2;
        let delay = ((p.echo_beats as f64 * beat_ms / 1000.0 * sr as f64) as usize).clamp(1, echo_len - 1);
        let feedback = p.echo_feedback.clamp(0.0, 0.95);
        let tone_hz = 800.0 + 7_200.0 * p.echo_tone.clamp(0.0, 1.0);
        let tone_a = (-2.0 * std::f32::consts::PI * tone_hz / sr).exp();
        let echo_active = p.echo_send > 0.0 || self.tail_level > 1e-5;
        // reverb
        let reverb_active = p.reverb_send > 0.0 || self.tail_level > 1e-5;
        if reverb_active {
            let mut rp = ReverbParams::default();
            rp.enabled = true;
            rp.mix = 1.0;
            rp.dry = 0.0;
            rp.wet = 1.0;
            rp.width = 1.0;
            rp.pre_delay_ms = 10.0;
            rp.low_cut_hz = 200.0;
            rp.damping = 0.5 * (1.0 - p.reverb_freeze);
            rp.room_size = (p.reverb_size + (1.0 - p.reverb_size) * p.reverb_freeze).clamp(0.0, 0.99);
            self.reverb.set_params(rp);
            self.reverb_buf.resize(frames * 2, 0.0);
        }
        // width / pan (+ orbit circling the listener)
        let width = p.width.clamp(0.0, 2.0);
        let orbit = if p.orbit > 0.0 && clocked {
            let mid = beat + beat_step * frames as f32 * 0.5;
            p.orbit * (2.0 * std::f32::consts::PI * mid / p.orbit_beats.max(0.5)).sin()
        } else {
            0.0
        };
        let pan_t = (p.pan + orbit).clamp(-1.0, 1.0);
        // separator, flanger, crush, noise targets
        let vc_t = p.vocal_center_cut.clamp(0.0, 1.0);
        let sc_t = p.side_cut.clamp(0.0, 1.0);
        let fl_t = p.flanger_mix.clamp(0.0, 1.0);
        let cr_t = p.crush.clamp(0.0, 1.0);
        let nz_t = p.noise_level.max(0.0);
        if !self.started {
            // first block: start the glides where the style is, so nothing sweeps in from defaults
            self.started = true;
            self.vocal_cut = vc_t;
            self.side_cut = sc_t;
            self.flanger_mix = fl_t;
            self.crush = cr_t;
            self.noise_level = nz_t;
            self.pan = pan_t;
        }
        let iso_on = vc_t > 0.001 || sc_t > 0.001 || self.vocal_cut > 0.001 || self.side_cut > 0.001;
        if iso_on {
            self.iso_low[0].set(220.0, 0.6, sr);
            let c = self.iso_low[0];
            self.iso_low[1].copy_from(&c);
            self.iso_high[0].set(2_600.0, 0.6, sr);
            let c = self.iso_high[0];
            self.iso_high[1].copy_from(&c);
        }
        let noise_on = nz_t > 0.0 || self.noise_level > 1e-4;
        if noise_on {
            self.noise_filter.set(p.noise_hz, 1.6, sr);
        }
        let crush_step = 1.0 + cr_t * 15.0;
        let crush_levels = 65_536.0 / (1u32 << ((cr_t * 11.0) as u32).min(11)) as f32;
        let fl_len = self.flanger.len() / 2;
        // gate: open for the first part of each step, with 2 ms edges
        let gate_on = p.gate_depth > 0.001 && clocked;
        let gate_edge = 1.0 / (0.002 * sr);
        let gate_step = p.gate_division * beat_step;
        let mut gate_phase = if gate_on { (beat * p.gate_division).rem_euclid(1.0) } else { 0.0 };
        // the deck
        let beat_frames = (beat_ms * sr as f64 / 1000.0).max(1.0);
        if let Some(d) = &mut self.deck {
            d.update(p, beat, beat_frames);
        }

        let g0 = self.gain;
        let g1 = (p.gain * extra_gain).max(0.0);
        let mut tail = 0f32;
        for i in 0..frames {
            let (mut l, mut r) = (buf[2 * i], buf[2 * i + 1]);
            if let Some(d) = &mut self.deck {
                (l, r) = d.run(l, r, sr);
            }
            self.vocal_cut += (vc_t - self.vocal_cut) * inv * 4.0;
            self.side_cut += (sc_t - self.side_cut) * inv * 4.0;
            self.flanger_mix += (fl_t - self.flanger_mix) * inv * 4.0;
            self.crush += (cr_t - self.crush) * inv * 4.0;
            self.noise_level += (nz_t - self.noise_level) * inv * 4.0;
            self.pan += (pan_t - self.pan) * inv * 4.0;
            if iso_on {
                // three-way split; centre (voice) and sides (instruments) of the mids trimmed apart
                let (low_l, _, _) = self.iso_low[0].tick(l);
                let (low_r, _, _) = self.iso_low[1].tick(r);
                let (_, _, high_l) = self.iso_high[0].tick(l);
                let (_, _, high_r) = self.iso_high[1].tick(r);
                let (mid_l, mid_r) = (l - low_l - high_l, r - low_r - high_r);
                let centre = (mid_l + mid_r) * 0.5 * (1.0 - self.vocal_cut * 0.88);
                let side = (mid_l - mid_r) * 0.5 * (1.0 - self.side_cut * 0.82);
                l = low_l + centre + side + high_l;
                r = low_r + centre - side + high_r;
            }
            if self.low_cut_on {
                (l, r) = self.low_cut.run(l, r);
            }
            if self.high_cut_on {
                (l, r) = self.high_cut.run(l, r);
            }
            if self.bands_on[0] {
                (l, r) = self.low_band.run(l, r);
            }
            if self.bands_on[1] {
                (l, r) = self.mid_band.run(l, r);
            }
            if self.bands_on[2] {
                (l, r) = self.high_band.run(l, r);
            }
            if bass_cut > 0.0 {
                let (hl, hr) = self.bass[0].run(l, r);
                let (hl, hr) = self.bass[1].run(hl, hr);
                l += (hl - l) * bass_cut;
                r += (hr - r) * bass_cut;
            }
            if self.flanger_mix > 0.001 {
                self.flanger_phase += p.flanger_rate_hz as f64 / sr as f64;
                if self.flanger_phase >= 1.0 {
                    self.flanger_phase -= 1.0;
                }
                let dly = (0.0006 + 0.0042 * (0.5 + 0.5 * (2.0 * std::f64::consts::PI * self.flanger_phase).sin())) * sr as f64;
                let read = |pos: f64, ch: usize, buf: &[f32]| {
                    let pos = pos.rem_euclid(fl_len as f64);
                    let i0 = pos as usize % fl_len;
                    let i1 = (i0 + 1) % fl_len;
                    let f = (pos - pos.floor()) as f32;
                    buf[2 * i0 + ch] + (buf[2 * i1 + ch] - buf[2 * i0 + ch]) * f
                };
                let fl = read(self.flanger_pos as f64 - dly, 0, &self.flanger);
                let fr = read(self.flanger_pos as f64 - dly + 0.0007 * sr as f64, 1, &self.flanger);
                self.flanger[2 * self.flanger_pos] = l + fl * 0.55;
                self.flanger[2 * self.flanger_pos + 1] = r + fr * 0.55;
                self.flanger_pos = (self.flanger_pos + 1) % fl_len;
                l += (fl - l) * self.flanger_mix * 0.5;
                r += (fr - r) * self.flanger_mix * 0.5;
            }
            if self.crush > 0.001 {
                self.crush_counter += 1.0;
                if self.crush_counter >= crush_step {
                    self.crush_counter -= crush_step;
                    self.crush_hold = [(l * crush_levels).round() / crush_levels, (r * crush_levels).round() / crush_levels];
                }
                l += (self.crush_hold[0] - l) * self.crush;
                r += (self.crush_hold[1] - r) * self.crush;
            }
            if width != 1.0 {
                let m = 0.5 * (l + r);
                let s = 0.5 * (l - r) * width;
                l = m + s;
                r = m - s;
            }
            // the gate chops the track itself, never its echoes
            let mut gate = 1.0;
            if gate_on {
                gate_phase += gate_step;
                if gate_phase >= 1.0 {
                    gate_phase -= gate_phase.floor();
                }
                let target = if gate_phase < p.gate_duty { 1.0 } else { 1.0 - p.gate_depth };
                self.gate_level += (target - self.gate_level).clamp(-gate_edge, gate_edge);
                gate = self.gate_level;
            }
            let g = g0 + (g1 - g0) * (i + 1) as f32 / frames as f32;
            // balance law: the far side dips, the near side stays whole
            let (pan_l, pan_r) = ((1.0 - self.pan).min(1.0), (1.0 + self.pan).min(1.0));
            let mut noise = 0.0;
            if self.noise_level > 1e-4 {
                self.noise_seed = self.noise_seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let white = (self.noise_seed >> 9) as f32 * (1.0 / 4_194_304.0) - 1.0;
                let (_, band, _) = self.noise_filter.tick(white);
                noise = band * self.noise_filter.k * self.noise_level;
            }
            let (dry_l, dry_r) = ((l * g * gate + noise) * pan_l, (r * g * gate + noise) * pan_r);
            let (mut wl, mut wr) = (0f32, 0f32);
            if echo_active {
                let read = (self.echo_pos + echo_len - delay) % echo_len;
                let (el, er) = (self.echo[2 * read], self.echo[2 * read + 1]);
                // tone filter in the feedback path
                self.echo_tone[0] = el + (self.echo_tone[0] - el) * tone_a;
                self.echo_tone[1] = er + (self.echo_tone[1] - er) * tone_a;
                let (fl, fr) = if p.echo_ping_pong { (self.echo_tone[1], self.echo_tone[0]) } else { (self.echo_tone[0], self.echo_tone[1]) };
                let send = p.echo_send;
                self.echo[2 * self.echo_pos] = l * send + fl * feedback;
                self.echo[2 * self.echo_pos + 1] = r * send + fr * feedback;
                self.echo_pos = (self.echo_pos + 1) % echo_len;
                wl += el;
                wr += er;
            }
            if reverb_active {
                self.reverb_buf[2 * i] = l * p.reverb_send;
                self.reverb_buf[2 * i + 1] = r * p.reverb_send;
            }
            buf[2 * i] = dry_l + wl;
            buf[2 * i + 1] = dry_r + wr;
            tail = tail.max(wl.abs()).max(wr.abs());
        }
        if reverb_active {
            self.reverb.process(&mut self.reverb_buf[..frames * 2]);
            for i in 0..frames * 2 {
                let w = self.reverb_buf[i];
                buf[i] += w;
                tail = tail.max(w.abs());
            }
        }
        self.gain = g1;
        self.tail_level = tail;
    }
}
