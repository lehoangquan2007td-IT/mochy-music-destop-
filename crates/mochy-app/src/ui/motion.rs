//! Page motion — port of the Android app's navigation transitions
//! (`MainActivity` NavHost + `NavigationBuilder` + `ContainerTransform`):
//!
//! * a normal page change slides the new page in by 1/8 of the width while it
//!   fades in (Compose `slideInHorizontally { it / 8 } + fadeIn(tween(200))`),
//!   from the right going forward / down the sidebar, from the left going back;
//! * opening an album / playlist / artist grows the page in on the soft
//!   "container open" spring (damping 0.88, stiffness 150, ~0.6 s);
//! * coming back from one, the page underneath comes forward from 92 % scale
//!   and 45 % opacity on the 560 ms "container close" ease
//!   (cubic-bezier 0.4, 0, 0.1, 1);
//! * a tab switch inside a page (Library tabs) is a short 150 ms fade.
//!
//! Only the incoming page moves (the outgoing one is gone the next frame —
//! immediate mode), which reads the same at these durations. Shapes are moved
//! with a visual transform, so input isn't offset; it only matters for the
//! few hundred milliseconds a transition lasts.

use egui::emath::TSTransform;
use egui::{Context, Pos2, Rect, Ui, Vec2, vec2};

/// What a page change looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Slide by 1/8 of the width + fade. `dir` +1 from the right, −1 from the left.
    Slide { dir: f32 },
    /// A cover page opening (album, playlist, artist).
    CoverOpen,
    /// Back to the page a cover was opened from.
    CoverReturn,
    /// Same page, other tab.
    Fade,
}

impl Kind {
    /// Seconds until the transition is over (at speed 1).
    fn duration(self) -> f32 {
        match self {
            Kind::Slide { .. } => 0.42,
            Kind::CoverOpen => 0.75,
            Kind::CoverReturn => 0.56,
            Kind::Fade => 0.15,
        }
    }
}

/// How the incoming page is drawn on this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub offset: Vec2,
    pub scale: f32,
    pub alpha: f32,
}

impl Frame {
    pub const IDENTITY: Frame = Frame { offset: Vec2::ZERO, scale: 1.0, alpha: 1.0 };

    /// The frame of `kind` `t` seconds in, for a page `width` wide.
    pub fn at(kind: Kind, t: f32, width: f32) -> Frame {
        match kind {
            Kind::Slide { dir } => {
                // Compose's default slide spring (stiffness 400, no bounce) + 200 ms fade.
                let slide = critically_damped(t, 20.0);
                // Android cross-fades with the page going out; here only the new page
                // is drawn, so it starts at 30 % instead of from black (no dark flash).
                Frame { offset: vec2(dir * width / 8.0 * (1.0 - slide), 0.0), scale: 1.0, alpha: 0.3 + 0.7 * fast_out_slow_in(t / 0.2) }
            }
            Kind::CoverOpen => {
                let s = spring(t, 150f32.sqrt(), 0.88);
                Frame { offset: Vec2::ZERO, scale: 0.92 + 0.08 * s, alpha: fast_out_slow_in(t / 0.22) }
            }
            Kind::CoverReturn => {
                let e = cubic_bezier(0.4, 0.0, 0.1, 1.0, t / 0.56);
                Frame { offset: Vec2::ZERO, scale: 0.92 + 0.08 * e, alpha: 0.45 + 0.55 * e }
            }
            Kind::Fade => Frame { offset: Vec2::ZERO, scale: 1.0, alpha: fast_out_slow_in(t / 0.15) },
        }
    }
}

/// Follows one place where pages change (the main content, the settings
/// pane…) and plays a transition each time the key changes.
#[derive(Default)]
pub struct Motion {
    key: Option<String>,
    kind: Option<Kind>,
    /// Seconds of the transition played so far (frame-stepped, see [`Motion::frame`]).
    t: f32,
    /// Frames drawn since it started, and the pass last counted.
    frames: u32,
    last_pass: u64,
}

impl Motion {
    /// Call once per frame with what is shown; `kind` is asked only when it
    /// changed. The first key ever seen doesn't animate.
    pub fn track(&mut self, ctx: &Context, key: &str, kind: impl FnOnce() -> Option<Kind>) {
        if self.key.as_deref() == Some(key) {
            return;
        }
        let first = self.key.is_none();
        self.key = Some(key.to_owned());
        self.kind = if first { None } else { kind() };
        self.reset(ctx);
    }

    fn reset(&mut self, ctx: &Context) {
        self.t = 0.0;
        self.frames = 0;
        self.last_pass = ctx.cumulative_pass_nr();
    }

    /// Play `kind` now, the key unchanged (e.g. a tab switch inside a page).
    pub fn restart(&mut self, ctx: &Context, kind: Kind) {
        self.kind = Some(kind);
        self.reset(ctx);
    }

    /// The frame to draw now, `None` once settled (or with motion off).
    /// `speed` is Settings → Animation speed (2 = twice as fast).
    pub fn frame(&mut self, ctx: &Context, width: f32, speed: f32) -> Option<Frame> {
        let kind = self.kind?;
        if !enabled() {
            self.kind = None;
            return None;
        }
        let speed = if speed.is_finite() { speed.clamp(0.25, 4.0) } else { 1.0 };
        // Stepped by frame time, not wall-clock: the new page's first frame is
        // often slow (layout, textures), and a wall-clock animation would skip
        // its start. The clock starts after that frame, and no single step
        // advances more than 1/40 s, so a hitch slows it instead of jumping.
        let pass = ctx.cumulative_pass_nr();
        if pass != self.last_pass {
            self.last_pass = pass;
            if self.frames > 0 {
                self.t += ctx.input(|i| i.stable_dt).clamp(0.0, 1.0 / 40.0) * speed;
            }
            self.frames += 1;
        }
        let t = self.t;
        if t >= kind.duration() {
            self.kind = None;
            return None;
        }
        crate::ui::pace::transition(ctx);
        Some(Frame::at(kind, t, width))
    }
}

