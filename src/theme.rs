//! Twenty colour themes, applied to egui's visuals.

use egui::{Color32, CornerRadius, Stroke, Visuals};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    Midnight,
    Daylight,
    Nord,
    Dracula,
    Sunset,
    Mint,
    SolarizedDark,
    SolarizedLight,
    GruvboxDark,
    GruvboxLight,
    TokyoNight,
    CatppuccinMocha,
    CatppuccinLatte,
    RosePine,
    Everforest,
    OneDark,
    Monokai,
    AyuDark,
    Synthwave,
    Paper,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 20] = [
        ThemeKind::Midnight,
        ThemeKind::Daylight,
        ThemeKind::Nord,
        ThemeKind::Dracula,
        ThemeKind::Sunset,
        ThemeKind::Mint,
        ThemeKind::SolarizedDark,
        ThemeKind::SolarizedLight,
        ThemeKind::GruvboxDark,
        ThemeKind::GruvboxLight,
        ThemeKind::TokyoNight,
        ThemeKind::CatppuccinMocha,
        ThemeKind::CatppuccinLatte,
        ThemeKind::RosePine,
        ThemeKind::Everforest,
        ThemeKind::OneDark,
        ThemeKind::Monokai,
        ThemeKind::AyuDark,
        ThemeKind::Synthwave,
        ThemeKind::Paper,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ThemeKind::Midnight => "Midnight",
            ThemeKind::Daylight => "Daylight",
            ThemeKind::Nord => "Nord",
            ThemeKind::Dracula => "Dracula",
            ThemeKind::Sunset => "Sunset",
            ThemeKind::Mint => "Mint",
            ThemeKind::SolarizedDark => "Solarized Dark",
            ThemeKind::SolarizedLight => "Solarized Light",
            ThemeKind::GruvboxDark => "Gruvbox Dark",
            ThemeKind::GruvboxLight => "Gruvbox Light",
            ThemeKind::TokyoNight => "Tokyo Night",
            ThemeKind::CatppuccinMocha => "Catppuccin Mocha",
            ThemeKind::CatppuccinLatte => "Catppuccin Latte",
            ThemeKind::RosePine => "Rose Pine",
            ThemeKind::Everforest => "Everforest",
            ThemeKind::OneDark => "One Dark",
            ThemeKind::Monokai => "Monokai",
            ThemeKind::AyuDark => "Ayu Dark",
            ThemeKind::Synthwave => "Synthwave",
            ThemeKind::Paper => "Paper",
        }
    }

    pub fn palette(self) -> Palette {
        // dark, background, panel, surface, surface_hi, text, muted, accent, accent_text
        let (dark, bg, panel, surface, hi, text, muted, accent, on_accent) = match self {
            ThemeKind::Midnight => (true, 0x0F1115, 0x14171D, 0x1C2028, 0x262B35, 0xE6E8EE, 0x8A92A3, 0x7C5CFF, 0xFFFFFF),
            ThemeKind::Daylight => (false, 0xF5F6FA, 0xFFFFFF, 0xEEF0F5, 0xE2E6EE, 0x1B1E26, 0x6B7280, 0x3B6FF5, 0xFFFFFF),
            ThemeKind::Nord => (true, 0x2E3440, 0x3B4252, 0x434C5E, 0x4C566A, 0xECEFF4, 0x9AA5B8, 0x88C0D0, 0x2E3440),
            ThemeKind::Dracula => (true, 0x21222C, 0x282A36, 0x343746, 0x44475A, 0xF8F8F2, 0x9EA3B8, 0xBD93F9, 0x21222C),
            ThemeKind::Sunset => (true, 0x1A1220, 0x221829, 0x2E2135, 0x3D2D47, 0xFBEFE6, 0xB8A3B5, 0xFF7A59, 0x1A1220),
            ThemeKind::Mint => (false, 0xEEF7F3, 0xFFFFFF, 0xE3F1EB, 0xD3E8DD, 0x17302A, 0x5C7A70, 0x17A37A, 0xFFFFFF),
            ThemeKind::SolarizedDark => (true, 0x002B36, 0x073642, 0x0D4350, 0x1F5561, 0xEEE8D5, 0x93A1A1, 0x268BD2, 0xFDF6E3),
            ThemeKind::SolarizedLight => (false, 0xFDF6E3, 0xEEE8D5, 0xE6DEC6, 0xD8CFB2, 0x073642, 0x657B83, 0x268BD2, 0xFDF6E3),
            ThemeKind::GruvboxDark => (true, 0x282828, 0x32302F, 0x3C3836, 0x504945, 0xEBDBB2, 0xA89984, 0xFE8019, 0x282828),
            ThemeKind::GruvboxLight => (false, 0xFBF1C7, 0xF2E5BC, 0xEBDBB2, 0xD5C4A1, 0x3C3836, 0x7C6F64, 0xD65D0E, 0xFBF1C7),
            ThemeKind::TokyoNight => (true, 0x1A1B26, 0x16161E, 0x24283B, 0x2F3549, 0xC0CAF5, 0x565F89, 0x7AA2F7, 0x1A1B26),
            ThemeKind::CatppuccinMocha => (true, 0x1E1E2E, 0x181825, 0x313244, 0x45475A, 0xCDD6F4, 0x9399B2, 0xCBA6F7, 0x1E1E2E),
            ThemeKind::CatppuccinLatte => (false, 0xEFF1F5, 0xE6E9EF, 0xDCE0E8, 0xCCD0DA, 0x4C4F69, 0x6C6F85, 0x8839EF, 0xFFFFFF),
            ThemeKind::RosePine => (true, 0x191724, 0x1F1D2E, 0x26233A, 0x403D52, 0xE0DEF4, 0x908CAA, 0xC4A7E7, 0x191724),
            ThemeKind::Everforest => (true, 0x2D353B, 0x343F44, 0x3D484D, 0x475258, 0xD3C6AA, 0x9DA9A0, 0xA7C080, 0x2D353B),
            ThemeKind::OneDark => (true, 0x282C34, 0x21252B, 0x2C313C, 0x3E4451, 0xABB2BF, 0x7F848E, 0x61AFEF, 0x282C34),
            ThemeKind::Monokai => (true, 0x272822, 0x1E1F1C, 0x3E3D32, 0x49483E, 0xF8F8F2, 0x90908A, 0xA6E22E, 0x272822),
            ThemeKind::AyuDark => (true, 0x0B0E14, 0x0F131A, 0x151A23, 0x1F2733, 0xBFBDB6, 0x6C7380, 0xFFB454, 0x0B0E14),
            ThemeKind::Synthwave => (true, 0x1B1033, 0x221542, 0x2D1D52, 0x3D2870, 0xF4E9FF, 0xB9A3D9, 0xFF2E97, 0x1B1033),
            ThemeKind::Paper => (false, 0xF4F1EA, 0xFBF9F4, 0xECE7DA, 0xDFD8C6, 0x2B2A26, 0x7A766B, 0xB5562B, 0xFFFFFF),
        };
        Palette {
            dark,
            bg: rgb(bg),
            panel: rgb(panel),
            surface: rgb(surface),
            surface_hi: rgb(hi),
            text: rgb(text),
            muted: rgb(muted),
            accent: rgb(accent),
            accent_text: rgb(on_accent),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub surface: Color32,
    pub surface_hi: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
}

fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Pushes a palette into egui's visuals. Called only when the theme changes.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.panel_fill = p.panel;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.surface;
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.accent_text);

    let radius = CornerRadius::same(10);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.surface_hi);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.muted);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.surface;
    w.inactive.weak_bg_fill = p.surface;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = p.surface_hi;
    w.hovered.weak_bg_fill = p.surface_hi;
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = radius;

    w.active.bg_fill = p.accent;
    w.active.weak_bg_fill = p.accent;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.5, p.accent_text);
    w.active.corner_radius = radius;

    w.open.bg_fill = p.surface_hi;
    w.open.weak_bg_fill = p.surface_hi;
    w.open.corner_radius = radius;

    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.slider_width = 140.0;
        s.animation_time = 0.18;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_twenty_distinct_themes() {
        assert_eq!(ThemeKind::ALL.len(), 20);
        let names: std::collections::HashSet<_> = ThemeKind::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names.len(), 20);
    }

    #[test]
    fn accent_contrasts_with_background() {
        for t in ThemeKind::ALL {
            let p = t.palette();
            let diff = |a: Color32, b: Color32| {
                (a.r() as i32 - b.r() as i32).abs() + (a.g() as i32 - b.g() as i32).abs() + (a.b() as i32 - b.b() as i32).abs()
            };
            assert!(diff(p.text, p.bg) > 150, "{} text too close to background", t.name());
            assert!(diff(p.accent, p.surface) > 60, "{} accent too close to surface", t.name());
        }
    }
}
