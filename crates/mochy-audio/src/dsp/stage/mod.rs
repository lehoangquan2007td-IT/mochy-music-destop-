//! 3D Sims — the spatial "Stage" (port of Android `app/src/main/cpp/stage`,
//! Mochy Music 8.5): the song is pulled apart (voice, punch, left, right,
//! ambience pair, sub), every part is placed around a head in a box with
//! its six first-order wall echoes, an HRTF per direction (MIT KEMAR) on
//! headphones or panning on speakers, air absorption with distance, and
//! the room's late tail. Up to four copies of each part.
//!
//! The desktop chain is stereo, so this is the stereo half of the Android
//! engine (surround input is folded to stereo by the decoder before it
//! gets here). Allocation-free once built; [`StageEngine::new`] allocates
//! (≈3 MB at 48 kHz) and is called off the audio thread.

mod hrtf;
mod splitter;
mod tail;
mod util;

use std::sync::Arc;

use hrtf::HrtfSet;
use splitter::{BAND_AMB_L, BAND_AMB_R, BAND_CENTER, BAND_COUNT, BAND_RIGHT, BAND_VOCAL, Splitter};
use tail::Tail;
use util::{PI, Ring, SPEED_OF_SOUND, dot2, one_pole};

pub use mochy_core::stage::{
    COPIES, KIND_AMBIENCE, KIND_COUNT, KIND_SUB, OBJECT_STRIDE, P_ABSORB, P_DAMP, P_ENABLED, P_LISTENER_X, P_MASTER, P_MODE,
    P_OBJECTS, P_ROOM_AMOUNT, P_ROOM_D, P_ROOM_H, P_ROOM_W, P_YAW, PARAM_COUNT,
};

/// The parameter array (layout of Android `engine.h` / `StageNative.kt`).
pub type StageParams = [f32; PARAM_COUNT];

const BLOCK: usize = 128;
const WALLS: usize = 6;
// a source this far away plays at the song's own level
const REF_DISTANCE: f32 = 2.0;
// bass in a room hardly fades over a few metres, so a sub keeps its level further out
const SUB_REF_DISTANCE: f32 = 3.0;
const HEAD_RADIUS_SECONDS: f32 = 0.00066;
const ECHO_LEVEL: f32 = 0.7;
const SEND_LEVEL: f32 = 0.35;
const TAIL_LEVEL: f32 = 0.55;
const KNEE: f32 = 0.9;
const ONE_SIDE_TRIM: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[derive(Clone, Copy, Default)]
struct Echo {
    delay: [f32; 2],
    gain: [f32; 2],
    coef: [f32; 2],
    state: [f32; 2],
    delay_step: [f32; 2],
    gain_step: [f32; 2],
}

/// One placed copy of a band.
#[derive(Clone, Copy)]
struct Voice {
    dir: Option<usize>,
    old_dir: usize,
    fade: f32,
    gain: [f32; 2],
    gain_step: [f32; 2],
    air: f32,
    air_state: [f32; 2],
    send: f32,
    send_step: f32,
    pos: [f32; 3],
    placed: bool,
    silent: bool,
    echoes: [Echo; WALLS],
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            dir: None,
            old_dir: 0,
            fade: 1.0,
            gain: [0.0; 2],
            gain_step: [0.0; 2],
            air: 1.0,
            air_state: [0.0; 2],
            send: 0.0,
            send_step: 0.0,
            pos: [0.0; 3],
            placed: false,
            silent: true,
            echoes: [Echo { coef: [1.0; 2], ..Echo::default() }; WALLS],
        }
    }
}

/// One part of the song: its past samples, shared by every copy placed in the room.
struct Band {
    line: Ring,
    hist: Vec<f32>,
    hist_pos: usize,
    level: f32,
    peak: f32,
    copies: [Voice; COPIES],
}

