//! Vector icons painted with egui shapes (no icon font dependency).

use egui::{Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Prev,
    Next,
    Shuffle,
    Repeat,
    RepeatOne,
    Heart,
    HeartFilled,
    Volume,
    VolumeMute,
    Lyrics,
    Queue,
    Expand,
    Collapse,
    Back,
    Forward,
    Home,
    Search,
    Library,
    Settings,
    AudioLab,
    Plus,
    More,
    Close,
    Note,
    Folder,
    Trash,
    Radio,
    DragHandle,
    Playlist,
    // ---- library/explore/stats ----
    Compass,
    Chart,
    Grid,
    ListView,
    Bookmark,
    BookmarkFilled,
    // ---- taste (page) ----
    /// "Your taste": a sparkle.
    Taste,
    Sun,
    Moon,
    // ---- settings hub ----
    /// Customisation: a painter's palette.
    Palette,
    /// Integrations: two chain links.
    Link,
    /// Modules: a puzzle piece.
    Puzzle,
    /// About: an "i" in a circle.
    Info,
    /// Storage: a stack of disks.
    Storage,
    // ---- search ----
    /// Search history: a clock with an arrow running back.
    History,
    /// "Put in the field": an arrow to the top-left corner.
    ArrowUpLeft,
    // ---- podcasts ----
    /// Podcasts: a studio microphone.
    Mic,
    /// SoundCloud tab.
    Cloud,
    /// YouTube audio tab: headphones.
    Headphones,
}

/// Map unit coordinates (0..1) into `r`.
fn p(r: Rect, x: f32, y: f32) -> Pos2 {
    pos2(r.left() + x * r.width(), r.top() + y * r.height())
}

pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    // Square, centered.
    let s = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), Vec2::splat(s));
    let w = (s * 0.085).max(1.4);
    let st = Stroke::new(w, color);
    let line = |pts: Vec<Pos2>| painter.add(Shape::line(pts, st));
    let seg = |a: Pos2, b: Pos2| painter.line_segment([a, b], st);
    match icon {
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![p(r, 0.30, 0.18), p(r, 0.84, 0.5), p(r, 0.30, 0.82)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            let cr = s * 0.04;
            painter.rect_filled(Rect::from_min_max(p(r, 0.24, 0.18), p(r, 0.42, 0.82)), cr, color);
            painter.rect_filled(Rect::from_min_max(p(r, 0.58, 0.18), p(r, 0.76, 0.82)), cr, color);
        }
        Icon::Prev | Icon::Next => {
            let flip = icon == Icon::Next;
            let x = |v: f32| if flip { 1.0 - v } else { v };
            painter.rect_filled(Rect::from_two_pos(p(r, x(0.18), 0.22), p(r, x(0.28), 0.78)), s * 0.03, color);
            painter.add(Shape::convex_polygon(
                if flip {
                    vec![p(r, x(0.80), 0.20), p(r, x(0.30), 0.5), p(r, x(0.80), 0.80)]
                } else {
                    vec![p(r, x(0.80), 0.20), p(r, x(0.80), 0.80), p(r, x(0.30), 0.5)]
                },
                color,
                Stroke::NONE,
            ));
        }
        Icon::Shuffle => {
            line(vec![p(r, 0.12, 0.30), p(r, 0.32, 0.30), p(r, 0.62, 0.70), p(r, 0.84, 0.70)]);
            line(vec![p(r, 0.12, 0.70), p(r, 0.32, 0.70), p(r, 0.62, 0.30), p(r, 0.84, 0.30)]);
            line(vec![p(r, 0.74, 0.20), p(r, 0.86, 0.30), p(r, 0.74, 0.40)]);
            line(vec![p(r, 0.74, 0.60), p(r, 0.86, 0.70), p(r, 0.74, 0.80)]);
        }
        Icon::Repeat | Icon::RepeatOne => {
            line(vec![p(r, 0.22, 0.56), p(r, 0.22, 0.32), p(r, 0.80, 0.32)]);
            line(vec![p(r, 0.78, 0.44), p(r, 0.78, 0.68), p(r, 0.20, 0.68)]);
            line(vec![p(r, 0.70, 0.22), p(r, 0.81, 0.32), p(r, 0.70, 0.42)]);
            line(vec![p(r, 0.30, 0.58), p(r, 0.19, 0.68), p(r, 0.30, 0.78)]);
            if icon == Icon::RepeatOne {
                seg(p(r, 0.50, 0.40), p(r, 0.50, 0.60));
                seg(p(r, 0.44, 0.45), p(r, 0.50, 0.40));
            }
        }
        Icon::Heart | Icon::HeartFilled => {
            let pts: Vec<Pos2> = (0..48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    let x = 16.0 * t.sin().powi(3);
                    let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                    p(r, 0.5 + x / 38.0, 0.47 - y / 38.0)
                })
                .collect();
            if icon == Icon::HeartFilled {
                // Non-convex: fill as a triangle fan from an interior point.
                let c = p(r, 0.5, 0.52);
                let mut mesh = egui::Mesh::default();
                mesh.colored_vertex(c, color);
                for q in &pts {
                    mesh.colored_vertex(*q, color);
                }
                let n = pts.len() as u32;
                for i in 0..n {
                    mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
                }
                painter.add(Shape::mesh(mesh));
            }
            painter.add(Shape::closed_line(pts, st));
        }
        Icon::Volume | Icon::VolumeMute => {
            painter.add(Shape::convex_polygon(
                vec![p(r, 0.14, 0.38), p(r, 0.30, 0.38), p(r, 0.50, 0.20), p(r, 0.50, 0.80), p(r, 0.30, 0.62), p(r, 0.14, 0.62)],
                color,
                Stroke::NONE,
            ));
            if icon == Icon::VolumeMute {
                seg(p(r, 0.62, 0.38), p(r, 0.86, 0.62));
                seg(p(r, 0.86, 0.38), p(r, 0.62, 0.62));
            } else {
                for (rad, n) in [(0.16f32, 10), (0.30, 14)] {
                    let c = p(r, 0.50, 0.5);
                    let pts: Vec<Pos2> = (0..=n)
                        .map(|i| {
                            let a = -0.85 + 1.7 * i as f32 / n as f32;
                            c + vec2(a.cos(), a.sin()) * rad * s
                        })
                        .collect();
                    line(pts);
                }
            }
        }
        Icon::Lyrics => {
            // speech bubble with two text lines
            let b = Rect::from_min_max(p(r, 0.14, 0.18), p(r, 0.86, 0.70));
            painter.rect_stroke(b, s * 0.12, st, egui::StrokeKind::Middle);
            line(vec![p(r, 0.30, 0.70), p(r, 0.26, 0.86), p(r, 0.46, 0.70)]);
            seg(p(r, 0.30, 0.38), p(r, 0.70, 0.38));
            seg(p(r, 0.30, 0.52), p(r, 0.58, 0.52));
        }
        Icon::Queue => {
            for (i, y) in [0.26f32, 0.46, 0.66].iter().enumerate() {
                let x1 = if i == 2 { 0.56 } else { 0.84 };
                seg(p(r, 0.16, *y), p(r, x1, *y));
            }
            painter.add(Shape::convex_polygon(
                vec![p(r, 0.66, 0.60), p(r, 0.88, 0.73), p(r, 0.66, 0.86)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Expand => {
            line(vec![p(r, 0.22, 0.62), p(r, 0.5, 0.34), p(r, 0.78, 0.62)]);
        }
        Icon::Collapse => {
            line(vec![p(r, 0.22, 0.38), p(r, 0.5, 0.66), p(r, 0.78, 0.38)]);
        }
        Icon::Back => {
            line(vec![p(r, 0.62, 0.20), p(r, 0.34, 0.5), p(r, 0.62, 0.80)]);
        }
        Icon::Forward => {
            line(vec![p(r, 0.38, 0.20), p(r, 0.66, 0.5), p(r, 0.38, 0.80)]);
        }
        Icon::Home => {
            painter.add(Shape::closed_line(
                vec![
                    p(r, 0.18, 0.46),
                    p(r, 0.5, 0.18),
                    p(r, 0.82, 0.46),
                    p(r, 0.82, 0.84),
                    p(r, 0.18, 0.84),
                ],
                st,
            ));
            seg(p(r, 0.42, 0.84), p(r, 0.42, 0.62));
            seg(p(r, 0.42, 0.62), p(r, 0.58, 0.62));
            seg(p(r, 0.58, 0.62), p(r, 0.58, 0.84));
        }
        Icon::Search => {
            painter.circle_stroke(p(r, 0.43, 0.43), s * 0.24, st);
            seg(p(r, 0.61, 0.61), p(r, 0.84, 0.84));
        }
        Icon::Library => {
            seg(p(r, 0.22, 0.18), p(r, 0.22, 0.84));
            seg(p(r, 0.40, 0.18), p(r, 0.40, 0.84));
            seg(p(r, 0.56, 0.22), p(r, 0.78, 0.82));
        }
        Icon::Settings => {
            let c = p(r, 0.5, 0.5);
            painter.circle_stroke(c, s * 0.20, st);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([c + d * s * 0.27, c + d * s * 0.38], Stroke::new(w * 1.6, color));
            }
            painter.circle_filled(c, s * 0.07, color);
        }
        Icon::AudioLab => {
            for (x, k) in [(0.24f32, 0.36f32), (0.5, 0.64), (0.76, 0.44)] {
                seg(p(r, x, 0.16), p(r, x, 0.84));
                painter.circle_filled(p(r, x, k), s * 0.09, color);
            }
        }
        Icon::Plus => {
            seg(p(r, 0.5, 0.2), p(r, 0.5, 0.8));
            seg(p(r, 0.2, 0.5), p(r, 0.8, 0.5));
        }
        Icon::More => {
            for x in [0.25f32, 0.5, 0.75] {
                painter.circle_filled(p(r, x, 0.5), s * 0.075, color);
            }
        }
        Icon::Close => {
            seg(p(r, 0.25, 0.25), p(r, 0.75, 0.75));
            seg(p(r, 0.75, 0.25), p(r, 0.25, 0.75));
        }
        Icon::Note => {
            painter.circle_filled(p(r, 0.36, 0.72), s * 0.13, color);
            seg(p(r, 0.48, 0.72), p(r, 0.48, 0.18));
            line(vec![p(r, 0.48, 0.18), p(r, 0.74, 0.28), p(r, 0.74, 0.42), p(r, 0.48, 0.34)]);
        }
        Icon::Folder => {
            painter.add(Shape::closed_line(
                vec![
                    p(r, 0.14, 0.26),
                    p(r, 0.40, 0.26),
                    p(r, 0.48, 0.36),
                    p(r, 0.86, 0.36),
                    p(r, 0.86, 0.80),
                    p(r, 0.14, 0.80),
                ],
                st,
            ));
        }
        Icon::Trash => {
            seg(p(r, 0.18, 0.28), p(r, 0.82, 0.28));
            seg(p(r, 0.40, 0.18), p(r, 0.60, 0.18));
            line(vec![p(r, 0.26, 0.28), p(r, 0.32, 0.84), p(r, 0.68, 0.84), p(r, 0.74, 0.28)]);
        }
        Icon::Radio => {
            let c = p(r, 0.5, 0.5);
            painter.circle_filled(c, s * 0.08, color);
            for rad in [0.22f32, 0.36] {
                for side in [0.0f32, std::f32::consts::PI] {
                    let pts: Vec<Pos2> = (0..=10)
                        .map(|i| {
                            let a = side - 0.7 + 1.4 * i as f32 / 10.0;
                            c + vec2(a.cos(), a.sin()) * rad * s
                        })
                        .collect();
                    line(pts);
                }
            }
        }
        Icon::DragHandle => {
            for x in [0.38f32, 0.62] {
                for y in [0.28f32, 0.5, 0.72] {
                    painter.circle_filled(p(r, x, y), s * 0.06, color);
                }
            }
        }
        Icon::Playlist => {
            seg(p(r, 0.14, 0.26), p(r, 0.66, 0.26));
            seg(p(r, 0.14, 0.44), p(r, 0.66, 0.44));
            seg(p(r, 0.14, 0.62), p(r, 0.44, 0.62));
            painter.circle_filled(p(r, 0.64, 0.76), s * 0.1, color);
            seg(p(r, 0.73, 0.76), p(r, 0.73, 0.46));
            seg(p(r, 0.73, 0.46), p(r, 0.86, 0.50));
        }
        // ---- library/explore/stats ----
        Icon::Compass => {
            let c = p(r, 0.5, 0.5);
            painter.circle_stroke(c, s * 0.38, st);
            painter.add(Shape::convex_polygon(vec![p(r, 0.66, 0.34), p(r, 0.56, 0.56), p(r, 0.44, 0.44)], color, Stroke::NONE));
            painter.add(Shape::convex_polygon(vec![p(r, 0.34, 0.66), p(r, 0.44, 0.44), p(r, 0.56, 0.56)], color.gamma_multiply(0.5), Stroke::NONE));
        }
        Icon::Chart => {
            let cr = s * 0.03;
            painter.rect_filled(Rect::from_min_max(p(r, 0.16, 0.50), p(r, 0.32, 0.84)), cr, color);
            painter.rect_filled(Rect::from_min_max(p(r, 0.42, 0.22), p(r, 0.58, 0.84)), cr, color);
            painter.rect_filled(Rect::from_min_max(p(r, 0.68, 0.38), p(r, 0.84, 0.84)), cr, color);
        }
        Icon::Grid => {
            let cr = s * 0.04;
            for (x, y) in [(0.16f32, 0.16f32), (0.54, 0.16), (0.16, 0.54), (0.54, 0.54)] {
                painter.rect_stroke(Rect::from_min_max(p(r, x, y), p(r, x + 0.30, y + 0.30)), cr, st, egui::StrokeKind::Inside);
            }
        }
        Icon::ListView => {
            for y in [0.26f32, 0.5, 0.74] {
                painter.circle_filled(p(r, 0.18, y), s * 0.05, color);
                seg(p(r, 0.32, y), p(r, 0.84, y));
            }
        }
        Icon::Bookmark | Icon::BookmarkFilled => {
            let pts = vec![p(r, 0.26, 0.14), p(r, 0.74, 0.14), p(r, 0.74, 0.86), p(r, 0.5, 0.66), p(r, 0.26, 0.86)];
            if icon == Icon::BookmarkFilled {
                painter.add(Shape::convex_polygon(vec![p(r, 0.26, 0.14), p(r, 0.74, 0.14), p(r, 0.74, 0.86), p(r, 0.5, 0.66)], color, Stroke::NONE));
                painter.add(Shape::convex_polygon(vec![p(r, 0.26, 0.14), p(r, 0.5, 0.66), p(r, 0.26, 0.86)], color, Stroke::NONE));
            }
            painter.add(Shape::closed_line(pts, st));
        }
        // ---- taste (page) ----
        Icon::Taste => {
            // Four-point sparkle with concave sides + a small twinkle.
            let c = p(r, 0.44, 0.56);
            let pts: Vec<Pos2> = (0..32)
                .map(|i| {
                    let t = i as f32 / 32.0 * std::f32::consts::TAU;
                    // Astroid-like curve: tips on the axes, pinched diagonals.
                    let (x, y) = (t.cos().powi(3), t.sin().powi(3));
                    c + vec2(x, y) * s * 0.36
                })
                .collect();
            painter.add(Shape::closed_line(pts, st));
            let t = p(r, 0.80, 0.22);
            seg(t + vec2(0.0, -s * 0.10), t + vec2(0.0, s * 0.10));
            seg(t + vec2(-s * 0.10, 0.0), t + vec2(s * 0.10, 0.0));
        }
        Icon::Sun => {
            let c = p(r, 0.5, 0.5);
            painter.circle_stroke(c, s * 0.17, st);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU;
                let d = vec2(a.cos(), a.sin());
                seg(c + d * s * 0.29, c + d * s * 0.40);
            }
        }
        Icon::Moon => {
            // Crescent: outer arc and an inner arc offset towards the top-right.
            let c = p(r, 0.5, 0.5);
            let ro = s * 0.34;
            let ci = c + vec2(s * 0.16, -s * 0.12);
            let ri = s * 0.29;
            // Intersections of the two circles bound both arcs.
            let d = (ci - c).length();
            let a = (ro * ro - ri * ri + d * d) / (2.0 * d);
            let h = (ro * ro - a * a).max(0.0).sqrt();
            let u = (ci - c) / d;
            let m = c + u * a;
            let n = vec2(-u.y, u.x);
            let (p1, p2) = (m + n * h, m - n * h);
            let ang = |o: Pos2, q: Pos2| (q.y - o.y).atan2(q.x - o.x);
            // Arc on circle (o, rad) from q0 to q1, going the way whose midpoint
            // is far from (`far`) or near to `target`.
            let arc = |o: Pos2, rad: f32, q0: Pos2, q1: Pos2, target: Pos2, far: bool| -> Vec<Pos2> {
                let a0 = ang(o, q0);
                let mut a1 = ang(o, q1);
                if a1 < a0 {
                    a1 += std::f32::consts::TAU;
                }
                let mid = |a0: f32, a1: f32| o + vec2(((a0 + a1) / 2.0).cos(), ((a0 + a1) / 2.0).sin()) * rad;
                let alt = a1 - std::f32::consts::TAU;
                let (d1, d2) = ((mid(a0, a1) - target).length(), (mid(a0, alt) - target).length());
                let end = if (d1 > d2) == far { a1 } else { alt };
                (0..=20).map(|i| o + vec2((a0 + (end - a0) * i as f32 / 20.0).cos(), (a0 + (end - a0) * i as f32 / 20.0).sin()) * rad).collect()
            };
            // Outer arc away from the bite, then the inner arc back inside it.
            let mut pts = arc(c, ro, p1, p2, ci, true);
            pts.extend(arc(ci, ri, p2, p1, c, false).into_iter().skip(1));
            painter.add(Shape::closed_line(pts, st));
        }
        // ---- settings hub ----
        Icon::Palette => {
            // Rounded blob with a thumb notch at the lower right + paint dots.
            let c = p(r, 0.5, 0.5);
            let pts: Vec<Pos2> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0 * std::f32::consts::TAU;
                    // Notch around t ≈ 0.25π (lower right in screen coordinates).
                    let notch = (-(t - 0.85).powi(2) / 0.05).exp() * 0.12;
                    c + vec2(t.cos(), t.sin()) * s * (0.36 - notch)
                })
                .collect();
            painter.add(Shape::line(pts, st));
            for (x, y) in [(0.34f32, 0.36f32), (0.52, 0.28), (0.68, 0.40), (0.32, 0.56)] {
                painter.circle_filled(p(r, x, y), s * 0.055, color);
            }
        }
        Icon::Link => {
            // Two rounded links, crossing diagonally.
            let cr = s * 0.13;
            for (a, b) in [((0.14f32, 0.42f32), (0.56f32, 0.68f32)), ((0.44, 0.32), (0.86, 0.58))] {
                let rect = Rect::from_min_max(p(r, a.0, a.1), p(r, b.0, b.1));
                let shape = egui::epaint::RectShape::stroke(rect, cr, st, egui::StrokeKind::Middle).with_angle_and_pivot(-0.6, rect.center());
                painter.add(shape);
            }
        }
        Icon::Puzzle => {
            // A square piece with a knob on top and on the right.
            let cr = s * 0.04;
            painter.rect_stroke(Rect::from_min_max(p(r, 0.18, 0.30), p(r, 0.70, 0.82)), cr, st, egui::StrokeKind::Middle);
            painter.circle_filled(p(r, 0.44, 0.22), s * 0.10, color);
            painter.circle_filled(p(r, 0.78, 0.56), s * 0.10, color);
        }
        Icon::Info => {
            let c = p(r, 0.5, 0.5);
            painter.circle_stroke(c, s * 0.38, st);
            painter.circle_filled(p(r, 0.5, 0.32), s * 0.055, color);
            seg(p(r, 0.5, 0.45), p(r, 0.5, 0.72));
        }
        Icon::Storage => {
            let cr = s * 0.06;
            for y in [0.18f32, 0.42, 0.66] {
                painter.rect_stroke(Rect::from_min_max(p(r, 0.18, y), p(r, 0.82, y + 0.18)), cr, st, egui::StrokeKind::Middle);
                painter.circle_filled(p(r, 0.70, y + 0.09), s * 0.035, color);
            }
        }
        // ---- search ----
        Icon::History => {
            // A clock face open at the left, where an arrow head points back.
            let c = p(r, 0.53, 0.5);
            let rad = s * 0.34;
            let pts: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let a = (200.0f32 + 300.0 * i as f32 / 28.0).to_radians();
                    c + vec2(a.cos(), a.sin()) * rad
                })
                .collect();
            let tail = pts[0];
            line(pts);
            seg(tail, tail + vec2(-s * 0.02, -s * 0.15));
            seg(tail, tail + vec2(s * 0.14, -s * 0.05));
            seg(c, c + vec2(0.0, -s * 0.18));
            seg(c, c + vec2(s * 0.12, s * 0.08));
        }
        Icon::ArrowUpLeft => {
            let a = p(r, 0.28, 0.28);
            seg(a, p(r, 0.76, 0.76));
            line(vec![p(r, 0.28, 0.62), a, p(r, 0.62, 0.28)]);
        }
        Icon::Mic => {
            // Capsule head, cradle arc, stem and base.
            let head = Rect::from_min_max(p(r, 0.36, 0.10), p(r, 0.64, 0.58));
            painter.rect_stroke(head, egui::CornerRadius::same((head.width() / 2.0) as u8), st, egui::StrokeKind::Middle);
            let c = p(r, 0.5, 0.42);
            let pts: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    c + vec2(a.cos(), a.sin()) * 0.24 * s
                })
                .collect();
            line(pts);
            seg(p(r, 0.5, 0.66), p(r, 0.5, 0.84));
            seg(p(r, 0.34, 0.86), p(r, 0.66, 0.86));
        }
        Icon::Cloud => {
            // Three bumps (small left, big middle, right) over a flat base.
            let arc = |cx: f32, cy: f32, rad: f32, from: f32, to: f32| -> Vec<Pos2> {
                let c = p(r, cx, cy);
                (0..=10)
                    .map(|i| {
                        let a = (from + (to - from) * i as f32 / 10.0).to_radians();
                        c + vec2(a.cos(), a.sin()) * rad * s
                    })
                    .collect()
            };
            let mut pts = arc(0.27, 0.58, 0.15, 90.0, 260.0);
            pts.extend(arc(0.50, 0.47, 0.22, 205.0, 335.0));
            pts.extend(arc(0.72, 0.57, 0.16, 265.0, 450.0));
            pts.push(pts[0]);
            line(pts);
        }
        Icon::Headphones => {
            // Headband arc over two rounded ear cups.
            let c = p(r, 0.5, 0.56);
            let band: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 16.0);
                    c + vec2(a.cos() * 0.34, a.sin() * 0.36) * s
                })
                .collect();
            line(band);
            for x in [0.16, 0.66] {
                let cup = Rect::from_min_max(p(r, x, 0.54), p(r, x + 0.18, 0.86));
                painter.rect_stroke(cup, egui::CornerRadius::same((cup.width() * 0.4) as u8), st, egui::StrokeKind::Middle);
            }
        }
    }
}

/// Round icon button. `active` tints with `accent`.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, active: bool, accent: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if hovered {
            ui.painter().circle_filled(rect.center(), size * 0.5, Color32::from_white_alpha(18));
        }
        let color = if !ui.is_enabled() {
            Color32::from_gray(80)
        } else if active {
            accent
        } else if hovered {
            Color32::WHITE
        } else {
            Color32::from_gray(200)
        };
        paint(ui.painter(), rect.shrink(size * 0.2), icon, color);
    }
    resp
}

/// Filled circular button (main play/pause).
pub fn filled_icon_button(ui: &mut Ui, icon: Icon, size: f32, fill: Color32, fg: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let f = if resp.hovered() { fill.gamma_multiply(0.85) } else { fill };
        let scale = if resp.is_pointer_button_down_on() { 0.94 } else { 1.0 };
        ui.painter().circle_filled(rect.center(), size * 0.5 * scale, f);
        paint(ui.painter(), rect.shrink(size * 0.27), icon, fg);
    }
    resp
}
