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
    pub accent_secondary: Color32,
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

fn luminance(c: Color32) -> f32 {
    0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
}

fn contrast_text(bg: Color32) -> Color32 {
    if luminance(bg) > 155.0 {
        Color32::from_rgb(18, 22, 28)
    } else {
        Color32::WHITE
    }
}

fn clamp_for_white_text(c: Color32, max_lum: f32) -> Color32 {
    let lum = luminance(c);
    if lum <= max_lum || lum <= 1.0 {
        return c;
    }
    let scale = max_lum / lum;
    Color32::from_rgb(
        (f32::from(c.r()) * scale).round().clamp(0.0, 255.0) as u8,
        (f32::from(c.g()) * scale).round().clamp(0.0, 255.0) as u8,
        (f32::from(c.b()) * scale).round().clamp(0.0, 255.0) as u8,
    )
}

fn hsv_to_color32(h: f32, s: f32, v: f32) -> Color32 {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Color32::from_rgb(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

pub fn paint_horizontal_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    left: Color32,
    right: Color32,
) {
    paint_rounded_gradient(painter, rect, CornerRadius::ZERO, left, right);
}

pub fn paint_rounded_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    corner: CornerRadius,
    left: Color32,
    right: Color32,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    if left == right {
        painter.rect_filled(rect, corner, left);
        return;
    }
    let max_r = (rect.width().min(rect.height()) * 0.5).max(0.0);
    let r_left = f32::from(corner.nw.max(corner.sw)).min(max_r);
    let r_right = f32::from(corner.ne.max(corner.se)).min(max_r);
    if r_left <= 0.5 && r_right <= 0.5 {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.left_top(), left);
        mesh.colored_vertex(rect.right_top(), right);
        mesh.colored_vertex(rect.right_bottom(), right);
        mesh.colored_vertex(rect.left_bottom(), left);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
        return;
    }

    let mut xs: Vec<f32> = Vec::with_capacity(14);
    let left_end = rect.left() + r_left;
    let right_start = (rect.right() - r_right).max(left_end);
    if r_left > 0.5 {
        for s in 0..=4 {
            let frac = 1.0 - (s as f32 / 4.0 * std::f32::consts::FRAC_PI_2).cos();
            xs.push(rect.left() + r_left * frac);
        }
    } else {
        xs.push(rect.left());
    }
    if right_start - left_end > 0.5 {
        xs.push(left_end);
        xs.push((left_end + right_start) * 0.5);
        xs.push(right_start);
    }
    if r_right > 0.5 {
        for s in 0..=4 {
            let frac = (s as f32 / 4.0 * std::f32::consts::FRAC_PI_2).sin();
            xs.push(right_start + r_right * frac);
        }
    } else {
        xs.push(rect.right());
    }
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    if xs.len() < 2 {
        painter.rect_filled(rect, corner, left);
        return;
    }

    let mut mesh = egui::Mesh::default();
    let w = rect.width().max(1.0);
    for &x in &xs {
        let mut dy = 0.0_f32;
        if r_left > 0.5 && x < rect.left() + r_left {
            let dx = rect.left() + r_left - x;
            dy = r_left - (r_left * r_left - dx * dx).max(0.0).sqrt();
        } else if r_right > 0.5 && x > rect.right() - r_right {
            let dx = x - (rect.right() - r_right);
            dy = r_right - (r_right * r_right - dx * dx).max(0.0).sqrt();
        }
        let t = ((x - rect.left()) / w).clamp(0.0, 1.0);
        let col = Color32::from_rgba_unmultiplied(
            (f32::from(left.r()) * (1.0 - t) + f32::from(right.r()) * t).round() as u8,
            (f32::from(left.g()) * (1.0 - t) + f32::from(right.g()) * t).round() as u8,
            (f32::from(left.b()) * (1.0 - t) + f32::from(right.b()) * t).round() as u8,
            (f32::from(left.a()) * (1.0 - t) + f32::from(right.a()) * t).round() as u8,
        );
        mesh.colored_vertex(egui::Pos2::new(x, rect.top() + dy), col);
        mesh.colored_vertex(egui::Pos2::new(x, rect.bottom() - dy), col);
    }
    for i in 0..(xs.len() as u32 - 1) {
        let v = i * 2;
        mesh.add_triangle(v, v + 2, v + 3);
        mesh.add_triangle(v, v + 3, v + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn paint_accent_fill(
    painter: &egui::Painter,
    rect: egui::Rect,
    corner: CornerRadius,
    p: &Palette,
) {
    paint_rounded_gradient(painter, rect, corner, p.accent, p.accent_secondary);
}

pub fn paint_accent_alpha_fill(
    painter: &egui::Painter,
    rect: egui::Rect,
    corner: CornerRadius,
    p: &Palette,
    alpha: u8,
) {
    let l = Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), alpha);
    let r = Color32::from_rgba_unmultiplied(
        p.accent_secondary.r(),
        p.accent_secondary.g(),
        p.accent_secondary.b(),
        alpha,
    );
    paint_rounded_gradient(painter, rect, corner, l, r);
}