#[derive(Clone, Copy, Default)]
struct SubOut {
    pos: [f32; 3],
    placed: bool,
    gain: [f32; 2],
    gain_step: [f32; 2],
    delay: [f32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Steady,
    FadingOut,
    FadingIn,
}

/// The 3D room for one output stream.
pub struct StageEngine {
    fs: u32,
    splitter: Splitter,
    hrtf: Option<Arc<HrtfSet>>,
    tail: Tail,
    bands: Vec<Band>,
    subs: [SubOut; COPIES],
    sub_line: Ring,
    sub_level: f32,
    sub_peak: f32,
    target: StageParams,
    room: [f32; 3],
    listener: [f32; 4],
    master: f32,
    tail_gain: f32,
    last_room: [f32; 5],
    room_placed: bool,
    fresh: bool,
    wet: bool,
    headphones_mode: bool,
    phase: Phase,
    fade_gain: f32,
    fade_step: f32,
    dir_fade_step: f32,
    mix_l: [f32; BLOCK],
    mix_r: [f32; BLOCK],
}

impl StageEngine {
    /// Builds the room for `sample_rate` (allocates; HRTF set shared per rate).
    pub fn new(sample_rate: u32) -> Self {
        let fs = sample_rate.max(8_000);
        let fsf = fs as f32;
        let hrtf = hrtf::hrtf_for(fs);
        let taps = hrtf.as_ref().map_or(0, |h| h.taps);
        let bands = (0..BAND_COUNT)
            .map(|_| Band {
                line: Ring::new((0.35 * fsf) as usize),
                hist: vec![0.0; taps * 2 + 2],
                hist_pos: 0,
                level: 0.0,
                peak: 0.0,
                copies: [Voice::default(); COPIES],
            })
            .collect();
        StageEngine {
            fs,
            splitter: Splitter::new(fs),
            hrtf,
            tail: Tail::new(fsf),
            bands,
            subs: [SubOut::default(); COPIES],
            sub_line: Ring::new((0.01 * fsf) as usize + 64),
            sub_level: 0.0,
            sub_peak: 0.0,
            target: [0.0; PARAM_COUNT],
            room: [4.0, 5.0, 2.7],
            listener: [0.0; 4],
            master: 1.0,
            tail_gain: 0.0,
            last_room: [0.0; 5],
            room_placed: false,
            fresh: true,
            wet: false,
            headphones_mode: true,
            phase: Phase::Steady,
            fade_gain: 1.0,
            fade_step: 1.0 / (0.012 * fsf),
            dir_fade_step: 1.0 / BLOCK as f32,
            mix_l: [0.0; BLOCK],
            mix_r: [0.0; BLOCK],
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.fs
    }

    pub fn set_params(&mut self, params: &StageParams) {
        self.target = *params;
    }

    /// Whether the room wants to be heard (enabled in the parameters).
    pub fn wants(&self) -> bool {
        self.target[P_ENABLED] > 0.5
    }

    /// True while it only passes the song through and could be skipped.
    pub fn is_idle(&self) -> bool {
        !self.wet && self.phase == Phase::Steady && !self.wants()
    }

    /// Stereo interleaved, in place. Returns [`Self::is_idle`] afterwards.
    pub fn process(&mut self, buf: &mut [f32]) -> bool {
        for chunk in buf.chunks_mut(BLOCK * 2) {
            self.block(chunk);
        }
        self.is_idle()
    }

    /// How loud each kind of sound is right now, 0..1, for the room's dots.
    pub fn levels(&self) -> [f32; KIND_COUNT] {
        let mut out = [0.0; KIND_COUNT];
        for (b, o) in out.iter_mut().enumerate().take(BAND_RIGHT + 1) {
            *o = self.bands[b].level.min(1.0);
        }
        out[KIND_AMBIENCE] = self.bands[BAND_AMB_L].level.max(self.bands[BAND_AMB_R].level).min(1.0);
        out[KIND_SUB] = self.sub_level.min(1.0);
        out
    }

    /// The start of a song or a seek: no fade, straight into whatever is wanted.
    pub fn clear(&mut self) {
        self.fresh = true;
        self.wet = false;
        self.phase = Phase::Steady;
        self.fade_gain = 1.0;
        self.reset_wet();
    }

    fn block(&mut self, buf: &mut [f32]) {
        let frames = buf.len() / 2;
        if frames == 0 {
            return;
        }
        let want = self.wants();
        let headphones = self.target[P_MODE] <= 0.5;
        if self.fresh {
            self.fresh = false;
            self.wet = want;
            self.headphones_mode = headphones;
            if self.wet {
                self.reset_wet();
            }
        } else if self.phase == Phase::Steady && (want != self.wet || (self.wet && headphones != self.headphones_mode)) {
            self.phase = Phase::FadingOut;
        }

        if self.wet {
            self.render_wet(buf, frames);
        } else {
            for i in 0..frames {
                self.mix_l[i] = buf[i * 2];
                self.mix_r[i] = buf[i * 2 + 1];
            }
        }

        for i in 0..frames {
            match self.phase {
                Phase::FadingOut => self.fade_gain = (self.fade_gain - self.fade_step).max(0.0),
                Phase::FadingIn => {
                    self.fade_gain = (self.fade_gain + self.fade_step).min(1.0);
                    if self.fade_gain >= 1.0 {
                        self.phase = Phase::Steady;
                    }
                }
                Phase::Steady => {}
            }
            buf[i * 2] = knee(self.mix_l[i] * self.fade_gain);
            buf[i * 2 + 1] = knee(self.mix_r[i] * self.fade_gain);
        }

        // silent for a moment, so the switch itself is never heard as a click
        if self.phase == Phase::FadingOut && self.fade_gain <= 0.0 {
            if want && !self.wet {
                self.reset_wet();
            }
            self.wet = want;
            self.headphones_mode = headphones;
            self.phase = Phase::FadingIn;
        }
    }

    fn render_wet(&mut self, input: &[f32], frames: usize) {
        self.place(frames);
        let headphones = self.headphones_mode && self.hrtf.is_some();
        let set = self.hrtf.clone();
        let taps = set.as_ref().map_or(0, |s| s.taps);
        let mut bands = [0.0f32; BAND_COUNT];

        for i in 0..frames {
            let sub = self.splitter.push(input[i * 2], input[i * 2 + 1], &mut bands);
            let (mut l, mut r, mut send) = (0.0f32, 0.0f32, 0.0f32);

            for (b, band) in self.bands.iter_mut().enumerate() {
                let x = bands[b];
                band.line.push(x);
                let hist_at = band.hist_pos + 1;
                if headphones {
                    band.hist[band.hist_pos] = x;
                    band.hist[band.hist_pos + taps] = x;
                    band.hist_pos = if band.hist_pos + 1 == taps { 0 } else { band.hist_pos + 1 };
                }
                band.peak = band.peak.max(x.abs());

                for v in band.copies.iter_mut() {
                    if v.silent {
                        continue;
                    }
                    let (mut yl, mut yr) = (x, x);
                    if headphones && let (Some(set), Some(dir)) = (set.as_deref(), v.dir) {
                        let history = &band.hist[hist_at..hist_at + taps];
                        (yl, yr) = dot2(set.left_of(dir), set.right_of(dir), history);
                        if v.fade < 1.0 {
                            let (ol, or) = dot2(set.left_of(v.old_dir), set.right_of(v.old_dir), history);
                            yl = ol + (yl - ol) * v.fade;
                            yr = or + (yr - or) * v.fade;
                            v.fade = (v.fade + self.dir_fade_step).min(1.0);
                        }
                    }
                    v.gain[0] += v.gain_step[0];
                    v.gain[1] += v.gain_step[1];
                    v.air_state[0] += (yl * v.gain[0] - v.air_state[0]) * v.air;
                    v.air_state[1] += (yr * v.gain[1] - v.air_state[1]) * v.air;
                    l += v.air_state[0];
                    r += v.air_state[1];

                    for e in v.echoes.iter_mut() {
                        for ear in 0..2 {
                            let s = band.line.read(e.delay[ear]) * e.gain[ear];
                            e.state[ear] += (s - e.state[ear]) * e.coef[ear];
                            e.delay[ear] += e.delay_step[ear];
                            e.gain[ear] += e.gain_step[ear];
                        }
                        l += e.state[0];
                        r += e.state[1];
                    }
                    v.send += v.send_step;
                    send += x * v.send;
                }
            }

            self.sub_line.push(sub);
            self.sub_peak = self.sub_peak.max(sub.abs());
            for s in self.subs.iter_mut() {
                if !s.placed {
                    continue;
                }
                s.gain[0] += s.gain_step[0];
                s.gain[1] += s.gain_step[1];
                l += self.sub_line.read(s.delay[0]) * s.gain[0];
                r += self.sub_line.read(s.delay[1]) * s.gain[1];
            }

            let (tl, tr) = self.tail.run(send);
            self.mix_l[i] = (l + tl * self.tail_gain) * self.master;
            self.mix_r[i] = (r + tr * self.tail_gain) * self.master;
        }
    }

    fn to_head(&self, world: &[f32; 3]) -> ([f32; 3], f32) {
        to_head(&self.listener, world)
    }

    fn place(&mut self, frames: usize) {
        let p = self.target;
        let fsf = self.fs as f32;
        let k = 1.0 - (-(frames as f32) / (0.06 * fsf)).exp();
        let room_target = [p[P_ROOM_W].max(1.0), p[P_ROOM_D].max(1.0), p[P_ROOM_H].max(1.0)];
        let listener_target = [p[P_LISTENER_X], p[P_LISTENER_X + 1], p[P_LISTENER_X + 2], p[P_YAW]];
        if !self.room_placed {
            self.room = room_target;
            self.listener = listener_target;
            self.master = p[P_MASTER];
            self.room_placed = true;
        }
        for i in 0..3 {
            self.room[i] += (room_target[i] - self.room[i]) * k;
            self.listener[i] += (listener_target[i] - self.listener[i]) * k;
        }
        // the shortest way round, so turning from 170 to -170 degrees doesn't spin the long way
        let turn = ieee_remainder(listener_target[3] - self.listener[3], 360.0);
        self.listener[3] += turn * k;
        self.master += (p[P_MASTER] - self.master) * k;
        self.tail_gain += (p[P_ROOM_AMOUNT] * TAIL_LEVEL - self.tail_gain) * k;

        let room_now = [self.room[0], self.room[1], self.room[2], p[P_ABSORB], p[P_DAMP]];
        if room_now.iter().zip(&self.last_room).any(|(a, b)| (a - b).abs() > 0.01) {
            self.tail.set_room(room_now[0], room_now[1], room_now[2], room_now[3], room_now[4]);
            self.last_room = room_now;
        }
        self.tail.step(frames);

        let headphones = self.headphones_mode && self.hrtf.is_some();
        for b in 0..BAND_COUNT {
            let kind = if b <= BAND_RIGHT { b } else { KIND_AMBIENCE };
            // a part that came from one channel (a side or half the ambience) now reaches both ears
            let one_side = b != BAND_VOCAL && b != BAND_CENTER;
            for c in 0..COPIES {
                let at = P_OBJECTS + (kind * COPIES + c) * OBJECT_STRIDE;
                let o = [p[at], p[at + 1], p[at + 2], p[at + 3], p[at + 4]];
                let mut target = [o[0], o[1], o[2]];
                if b == BAND_AMB_L || b == BAND_AMB_R {
                    // the ambience is a pair, spread sideways from its dot by its width
                    let spread = o[4] * (self.room[0] * 0.35).min(3.0) * if b == BAND_AMB_L { -1.0 } else { 1.0 };
                    target[0] = (o[0] + spread).clamp(-self.room[0] / 2.0, self.room[0] / 2.0);
                }
                self.place_voice(b, c, one_side, target, o[3], frames, headphones);
            }
        }
        for c in 0..COPIES {
            let at = P_OBJECTS + (KIND_SUB * COPIES + c) * OBJECT_STRIDE;
            self.place_sub(c, [p[at], p[at + 1], p[at + 2]], p[at + 3], frames, headphones);
        }
        for band in self.bands.iter_mut() {
            band.level = band.peak.max(band.level * 0.93);
            band.peak = 0.0;
        }
        self.sub_level = self.sub_peak.max(self.sub_level * 0.93);
        self.sub_peak = 0.0;
    }

    #[allow(clippy::too_many_arguments)]
    fn place_voice(&mut self, b: usize, c: usize, one_side: bool, target: [f32; 3], user_gain: f32, frames: usize, headphones: bool) {
        let fsf = self.fs as f32;
        let mut v = self.bands[b].copies[c];
        // a copy that isn't in the room costs nothing
        if user_gain <= 0.0 && !v.placed {
            v.silent = true;
            self.bands[b].copies[c] = v;
            return;
        }
        let fresh = !v.placed;
        let k = 1.0 - (-(frames as f32) / (0.06 * fsf)).exp();
        for i in 0..3 {
            v.pos[i] = if fresh { target[i] } else { v.pos[i] + (target[i] - v.pos[i]) * k };
        }
        let (head, distance) = self.to_head(&v.pos);
        let near = (REF_DISTANCE / distance).clamp(0.06, 2.5);
        let inv = 1.0 / frames as f32;

        let direct = if headphones && let Some(set) = self.hrtf.as_deref() {
            // without the trim a part from one channel doubles up in both ears and the mix turns boxy
            let ears = if one_side { ONE_SIDE_TRIM } else { 1.0 };
            let dir = set.nearest(head[0], head[1], head[2]);
            match v.dir {
                Some(cur) if !fresh => {
                    if dir != cur && v.fade >= 1.0 {
                        // a new direction crossfades in over one block; a further move waits for the next
                        v.old_dir = cur;
                        v.dir = Some(dir);
                        v.fade = 0.0;
                    }
                }
                _ => {
                    v.dir = Some(dir);
                    v.fade = 1.0;
                }
            }
            [user_gain * near * ears; 2]
        } else {
            let (gl, gr) = pan_gains(head[0]);
            let behind = if head[2] < 0.0 { 1.0 + 0.3 * head[2] } else { 1.0 };
            [gl * user_gain * near * behind, gr * user_gain * near * behind]
        };
        // air only dulls what's further than the reference distance, so the default layout keeps the top end
        v.air = one_pole(fsf, 22_000.0 / (1.0 + (distance - REF_DISTANCE).max(0.0) / 10.0));

        let p = &self.target;
        let (absorb, damp, amount) = (p[P_ABSORB], p[P_DAMP], p[P_ROOM_AMOUNT]);
        let reflect = (1.0 - absorb).max(0.0).sqrt();
        let wall_cut = 16_000.0 - 12_500.0 * damp;
        let max_delay = (self.bands[b].line.size() - 8) as f32;
        let [w, d, h] = self.room;
        for wall in 0..WALLS {
            // the source mirrored in one wall: its echo arrives from there, as far away as the mirror image
            let mut image = v.pos;
            match wall {
                0 => image[0] = w - image[0],
                1 => image[0] = -w - image[0],
                2 => image[1] = -image[1],
                3 => image[1] = 2.0 * h - image[1],
                4 => image[2] = d - image[2],
                _ => image[2] = -d - image[2],
            }
            let (dir, far) = self.to_head(&image);
            let delay = ((far - distance) / SPEED_OF_SOUND * fsf).clamp(0.0, max_delay);
            let gain = reflect * (REF_DISTANCE / far).min(1.5) * user_gain * amount * ECHO_LEVEL;
            let mut delays = [delay; 2];
            let mut gains = [gain; 2];
            let mut cuts = [wall_cut; 2];
            if headphones {
                // the far ear hears it a little later, quieter and duller, the way a head shades it
                let side = dir[0].abs();
                let far_ear = if dir[0] >= 0.0 { 0 } else { 1 };
                delays[far_ear] = (delay + HEAD_RADIUS_SECONDS * fsf * side).min(max_delay);
                gains[far_ear] *= 1.0 - 0.45 * side;
                cuts[far_ear] *= 1.0 - 0.6 * side;
            } else {
                let (gl, gr) = pan_gains(dir[0]);
                gains = [gl * gain, gr * gain];
            }
            let e = &mut v.echoes[wall];
            for ear in 0..2 {
                e.coef[ear] = one_pole(fsf, cuts[ear]);
                // a copy coming in starts from nothing and rises over the block, so adding one never clicks
                if fresh {
                    e.delay[ear] = delays[ear];
                    e.gain[ear] = 0.0;
                }
                e.delay_step[ear] = (delays[ear] - e.delay[ear]) * inv;
                e.gain_step[ear] = (gains[ear] - e.gain[ear]) * inv;
            }
        }

        let send = user_gain * near * amount * SEND_LEVEL;
        if fresh {
            v.gain = [0.0; 2];
            v.send = 0.0;
            for e in v.echoes.iter_mut() {
                e.state = [0.0; 2];
            }
            v.air_state = [0.0; 2];
        }
        v.gain_step = [(direct[0] - v.gain[0]) * inv, (direct[1] - v.gain[1]) * inv];
        v.send_step = (send - v.send) * inv;
        v.placed = true;
        // muted or removed and already faded down: skipped, and placed afresh when it comes back
        v.silent = user_gain <= 0.0 && v.gain[0] <= 1e-5 && v.gain[1] <= 1e-5;
        if v.silent {
            v.placed = false;
        }
        self.bands[b].copies[c] = v;
    }

    fn place_sub(&mut self, c: usize, target: [f32; 3], user_gain: f32, frames: usize, headphones: bool) {
        let fsf = self.fs as f32;
        let inv = 1.0 / frames as f32;
        let mut s = self.subs[c];
        if user_gain <= 0.0 && !s.placed {
            return;
        }
        let k = 1.0 - (-(frames as f32) / (0.06 * fsf)).exp();
        let fresh = !s.placed;
        for i in 0..3 {
            s.pos[i] = if fresh { target[i] } else { s.pos[i] + (target[i] - s.pos[i]) * k };
        }
        let (head, distance) = self.to_head(&s.pos);
        let near = (SUB_REF_DISTANCE / distance).clamp(0.1, 2.0);
        let gains = if headphones {
            // bass bends round the head, so only the arrival time and a touch of level give it a side
            let side = head[0].abs();
            let far_ear = if head[0] >= 0.0 { 0 } else { 1 };
            let mut g = [user_gain * near; 2];
            g[far_ear] *= 1.0 - 0.25 * side;
            s.delay[far_ear] = HEAD_RADIUS_SECONDS * fsf * side;
            s.delay[1 - far_ear] = 0.0;
            g
        } else {
            let (gl, gr) = pan_gains(head[0] * 0.6);
            s.delay = [0.0; 2];
            [gl * user_gain * near, gr * user_gain * near]
        };
        if fresh {
            s.gain = [0.0; 2];
        }
        s.gain_step = [(gains[0] - s.gain[0]) * inv, (gains[1] - s.gain[1]) * inv];
        s.placed = true;
        // a removed sub fades out over this block, then stops being worked on
        if user_gain <= 0.0 && s.gain[0] <= 1e-5 && s.gain[1] <= 1e-5 {
            s.placed = false;
        }
        self.subs[c] = s;
    }

    fn reset_wet(&mut self) {
        self.splitter.clear();
        for band in self.bands.iter_mut() {
            band.line.clear();
            band.hist.fill(0.0);
            band.hist_pos = 0;
            for v in band.copies.iter_mut() {
                v.dir = None;
                v.fade = 1.0;
                v.placed = false;
                v.silent = true;
                v.gain = [0.0; 2];
                v.air_state = [0.0; 2];
                for e in v.echoes.iter_mut() {
                    e.state = [0.0; 2];
                }
            }
        }
        for s in self.subs.iter_mut() {
            s.placed = false;
        }
        self.sub_line.clear();
        self.tail.clear();
        self.room_placed = false;
    }
}

fn to_head(listener: &[f32; 4], world: &[f32; 3]) -> ([f32; 3], f32) {
    let (vx, vy, vz) = (world[0] - listener[0], world[1] - listener[1], world[2] - listener[2]);
    let yaw = listener[3] * PI / 180.0;
    let (s, c) = yaw.sin_cos();
    let hx = vx * c - vz * s;
    let hz = vx * s + vz * c;
    let distance = (hx * hx + vy * vy + hz * hz).sqrt().max(0.2);
    ([hx / distance, vy / distance, hz / distance], distance)
}

/// Gains for a plain stereo pair: centre plays full on both sides, 30 degrees off is already all one side.
fn pan_gains(lateral: f32) -> (f32, f32) {
    let pan = (2.0 * lateral).clamp(-1.0, 1.0);
    ((1.0 - pan).min(1.0), (1.0 + pan).min(1.0))
}

/// C's `remainder()`: x − n·y with n the nearest integer to x / y.
fn ieee_remainder(x: f32, y: f32) -> f32 {
    x - (x / y).round_ties_even() * y
}

#[inline]
fn knee(sample: f32) -> f32 {
    let a = sample.abs();
    if a > KNEE {
        let shaped = KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh();
        shaped.copysign(sample)
    } else {
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochy_core::stage::StageSettings;

    fn params(enabled: bool, speaker: bool) -> StageParams {
        let s = StageSettings { enabled, ..StageSettings::default() };
        s.to_params(speaker)
    }

    fn tone(fs: u32, frames: usize, freq: f32, pan: f32) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let x = 0.3 * (2.0 * PI * freq * i as f32 / fs as f32).sin();
            v.push(x * (1.0 - pan).min(1.0));
            v.push(x * (1.0 + pan).min(1.0));
        }
        v
    }

