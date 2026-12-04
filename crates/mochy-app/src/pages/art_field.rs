//! A coarse colour map of a cover: the picture cut into a small grid, one
//! representative colour per cell (vivid pixels weigh more than grey ones,
//! YouTube letterbox / pillarbox bars are trimmed off first). Home paints its
//! backdrop and the radio card from it, so a many-coloured thumbnail gives a
//! many-coloured page, each colour where it sits in the picture.

use egui::Color32;

pub const COLS: usize = 6;
pub const ROWS: usize = 4;

/// Linear-ish sRGB (0..1) per cell, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtField {
    pub cells: Vec<[f32; 3]>,
}

impl ArtField {
    /// Build from RGBA8 pixels (`w`×`h`).
    pub fn from_rgba(rgba: &[u8], w: u32, h: u32) -> Option<Self> {
        let (w, h) = (w as usize, h as usize);
        if w == 0 || h == 0 || rgba.len() < w * h * 4 {
            return None;
        }
        let px = |x: usize, y: usize| {
            let i = (y * w + x) * 4;
            [rgba[i] as f32 / 255.0, rgba[i + 1] as f32 / 255.0, rgba[i + 2] as f32 / 255.0]
        };
        let (x0, x1, y0, y1) = content_box(w, h, &px);
        let mut cells = vec![[0.0f32; 3]; COLS * ROWS];
        let mut weights = vec![0.0f32; COLS * ROWS];
        let (cw, ch) = ((x1 - x0) as f32, (y1 - y0) as f32);
        for y in y0..y1 {
            let row = (((y - y0) as f32 / ch * ROWS as f32) as usize).min(ROWS - 1);
            for x in x0..x1 {
                let col = (((x - x0) as f32 / cw * COLS as f32) as usize).min(COLS - 1);
                let c = px(x, y);
                let max = c[0].max(c[1]).max(c[2]);
                let min = c[0].min(c[1]).min(c[2]);
                let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
                // Vivid and not-too-dark pixels decide the cell's colour.
                let wgt = 0.08 + sat * sat * 2.0 * (0.25 + max);
                let k = row * COLS + col;
                for (acc, v) in cells[k].iter_mut().zip(c) {
                    *acc += v * wgt;
                }
                weights[k] += wgt;
            }
        }
        for (c, wgt) in cells.iter_mut().zip(&weights) {
            if *wgt > 0.0 {
                c.iter_mut().for_each(|v| *v /= wgt);
            }
        }
        Some(ArtField { cells: blur(&cells) })
    }

    #[cfg(test)]
    pub fn cell(&self, col: usize, row: usize) -> [f32; 3] {
        self.cells[row.min(ROWS - 1) * COLS + col.min(COLS - 1)]
    }

    /// Smooth (smoothstep-weighted bilinear) colour at `u`,`v` ∈ 0..1 of the
    /// picture, from a per-cell colour table `t` (same layout as `cells`).
    pub fn sample_table(t: &[Color32], u: f32, v: f32) -> Color32 {
        let fx = (u.clamp(0.0, 1.0) * COLS as f32 - 0.5).clamp(0.0, (COLS - 1) as f32);
        let fy = (v.clamp(0.0, 1.0) * ROWS as f32 - 0.5).clamp(0.0, (ROWS - 1) as f32);
        let (cx, cy) = (fx.floor() as usize, fy.floor() as usize);
        let (nx, ny) = ((cx + 1).min(COLS - 1), (cy + 1).min(ROWS - 1));
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (tx, ty) = (s(fx - cx as f32), s(fy - cy as f32));
        let at = |c: usize, r: usize| t[r * COLS + c];
        let top = crate::widgets::lerp_color(at(cx, cy), at(nx, cy), tx);
        let bottom = crate::widgets::lerp_color(at(cx, ny), at(nx, ny), tx);
        crate::widgets::lerp_color(top, bottom, ty)
    }
}

/// Toned-down cell colour for large areas: hue kept, saturation capped,
/// brightness `base + gain × original` (perceptual, so dark corners of the
/// picture stay a little darker).
pub fn tone(c: [f32; 3], base: f32, gain: f32, max_sat: f32) -> Color32 {
    let src = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
    let mut h = egui::ecolor::HsvaGamma::from(src);
    let v0 = h.v;
    h.s = (h.s * 1.1).min(max_sat);
    h.v = (base + gain * v0).clamp(0.0, 1.0);
    h.a = 1.0;
    Color32::from(h)
}