/// Motion respects Settings → Motion & glass → Animations.
pub fn enabled() -> bool {
    crate::pages::player_styles::animations()
}

/// Draw `body` moved / scaled / faded by `frame` (pivot = centre of `area`),
/// clipped to `area` so a sliding page never paints over the sidebar.
pub fn apply<R>(ui: &mut Ui, area: Rect, frame: Option<Frame>, body: impl FnOnce(&mut Ui) -> R) -> R {
    let Some(f) = frame.filter(|f| *f != Frame::IDENTITY) else {
        return body(ui);
    };
    let layer = ui.layer_id();
    let start = ui.ctx().graphics(|g| g.get(layer).map_or(egui::layers::ShapeIdx(0), |l| l.next_idx()));
    let r = ui
        .scope(|ui| {
            ui.multiply_opacity(f.alpha.clamp(0.0, 1.0));
            body(ui)
        })
        .inner;
    let pivot = area.center();
    let tf = transform(pivot, f.offset, f.scale);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        list.transform_range(start, end, tf);
        for i in start.0..end.0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| cs.clip_rect = cs.clip_rect.intersect(area));
        }
    });
    r
}

/// Scale by `scale` around `pivot`, then move by `offset`.
fn transform(pivot: Pos2, offset: Vec2, scale: f32) -> TSTransform {
    TSTransform::new(pivot.to_vec2() * (1.0 - scale) + offset, scale)
}

// ---------------------------------------------------------------------------
// Curves (all return 0 at t = 0 and settle at 1)
// ---------------------------------------------------------------------------

/// Critically damped spring step response, natural frequency `w` (rad/s).
pub fn critically_damped(t: f32, w: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    1.0 - (1.0 + w * t) * (-w * t).exp()
}

/// Under-damped spring step response (`zeta` < 1): Compose `spring(damping, stiffness)`
/// with `w = sqrt(stiffness)` for a unit mass.
pub fn spring(t: f32, w: f32, zeta: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if zeta >= 1.0 {
        return critically_damped(t, w);
    }
    let wd = w * (1.0 - zeta * zeta).sqrt();
    let k = zeta / (1.0 - zeta * zeta).sqrt();
    1.0 - (-zeta * w * t).exp() * ((wd * t).cos() + k * (wd * t).sin())
}

/// Material's FastOutSlowIn (cubic-bezier 0.4, 0, 0.2, 1) over `x` in 0..1.
pub fn fast_out_slow_in(x: f32) -> f32 {
    cubic_bezier(0.4, 0.0, 0.2, 1.0, x)
}

/// CSS-style cubic-bezier easing evaluated at progress `x` (clamped to 0..1).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 || x >= 1.0 {
        return x;
    }
    let bez = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // The curve's x is monotonic in s: bisection is exact enough and never diverges.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if bez(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(y1, y2, (lo + hi) * 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_at_zero_and_settle_at_one() {
        for f in [
            |t: f32| critically_damped(t, 20.0),
            |t: f32| spring(t, 150f32.sqrt(), 0.88),
            |t: f32| cubic_bezier(0.4, 0.0, 0.1, 1.0, t / 0.56),
            |t: f32| fast_out_slow_in(t / 0.2),
        ] {
            assert!(f(0.0).abs() < 1e-4);
            assert!((f(2.0) - 1.0).abs() < 0.01, "{}", f(2.0));
        }
    }

    #[test]
    fn bezier_matches_known_points() {
        // Linear control points give the identity.
        for x in [0.1f32, 0.37, 0.5, 0.9] {
            assert!((cubic_bezier(1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, x) - x).abs() < 1e-3);
        }
        // Ease-out curves are ahead of linear in the middle.
        assert!(fast_out_slow_in(0.5) > 0.6);
    }

    #[test]
    fn slide_comes_from_the_side_and_lands() {
        let f0 = Frame::at(Kind::Slide { dir: 1.0 }, 0.0, 800.0);
        assert!((f0.offset.x - 100.0).abs() < 1e-3 && (f0.alpha - 0.3).abs() < 0.01);
        let f1 = Frame::at(Kind::Slide { dir: -1.0 }, Kind::Slide { dir: -1.0 }.duration(), 800.0);
        assert!(f1.offset.x.abs() < 1.0 && f1.alpha > 0.99);
    }

    #[test]
    fn cover_return_starts_receded() {
        let f = Frame::at(Kind::CoverReturn, 0.0, 800.0);
        assert!((f.scale - 0.92).abs() < 1e-4 && (f.alpha - 0.45).abs() < 1e-4);
        let end = Frame::at(Kind::CoverReturn, 0.56, 800.0);
        assert!((end.scale - 1.0).abs() < 1e-3);
    }

    #[test]
    fn transform_scales_around_the_pivot() {
        let tf = transform(Pos2::new(100.0, 100.0), vec2(10.0, 0.0), 0.5);
        let p = tf * Pos2::new(100.0, 100.0);
        assert!((p.x - 110.0).abs() < 1e-4 && (p.y - 100.0).abs() < 1e-4);
    }
}