pub fn resolve_accent_color(mode: ThemeMode, preset: AccentPreset) -> Color32 {
    resolve_accent_pair_at(mode, preset, 0.0).0
}

pub fn resolve_accent_pair_at(
    mode: ThemeMode,
    preset: AccentPreset,
    time_secs: f64,
) -> (Color32, Color32) {
    let t_safe = time_secs.max(0.0);
    match (mode, preset) {
        (ThemeMode::Light, AccentPreset::Blue) => {
            let c = Color32::from_rgb(20, 108, 214);
            (c, c)
        }
        (ThemeMode::Dark, AccentPreset::Blue) => {
            let c = Color32::from_rgb(76, 154, 255);
            (c, c)
        }
        (ThemeMode::Light, AccentPreset::Lime) => {
            let c = Color32::from_rgb(76, 138, 16);
            (c, c)
        }
        (ThemeMode::Dark, AccentPreset::Lime) => {
            let c = Color32::from_rgb(154, 216, 48);
            (c, c)
        }
        (ThemeMode::Light, AccentPreset::Violet) => {
            let c = Color32::from_rgb(106, 72, 214);
            (c, c)
        }
        (ThemeMode::Dark, AccentPreset::Violet) => {
            let c = Color32::from_rgb(158, 128, 255);
            (c, c)
        }
        (ThemeMode::Light, AccentPreset::Amber) => {
            let c = Color32::from_rgb(184, 114, 14);
            (c, c)
        }
        (ThemeMode::Dark, AccentPreset::Amber) => {
            let c = Color32::from_rgb(232, 174, 56);
            (c, c)
        }
        (_, AccentPreset::Custom([r, g, b])) => {
            let c = Color32::from_rgb(r, g, b);
            (c, c)
        }
        (theme, AccentPreset::Rgb) => {
            let hue = ((t_safe * 52.0) % 360.0) as f32;
            let (s, v, max_lum) = match theme {
                ThemeMode::Light => (0.85, 0.72, 118.0),
                ThemeMode::Dark => (0.78, 0.88, 130.0),
            };
            (
                clamp_for_white_text(hsv_to_color32(hue, s, v), max_lum),
                clamp_for_white_text(hsv_to_color32((hue + 64.0) % 360.0, s, v), max_lum),
            )
        }
        (_, AccentPreset::Gradient { from, to }) => (
            Color32::from_rgb(from[0], from[1], from[2]),
            Color32::from_rgb(to[0], to[1], to[2]),
        ),
    }
}

impl Palette {
    pub fn from_mode(mode: ThemeMode, preset: AccentPreset) -> Self {
        Self::from_mode_at(mode, preset, 0.0)
    }