/// The picture without uniform dark bars round it (hqdefault thumbnails are
/// 4:3 with the 16:9 frame letterboxed). Never trims more than 30% a side.
fn content_box(w: usize, h: usize, px: &impl Fn(usize, usize) -> [f32; 3]) -> (usize, usize, usize, usize) {
    let dark = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) < 0.09;
    let row_dark = |y: usize| (0..w).step_by((w / 16).max(1)).all(|x| dark(px(x, y)));
    let col_dark = |x: usize| (0..h).step_by((h / 16).max(1)).all(|y| dark(px(x, y)));
    let (mut y0, mut y1) = (0, h);
    while y0 < h * 3 / 10 && row_dark(y0) {
        y0 += 1;
    }
    while y1 > h * 7 / 10 && row_dark(y1 - 1) {
        y1 -= 1;
    }
    let (mut x0, mut x1) = (0, w);
    while x0 < w * 3 / 10 && col_dark(x0) {
        x0 += 1;
    }
    while x1 > w * 7 / 10 && col_dark(x1 - 1) {
        x1 -= 1;
    }
    // A wholly dark picture: keep it all.
    if y1 <= y0 || x1 <= x0 { (0, w, 0, h) } else { (x0, x1, y0, y1) }
}

/// Soften neighbouring cells into each other a little (centre counts double).
fn blur(cells: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; cells.len()];
    for r in 0..ROWS {
        for c in 0..COLS {
            let mut acc = [0.0f32; 3];
            let mut n = 0.0;
            for dr in -1i32..=1 {
                for dc in -1i32..=1 {
                    let (rr, cc) = (r as i32 + dr, c as i32 + dc);
                    if rr < 0 || cc < 0 || rr >= ROWS as i32 || cc >= COLS as i32 {
                        continue;
                    }
                    let w = if dr == 0 && dc == 0 { 2.0 } else { 0.5 };
                    let v = cells[rr as usize * COLS + cc as usize];
                    for k in 0..3 {
                        acc[k] += v[k] * w;
                    }
                    n += w;
                }
            }
            out[r * COLS + c] = acc.map(|v| v / n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = f(x, y);
                v.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        v
    }

    #[test]
    fn colours_stay_where_they_are_in_the_picture() {
        // Red left half, blue right half.
        let px = image(60, 40, |x, _| if x < 30 { [220, 30, 30] } else { [30, 40, 220] });
        let f = ArtField::from_rgba(&px, 60, 40).unwrap();
        let left = f.cell(0, 1);
        let right = f.cell(COLS - 1, 1);
        assert!(left[0] > left[2] + 0.3, "{left:?}");
        assert!(right[2] > right[0] + 0.3, "{right:?}");
    }

    #[test]
    fn letterbox_bars_are_ignored() {
        // 4:3 frame, black bars top and bottom, green picture in between.
        let px = image(80, 60, |_, y| if !(8..52).contains(&y) { [0, 0, 0] } else { [40, 200, 60] });
        let f = ArtField::from_rgba(&px, 80, 60).unwrap();
        for c in &f.cells {
            assert!(c[1] > 0.6, "dark bar leaked in: {c:?}");
        }
    }

    #[test]
    fn vivid_pixels_win_over_grey() {
        // Mostly grey with a band of orange: the cells lean orange, not grey.
        let px = image(60, 40, |x, _| if x % 3 == 0 { [240, 140, 20] } else { [128, 128, 128] });
        let f = ArtField::from_rgba(&px, 60, 40).unwrap();
        let c = f.cell(2, 2);
        assert!(c[0] - c[2] > 0.25, "{c:?}");
    }

    #[test]
    fn sampling_is_smooth_and_hits_cell_colours() {
        let t: Vec<Color32> = (0..COLS * ROWS).map(|i| if i % COLS < COLS / 2 { Color32::RED } else { Color32::BLUE }).collect();
        let a = ArtField::sample_table(&t, 0.0, 0.5);
        let b = ArtField::sample_table(&t, 1.0, 0.5);
        let mid = ArtField::sample_table(&t, 0.5, 0.5);
        assert_eq!(a, Color32::RED);
        assert_eq!(b, Color32::BLUE);
        assert!(mid.r() > 40 && mid.b() > 40, "{mid:?}");
        assert!(ArtField::from_rgba(&[], 0, 0).is_none());
    }
}
