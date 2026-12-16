//! Colors, fonts and the app icon.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, Vec2};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(11, 12, 15);
pub const SURFACE: Color32 = Color32::from_rgb(19, 21, 25);
pub const SURFACE_HI: Color32 = Color32::from_rgb(27, 30, 36);
pub const BORDER: Color32 = Color32::from_rgb(34, 37, 44);
pub const TRACK: Color32 = Color32::from_rgb(36, 39, 46);
pub const TEXT: Color32 = Color32::from_rgb(236, 237, 239);
pub const MUTED: Color32 = Color32::from_rgb(139, 144, 154);
pub const SUBTLE: Color32 = Color32::from_rgb(90, 95, 105);

pub const CLAUDE: Color32 = Color32::from_rgb(224, 122, 95);
pub const CODEX: Color32 = Color32::from_rgb(110, 155, 245);
pub const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
pub const AMBER: Color32 = Color32::from_rgb(245, 183, 84);
pub const RED: Color32 = Color32::from_rgb(242, 104, 94);

pub const RADIUS: u8 = 12;

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Use the platform UI font when it is available, keeping egui's bundled
/// fonts as fallbacks (for symbols and non-Windows systems).
fn load_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates: &[(&str, &[&str])] = &[
        (
            "ui",
            &[
                "C:\\Windows\\Fonts\\segoeui.ttf",
                "/System/Library/Fonts/SFNS.ttf",
                "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
            ],
        ),
        (
            "ui-semibold",
            &[
                "C:\\Windows\\Fonts\\seguisb.ttf",
                "/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf",
            ],
        ),
    ];
    let mut loaded = Vec::new();
    for (name, paths) in candidates {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts
                .font_data
                .insert((*name).to_string(), Arc::new(FontData::from_owned(bytes)));
            loaded.push(*name);
        }
    }
    let base = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut prop = base.clone();
    if loaded.contains(&"ui") {
        prop.insert(0, "ui".into());
    }
    let mut semi = base;
    if loaded.contains(&"ui-semibold") {
        semi.insert(0, "ui-semibold".into());
    } else if loaded.contains(&"ui") {
        semi.insert(0, "ui".into());
    }
    fonts.families.insert(FontFamily::Proportional, prop);
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), semi);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    load_fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE_HI;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = egui::CornerRadius::same(10);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = SURFACE_HI;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.weak_bg_fill = SURFACE_HI;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.weak_bg_fill = SURFACE_HI;
    v.widgets.active.bg_stroke = Stroke::NONE;
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::same(6);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 5.0);
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
        s.interaction.selectable_labels = false;
    });
}

/// 64×64 app icon: two rounded bars (Claude / Codex) on a dark tile.
pub fn icon() -> egui::IconData {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let in_rrect = |x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        let cx = x.clamp(x0 + r, x1 - r);
        let cy = y.clamp(y0 + r, y1 - r);
        let (dx, dy) = (x - cx, y - cy);
        x >= x0 && x <= x1 && y >= y0 && y <= y1 && dx * dx + dy * dy <= r * r
    };
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut c = [0u8; 4];
            if in_rrect(fx, fy, 2.0, 2.0, 62.0, 62.0, 14.0) {
                c = [24, 26, 32, 255];
            }
            if in_rrect(fx, fy, 16.0, 26.0, 28.0, 50.0, 4.0) {
                c = [CLAUDE.r(), CLAUDE.g(), CLAUDE.b(), 255];
            }
            if in_rrect(fx, fy, 36.0, 14.0, 48.0, 50.0, 4.0) {
                c = [CODEX.r(), CODEX.g(), CODEX.b(), 255];
            }
            rgba[(y * N + x) * 4..][..4].copy_from_slice(&c);
        }
    }
    egui::IconData {
        rgba,
        width: N as u32,
        height: N as u32,
    }
}
