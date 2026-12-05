use crate::settings::{AccentPreset, ThemeMode};
use egui::{Color32, CornerRadius, Stroke, Visuals};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub window_bg: Color32,
    pub sidebar_bg: Color32,
    pub toolbar_bg: Color32,
    pub card_bg: Color32,
    pub card_hover: Color32,
    pub selected_bg: Color32,
    pub row_alt: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub folder_fill: Color32,
    pub folder_tab: Color32,
    pub hidden_badge_bg: Color32,
    pub hidden_badge_fg: Color32,
    pub drive_bar_bg: Color32,
    pub drive_bar_fill: Color32,
    pub drive_bar_warn: Color32,
    pub danger: Color32,
}

fn blend_color(base: Color32, over: Color32, alpha: f32) -> Color32 {
    let inv = 1.0 - alpha;
    Color32::from_rgb(
        (f32::from(base.r()) * inv + f32::from(over.r()) * alpha).round() as u8,
        (f32::from(base.g()) * inv + f32::from(over.g()) * alpha).round() as u8,
        (f32::from(base.b()) * inv + f32::from(over.b()) * alpha).round() as u8,
    )
}

fn contrast_text(bg: Color32) -> Color32 {
    let lum = 0.2126 * f32::from(bg.r()) + 0.7152 * f32::from(bg.g()) + 0.0722 * f32::from(bg.b());
    if lum > 155.0 {
        Color32::from_rgb(18, 22, 28)
    } else {
        Color32::WHITE
    }
}

pub fn resolve_accent_color(mode: ThemeMode, preset: AccentPreset) -> Color32 {
    match (mode, preset) {
        (ThemeMode::Light, AccentPreset::Blue) => Color32::from_rgb(20, 108, 214),
        (ThemeMode::Dark, AccentPreset::Blue) => Color32::from_rgb(76, 154, 255),
        (ThemeMode::Light, AccentPreset::Lime) => Color32::from_rgb(76, 138, 16),
        (ThemeMode::Dark, AccentPreset::Lime) => Color32::from_rgb(154, 216, 48),
        (ThemeMode::Light, AccentPreset::Violet) => Color32::from_rgb(106, 72, 214),
        (ThemeMode::Dark, AccentPreset::Violet) => Color32::from_rgb(158, 128, 255),
        (ThemeMode::Light, AccentPreset::Amber) => Color32::from_rgb(184, 114, 14),
        (ThemeMode::Dark, AccentPreset::Amber) => Color32::from_rgb(232, 174, 56),
        (_, AccentPreset::Custom([r, g, b])) => Color32::from_rgb(r, g, b),
    }
}

