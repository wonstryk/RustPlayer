//! Selectable colour themes applied to egui's visuals.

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
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 6] = [
        ThemeKind::Midnight,
        ThemeKind::Daylight,
        ThemeKind::Nord,
        ThemeKind::Dracula,
        ThemeKind::Sunset,
        ThemeKind::Mint,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ThemeKind::Midnight => "Midnight",
            ThemeKind::Daylight => "Daylight",
            ThemeKind::Nord => "Nord",
            ThemeKind::Dracula => "Dracula",
            ThemeKind::Sunset => "Sunset",
            ThemeKind::Mint => "Mint",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeKind::Midnight => Palette {
                dark: true,
                bg: rgb(0x0F1115),
                panel: rgb(0x14171D),
                surface: rgb(0x1C2028),
                surface_hi: rgb(0x262B35),
                text: rgb(0xE6E8EE),
                muted: rgb(0x8A92A3),
                accent: rgb(0x7C5CFF),
                accent_text: rgb(0xFFFFFF),
            },
            ThemeKind::Daylight => Palette {
                dark: false,
                bg: rgb(0xF5F6FA),
                panel: rgb(0xFFFFFF),
                surface: rgb(0xEEF0F5),
                surface_hi: rgb(0xE2E6EE),
                text: rgb(0x1B1E26),
                muted: rgb(0x6B7280),
                accent: rgb(0x3B6FF5),
                accent_text: rgb(0xFFFFFF),
            },
            ThemeKind::Nord => Palette {
                dark: true,
                bg: rgb(0x2E3440),
                panel: rgb(0x3B4252),
                surface: rgb(0x434C5E),
                surface_hi: rgb(0x4C566A),
                text: rgb(0xECEFF4),
                muted: rgb(0x9AA5B8),
                accent: rgb(0x88C0D0),
                accent_text: rgb(0x2E3440),
            },
            ThemeKind::Dracula => Palette {
                dark: true,
                bg: rgb(0x21222C),
                panel: rgb(0x282A36),
                surface: rgb(0x343746),
                surface_hi: rgb(0x44475A),
                text: rgb(0xF8F8F2),
                muted: rgb(0x9EA3B8),
                accent: rgb(0xBD93F9),
                accent_text: rgb(0x21222C),
            },
            ThemeKind::Sunset => Palette {
                dark: true,
                bg: rgb(0x1A1220),
                panel: rgb(0x221829),
                surface: rgb(0x2E2135),
                surface_hi: rgb(0x3D2D47),
                text: rgb(0xFBEFE6),
                muted: rgb(0xB8A3B5),
                accent: rgb(0xFF7A59),
                accent_text: rgb(0x1A1220),
            },
            ThemeKind::Mint => Palette {
                dark: false,
                bg: rgb(0xEEF7F3),
                panel: rgb(0xFFFFFF),
                surface: rgb(0xE3F1EB),
                surface_hi: rgb(0xD3E8DD),
                text: rgb(0x17302A),
                muted: rgb(0x5C7A70),
                accent: rgb(0x17A37A),
                accent_text: rgb(0xFFFFFF),
            },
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
    });
}