    pub fn from_mode_at(mode: ThemeMode, preset: AccentPreset, time_secs: f64) -> Self {
        let mut pal = match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        };
        let (accent, accent_secondary) = resolve_accent_pair_at(mode, preset, time_secs);
        let mid_accent = blend_color(accent, accent_secondary, 0.5);
        let sel_alpha = match mode {
            ThemeMode::Light => 0.16,
            ThemeMode::Dark => 0.22,
        };
        pal.accent = accent;
        pal.accent_secondary = accent_secondary;
        pal.drive_bar_fill = mid_accent;
        // Keep RGB foreground text fixed white (perceptual luminance clamped) so icons never flicker black/white.
        pal.accent_text = if matches!(preset, AccentPreset::Rgb) {
            Color32::WHITE
        } else {
            contrast_text(mid_accent)
        };
        pal.selected_bg = blend_color(pal.window_bg, mid_accent, sel_alpha);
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
            accent_secondary: Color32::from_rgb(20, 108, 214),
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
            accent_secondary: Color32::from_rgb(76, 154, 255),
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
    let time_secs = ctx.input(|i| i.time);
    if preset.is_animated() {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
    ctx.set_theme(match mode {
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark => egui::ThemePreference::Dark,
    });
    let p = Palette::from_mode_at(mode, preset, time_secs);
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

        let rgb_t0 = Palette::from_mode_at(ThemeMode::Dark, AccentPreset::Rgb, 0.0);
        let rgb_t2 = Palette::from_mode_at(ThemeMode::Dark, AccentPreset::Rgb, 2.0);
        assert_ne!(rgb_t0.accent, rgb_t2.accent);
        assert_ne!(rgb_t0.accent, rgb_t0.accent_secondary);
        assert_eq!(rgb_t0.accent_text, Color32::WHITE);
        assert_eq!(rgb_t2.accent_text, Color32::WHITE);

        let grad_a = Palette::from_mode_at(
            ThemeMode::Dark,
            AccentPreset::Gradient {
                from: [10, 20, 30],
                to: [210, 220, 230],
            },
            0.0,
        );
        let grad_b = Palette::from_mode_at(
            ThemeMode::Dark,
            AccentPreset::Gradient {
                from: [10, 20, 30],
                to: [210, 220, 230],
            },
            3.5,
        );
        assert_eq!(grad_a.accent, Color32::from_rgb(10, 20, 30));
        assert_eq!(grad_a.accent_secondary, Color32::from_rgb(210, 220, 230));
        assert_eq!(grad_a.accent, grad_b.accent);
        assert_eq!(grad_a.accent_secondary, grad_b.accent_secondary);
    }

    #[test]
    fn hsv_to_color32_spans_full_hue_wheel_at_full_saturation() {
        assert_eq!(hsv_to_color32(0.0, 1.0, 1.0), Color32::from_rgb(255, 0, 0));
        assert_eq!(hsv_to_color32(120.0, 1.0, 1.0), Color32::from_rgb(0, 255, 0));
        assert_eq!(hsv_to_color32(240.0, 1.0, 1.0), Color32::from_rgb(0, 0, 255));
        assert_eq!(hsv_to_color32(300.0, 0.0, 0.5), Color32::from_rgb(128, 128, 128));
    }

    #[test]
    fn contrast_text_chooses_dark_for_bright_surfaces_and_white_for_dark() {
        assert_eq!(contrast_text(Color32::WHITE), Color32::from_rgb(18, 22, 28));
        assert_eq!(contrast_text(Color32::BLACK), Color32::WHITE);
    }

    #[test]
    fn resolve_accent_pair_at_dark_and_light_presets() {
        for preset in [
            AccentPreset::Blue,
            AccentPreset::Lime,
            AccentPreset::Violet,
            AccentPreset::Amber,
        ] {
            let (a_d, b_d) = resolve_accent_pair_at(ThemeMode::Dark, preset, 1.0);
            let (a_l, b_l) = resolve_accent_pair_at(ThemeMode::Light, preset, 1.0);
            assert_eq!(a_d, b_d);
            assert_eq!(a_l, b_l);
            assert_ne!(a_d, Color32::TRANSPARENT);
        }
    }

    #[test]
    fn light_theme_gradient_picks_dark_contrast_text_on_bright_fills() {
        let pal = Palette::from_mode(
            ThemeMode::Light,
            AccentPreset::Gradient {
                from: [255, 255, 255],
                to: [255, 255, 200],
            },
        );
        assert_ne!(pal.accent_text, Color32::WHITE);
    }

    #[test]
    fn apply_theme_populates_visuals_without_panicking() {
        let ctx = egui::Context::default();
        let dark = apply_theme(&ctx, ThemeMode::Dark, AccentPreset::Blue);
        let light = apply_theme(&ctx, ThemeMode::Light, AccentPreset::Amber);
        assert!(luminance(dark.window_bg) < luminance(light.window_bg));
        assert_ne!(dark.window_bg, light.window_bg);
    }
}
