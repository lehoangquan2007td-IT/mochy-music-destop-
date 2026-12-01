//! Themes of the floating lyrics: colours, shapes and type for each style.

use egui::{Color32, FontFamily, FontId, Stroke, Vec2, vec2};
use mochy_core::settings::FloatingTheme;

use crate::ui::i18n::tr;
use crate::ui::theme;

/// Typefaces a skin can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    Bold,
    Semibold,
    Medium,
    Regular,
    Serif,
    Mono,
}

impl Font {
    pub fn id(self, ctx: &egui::Context, size: f32) -> FontId {
        match self {
            Font::Bold => theme::bold(ctx, size),
            Font::Semibold => theme::semibold(ctx, size),
            Font::Medium => FontId::new(size, theme::family(ctx, theme::FONT_MEDIUM)),
            Font::Regular => FontId::new(size, theme::family(ctx, theme::FONT_REGULAR)),
            Font::Serif => FontId::new(size, theme::family(ctx, &crate::ui::fonts::option_family(mochy_core::fonts::BUILTIN_SERIF))),
            Font::Mono => FontId::new(size, FontFamily::Monospace),
        }
    }
}

/// Card background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bg {
    None,
    Solid(Color32),
    /// Top → bottom gradient.
    Vertical(Color32, Color32),
}

/// Everything a layout needs to draw one theme.
#[derive(Debug, Clone)]
pub struct Skin {
    pub bg: Bg,
    pub border: Stroke,
    /// A 1 px light line along the inside top edge (macOS, glass).
    pub top_highlight: Option<Color32>,
    /// Corner radius of the large layouts (the bar is a capsule when `capsule_bar`).
    pub radius: f32,
    pub capsule_bar: bool,
    /// (blur, alpha, y offset) of a soft drop shadow.
    pub soft_shadow: Option<(u8, u8, i8)>,
    /// Offset of a hard, solid black shadow (neo brutalism).
    pub hard_shadow: Option<Vec2>,
    /// Glossy highlight over the top half (Y2K, glass).
    pub gloss: bool,
    pub text: Color32,
    /// Unsung words / upcoming lines.
    pub dim: Color32,
    /// Title, artist, times.
    pub meta: Color32,
    pub text_shadow: bool,
    pub glow: Option<Color32>,
    pub line_font: Font,
    pub meta_font: Font,
    /// Meta text in capitals (editorial, minimal).
    pub meta_caps: bool,
    pub button_fill: Color32,
    pub button_hover: Color32,
    pub icon: Color32,
    pub button_square: bool,
    pub button_border: Option<Stroke>,
    /// Main play button (fill, icon), e.g. Spotify green.
    pub play: Option<(Color32, Color32)>,
    pub track: Color32,
    pub progress: Color32,
    /// Artwork corner radius as a fraction of its side.
    pub art_radius: f32,
    pub art_border: Option<Stroke>,
    /// A thin coloured rule beside the text (editorial).
    pub rule: Option<Color32>,
    pub traffic_lights: bool,
    /// Draws a card at all (false = text only).
    pub card: bool,
    /// Light background with dark text.
    pub light: bool,
}

fn a(c: Color32, alpha: f32) -> Color32 {
    let alpha = (c.a() as f32 / 255.0 * alpha).clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (alpha * 255.0) as u8)
}

fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn mix(c: Color32, d: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(ch(c.r(), d.r()), ch(c.g(), d.g()), ch(c.b(), d.b()))
}

impl Skin {
    /// The base everything starts from: the iOS dark card.
    fn base(opacity: f32) -> Skin {
        Skin {
            bg: Bg::Solid(a(rgb(0x141416), opacity)),
            border: Stroke::new(1.0, Color32::from_white_alpha(22)),
            top_highlight: None,
            radius: 28.0,
            capsule_bar: true,
            soft_shadow: Some((20, 90, 6)),
            hard_shadow: None,
            gloss: false,
            text: Color32::WHITE,
            dim: Color32::from_white_alpha(97),
            meta: Color32::from_rgba_unmultiplied(0xEB, 0xEB, 0xF5, 153),
            text_shadow: false,
            glow: None,
            line_font: Font::Bold,
            meta_font: Font::Semibold,
            meta_caps: false,
            button_fill: Color32::from_white_alpha(20),
            button_hover: Color32::from_white_alpha(42),
            icon: Color32::from_white_alpha(235),
            button_square: false,
            button_border: None,
            play: None,
            track: Color32::from_white_alpha(46),
            progress: Color32::WHITE,
            art_radius: 0.225,
            art_border: None,
            rule: None,
            traffic_lights: false,
            card: true,
            light: false,
        }
    }