impl Palette {
    pub fn from_mode(mode: ThemeMode, preset: AccentPreset) -> Self {
        let mut pal = match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        };
        let accent = resolve_accent_color(mode, preset);
        let sel_alpha = match mode {
            ThemeMode::Light => 0.16,
            ThemeMode::Dark => 0.22,
        };
        pal.accent = accent;
        pal.drive_bar_fill = accent;
        pal.accent_text = contrast_text(accent);
        pal.selected_bg = blend_color(pal.window_bg, accent, sel_alpha);
        pal
    }

    pub fn light() -> Self {
        Self {
            window_bg: Color32::from_rgb(255, 255, 255),
            sidebar_bg: Color32::from_rgb(243, 245, 248),
            toolbar_bg: Color32::from_rgb(248, 249, 251),
            card_bg: Color32::from_rgb(246, 248, 250),
            card_hover: Color32::from_rgb(235, 240, 246),
            selected_bg: Color32::from_rgb(214, 232, 251),
            row_alt: Color32::from_rgb(250, 251, 253),
            border: Color32::from_rgb(222, 226, 233),
            text_primary: Color32::from_rgb(27, 31, 36),
            text_secondary: Color32::from_rgb(92, 100, 110),
            accent: Color32::from_rgb(20, 108, 214),
            accent_text: Color32::WHITE,
            folder_fill: Color32::from_rgb(236, 186, 68),
            folder_tab: Color32::from_rgb(212, 160, 44),
            hidden_badge_bg: Color32::from_rgb(235, 238, 243),
            hidden_badge_fg: Color32::from_rgb(88, 96, 105),
            drive_bar_bg: Color32::from_rgb(226, 231, 238),
            drive_bar_fill: Color32::from_rgb(24, 119, 218),
            drive_bar_warn: Color32::from_rgb(207, 74, 62),
            danger: Color32::from_rgb(196, 49, 49),
        }
    }

    pub fn dark() -> Self {
        Self {
            window_bg: Color32::from_rgb(28, 31, 37),
            sidebar_bg: Color32::from_rgb(23, 26, 31),
            toolbar_bg: Color32::from_rgb(34, 38, 46),
            card_bg: Color32::from_rgb(37, 42, 50),
            card_hover: Color32::from_rgb(47, 53, 63),
            selected_bg: Color32::from_rgb(40, 72, 110),
            row_alt: Color32::from_rgb(31, 35, 42),
            border: Color32::from_rgb(54, 60, 71),
            text_primary: Color32::from_rgb(232, 237, 243),
            text_secondary: Color32::from_rgb(148, 157, 169),
            accent: Color32::from_rgb(76, 154, 255),
            accent_text: Color32::from_rgb(18, 22, 28),
            folder_fill: Color32::from_rgb(222, 175, 64),
            folder_tab: Color32::from_rgb(189, 142, 39),
            hidden_badge_bg: Color32::from_rgb(48, 54, 64),
            hidden_badge_fg: Color32::from_rgb(165, 173, 184),
            drive_bar_bg: Color32::from_rgb(52, 58, 69),
            drive_bar_fill: Color32::from_rgb(76, 154, 255),
            drive_bar_warn: Color32::from_rgb(225, 92, 80),
            danger: Color32::from_rgb(230, 95, 95),
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode, preset: AccentPreset) -> Palette {
    ctx.set_theme(match mode {
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark => egui::ThemePreference::Dark,
    });
    let p = Palette::from_mode(mode, preset);
    let mut visuals = match mode {
        ThemeMode::Light => Visuals::light(),
        ThemeMode::Dark => Visuals::dark(),
    };

    visuals.window_fill = p.window_bg;
    visuals.panel_fill = p.window_bg;
    visuals.extreme_bg_color = p.window_bg;
    visuals.faint_bg_color = p.card_bg;
    visuals.selection.bg_fill = p.selected_bg;
    visuals.selection.stroke = Stroke::new(1.0, p.accent);

    visuals.widgets.noninteractive.bg_fill = p.toolbar_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    visuals.widgets.inactive.weak_bg_fill = match mode {
        ThemeMode::Light => Color32::from_rgb(238, 241, 246),
        ThemeMode::Dark => Color32::from_rgb(42, 47, 57),
    };
    visuals.widgets.inactive.bg_fill = match mode {
        ThemeMode::Light => Color32::from_rgb(214, 221, 232),
        ThemeMode::Dark => Color32::from_rgb(64, 72, 88),
    };
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.weak_bg_fill = p.card_hover;
    visuals.widgets.hovered.bg_fill = p.card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = p.selected_bg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    ctx.set_visuals(visuals);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_presets_adjust_contrast_and_selection() {
        let dark_lime = Palette::from_mode(ThemeMode::Dark, AccentPreset::Lime);
        assert_eq!(dark_lime.accent, Color32::from_rgb(154, 216, 48));
        assert_eq!(dark_lime.accent_text, Color32::from_rgb(18, 22, 28));
        assert_eq!(dark_lime.drive_bar_fill, dark_lime.accent);

        let light_lime = Palette::from_mode(ThemeMode::Light, AccentPreset::Lime);
        assert_eq!(light_lime.accent, Color32::from_rgb(76, 138, 16));
        assert_eq!(light_lime.accent_text, Color32::WHITE);

        let custom = Palette::from_mode(ThemeMode::Dark, AccentPreset::Custom([200, 90, 120]));
        assert_eq!(custom.accent, Color32::from_rgb(200, 90, 120));
        assert_ne!(custom.selected_bg, custom.window_bg);
    }

    #[test]
    fn custom_bright_accent_picks_dark_contrast_text_and_handles_extrema() {
        let light_custom = Palette::from_mode(ThemeMode::Light, AccentPreset::Custom([255, 255, 255]));
        assert_ne!(light_custom.accent_text, Color32::WHITE);
        let black_custom = Palette::from_mode(ThemeMode::Dark, AccentPreset::Custom([0, 0, 0]));
        assert_eq!(black_custom.accent_text, Color32::WHITE);
    }
}