    fn rms(buf: &[f32], ch: usize) -> f32 {
        let n = buf.len() / 2;
        (buf.chunks_exact(2).map(|f| f[ch] * f[ch]).sum::<f32>() / n as f32).sqrt()
    }

    #[test]
    fn off_passes_the_song_through() {
        let fs = 48_000;
        let mut e = StageEngine::new(fs);
        e.set_params(&params(false, false));
        let input = tone(fs, 4_800, 440.0, 0.0);
        let mut buf = input.clone();
        assert!(e.process(&mut buf));
        assert_eq!(buf, input);
    }

    #[test]
    fn on_places_the_song_and_stays_finite() {
        for &fs in &[44_100u32, 48_000, 96_000] {
            let mut e = StageEngine::new(fs);
            e.set_params(&params(true, false));
            let mut buf = tone(fs, fs as usize, 440.0, 0.0);
            assert!(!e.process(&mut buf));
            assert!(buf.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            let tail = &buf[buf.len() / 2..];
            assert!(rms(tail, 0) > 0.02 && rms(tail, 1) > 0.02, "{fs}: {} {}", rms(tail, 0), rms(tail, 1));
            let lv = e.levels();
            assert!(lv.iter().all(|l| (0.0..=1.0).contains(l)));
            assert!(lv[mochy_core::stage::KIND_VOCAL] + lv[mochy_core::stage::KIND_CENTER] > 0.05);
        }
    }

    #[test]
    fn a_vocal_moved_right_is_louder_on_the_right() {
        let fs = 48_000;
        let mut s = StageSettings { enabled: true, room_amount: 0.0, ..StageSettings::default() };
        for o in s.objects.iter_mut() {
            if o.source == mochy_core::stage::StageSource::Vocal {
                o.x = 0.9;
                o.z = 0.0;
            } else {
                o.muted = true;
            }
        }
        s.listener = mochy_core::stage::StageListener { x: 0.0, y: 0.4, z: 0.0, yaw: 0.0 };
        for speaker in [false, true] {
            let mut e = StageEngine::new(fs);
            e.set_params(&s.to_params(speaker));
            let mut buf = tone(fs, fs as usize, 1_000.0, 0.0);
            e.process(&mut buf);
            let tail = &buf[buf.len() / 2..];
            assert!(rms(tail, 1) > rms(tail, 0) * 1.5, "speaker={speaker}: L {} R {}", rms(tail, 0), rms(tail, 1));
        }
    }

    #[test]
    fn switching_off_fades_back_to_the_dry_song() {
        let fs = 48_000;
        let mut e = StageEngine::new(fs);
        e.set_params(&params(true, false));
        let mut buf = tone(fs, 9_600, 440.0, 0.0);
        e.process(&mut buf);
        e.set_params(&params(false, false));
        let mut buf = tone(fs, 9_600, 440.0, 0.0);
        let input = buf.clone();
        let idle = e.process(&mut buf);
        assert!(idle);
        // after the 24 ms fade out/in the output is the song again
        let end = buf.len();
        for i in (end - 200)..end {
            assert!((buf[i] - input[i]).abs() < 1e-6);
        }
        // no jumps bigger than the music itself during the switch
        let max_step = buf.windows(4).map(|w| (w[2] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 0.2, "{max_step}");
    }

    #[test]
    fn remainder_takes_the_short_way() {
        assert_eq!(ieee_remainder(340.0, 360.0), -20.0);
        assert_eq!(ieee_remainder(-200.0, 360.0), 160.0);
        assert!((knee(2.0) - 1.0).abs() < 1e-3 && knee(-0.5) == -0.5);
    }
}