    /// The skin of `theme`; `opacity` scales the background, `accent` is the
    /// artwork colour (Spotify takes its background from it).
    pub fn of(theme: FloatingTheme, opacity: f32, accent: Color32) -> Skin {
        let o = opacity.clamp(0.15, 1.0);
        let base = Skin::base(o);
        match theme {
            FloatingTheme::Ios => base,
            FloatingTheme::Glass => Skin {
                bg: Bg::Vertical(Color32::from_white_alpha((70.0 * o) as u8), Color32::from_white_alpha((22.0 * o) as u8)),
                border: Stroke::new(1.0, Color32::from_white_alpha(110)),
                top_highlight: Some(Color32::from_white_alpha(150)),
                radius: 26.0,
                soft_shadow: Some((26, 70, 8)),
                gloss: true,
                dim: Color32::from_white_alpha(130),
                meta: Color32::from_white_alpha(200),
                text_shadow: true,
                line_font: Font::Semibold,
                button_fill: Color32::from_white_alpha(40),
                button_hover: Color32::from_white_alpha(80),
                track: Color32::from_white_alpha(70),
                ..base
            },
            FloatingTheme::Minimal => Skin {
                bg: Bg::Solid(a(rgb(0x0C0C0C), o * 0.6)),
                border: Stroke::NONE,
                radius: 14.0,
                capsule_bar: false,
                soft_shadow: None,
                dim: Color32::from_white_alpha(80),
                meta: Color32::from_white_alpha(120),
                line_font: Font::Medium,
                meta_font: Font::Regular,
                meta_caps: true,
                button_fill: Color32::TRANSPARENT,
                button_hover: Color32::from_white_alpha(26),
                track: Color32::from_white_alpha(36),
                art_radius: 0.04,
                ..base
            },
            FloatingTheme::MacOs => Skin {
                bg: Bg::Vertical(a(rgb(0x3A3A3C), o.max(0.6)), a(rgb(0x2A2A2C), o.max(0.6))),
                border: Stroke::new(1.0, Color32::from_black_alpha(160)),
                top_highlight: Some(Color32::from_white_alpha(38)),
                radius: 12.0,
                capsule_bar: false,
                soft_shadow: Some((30, 130, 10)),
                text: rgb(0xF5F5F7),
                dim: Color32::from_rgba_unmultiplied(0xF5, 0xF5, 0xF7, 110),
                line_font: Font::Semibold,
                button_square: true,
                button_fill: Color32::from_white_alpha(18),
                art_radius: 0.08,
                traffic_lights: true,
                ..base
            },
            FloatingTheme::NeoBrutal => Skin {
                bg: Bg::Solid(a(rgb(0xFFE14D), o.max(0.85))),
                border: Stroke::new(3.0, rgb(0x111111)),
                radius: 10.0,
                capsule_bar: false,
                soft_shadow: None,
                hard_shadow: Some(vec2(6.0, 6.0)),
                text: rgb(0x111111),
                dim: Color32::from_rgba_unmultiplied(0x11, 0x11, 0x11, 95),
                meta: Color32::from_rgba_unmultiplied(0x11, 0x11, 0x11, 190),
                meta_caps: true,
                button_fill: Color32::WHITE,
                button_hover: rgb(0xFF8FB1),
                icon: rgb(0x111111),
                button_square: true,
                button_border: Some(Stroke::new(2.0, rgb(0x111111))),
                play: Some((rgb(0xFF5C8A), rgb(0x111111))),
                track: Color32::from_rgba_unmultiplied(0x11, 0x11, 0x11, 40),
                progress: rgb(0x111111),
                art_radius: 0.05,
                art_border: Some(Stroke::new(3.0, rgb(0x111111))),
                light: true,
                ..base
            },
            FloatingTheme::RetroY2k => Skin {
                bg: Bg::Vertical(a(rgb(0xE6C6FF), o.max(0.75)), a(rgb(0x8ECBFF), o.max(0.75))),
                border: Stroke::new(2.0, Color32::WHITE),
                top_highlight: None,
                radius: 30.0,
                soft_shadow: Some((24, 110, 8)),
                gloss: true,
                text: rgb(0x2A1060),
                dim: Color32::from_rgba_unmultiplied(0x2A, 0x10, 0x60, 100),
                meta: rgb(0x5B3BB0),
                glow: Some(Color32::from_rgba_unmultiplied(255, 255, 255, 150)),
                meta_font: Font::Mono,
                button_fill: Color32::from_white_alpha(140),
                button_hover: Color32::WHITE,
                icon: rgb(0x5B3BB0),
                button_border: Some(Stroke::new(1.5, Color32::WHITE)),
                play: Some((rgb(0xFF5FA2), Color32::WHITE)),
                track: Color32::from_white_alpha(150),
                progress: rgb(0xFF5FA2),
                art_radius: 0.3,
                art_border: Some(Stroke::new(2.0, Color32::WHITE)),
                light: true,
                ..base
            },
            FloatingTheme::Spotify => {
                // the lyrics screen: artwork colour behind, sung white, upcoming dark
                let bg = mix(accent, Color32::BLACK, 0.42);
                Skin {
                    bg: Bg::Solid(a(bg, o.max(0.7))),
                    border: Stroke::NONE,
                    radius: 12.0,
                    capsule_bar: false,
                    soft_shadow: Some((22, 110, 6)),
                    dim: Color32::from_black_alpha(150),
                    meta: Color32::from_white_alpha(190),
                    button_fill: Color32::TRANSPARENT,
                    button_hover: Color32::from_white_alpha(30),
                    play: Some((rgb(0x1ED760), Color32::BLACK)),
                    track: Color32::from_white_alpha(70),
                    progress: Color32::WHITE,
                    art_radius: 0.04,
                    ..base
                }
            }
            FloatingTheme::Editorial => Skin {
                bg: Bg::Solid(a(rgb(0xF3EFE6), o.max(0.8))),
                border: Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x1A, 0x1A, 0x1A, 70)),
                radius: 3.0,
                capsule_bar: false,
                soft_shadow: Some((14, 60, 4)),
                text: rgb(0x141414),
                dim: Color32::from_rgba_unmultiplied(0x14, 0x14, 0x14, 80),
                meta: rgb(0xC8102E),
                line_font: Font::Serif,
                meta_font: Font::Mono,
                meta_caps: true,
                button_fill: Color32::TRANSPARENT,
                button_hover: Color32::from_black_alpha(20),
                icon: rgb(0x141414),
                button_square: true,
                track: Color32::from_black_alpha(30),
                progress: rgb(0xC8102E),
                art_radius: 0.0,
                rule: Some(rgb(0xC8102E)),
                light: true,
                ..base
            },
            FloatingTheme::TextOnly => Skin {
                bg: Bg::None,
                border: Stroke::NONE,
                soft_shadow: None,
                text_shadow: true,
                dim: Color32::from_white_alpha(153),
                card: false,
                ..base
            },
        }
    }

    /// Text colours for text over a dimmed artwork backdrop.
    pub fn on_backdrop(mut self) -> Skin {
        self.text = Color32::WHITE;
        self.dim = Color32::from_white_alpha(120);
        self.meta = Color32::from_white_alpha(200);
        self.icon = Color32::WHITE;
        self.glow = None;
        self.text_shadow = true;
        self.track = Color32::from_white_alpha(70);
        if self.light {
            self.progress = Color32::WHITE;
            self.button_fill = Color32::from_white_alpha(30);
            self.button_hover = Color32::from_white_alpha(60);
            self.button_border = None;
        }
        self.light = false;
        self
    }
}

/// Name shown in Settings.
pub fn theme_label(t: FloatingTheme) -> &'static str {
    match t {
        FloatingTheme::Ios => "iOS",
        FloatingTheme::Glass => "Glassmorphism",
        FloatingTheme::Minimal => tr("Minimal"),
        FloatingTheme::MacOs => "macOS",
        FloatingTheme::NeoBrutal => "Neo Brutalism",
        FloatingTheme::RetroY2k => "Retro Y2K",
        FloatingTheme::Spotify => "Spotify",
        FloatingTheme::Editorial => tr("Japanese Editorial"),
        FloatingTheme::TextOnly => tr("Text only"),
    }
}
