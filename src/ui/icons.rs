use crate::drives::FolderKind;
use crate::ui::theme::Palette;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};

pub fn draw_folder_icon(painter: &Painter, rect: Rect, p: &Palette, is_hidden: bool) {
    let r = rect.shrink(rect.width() * 0.1);
    let alpha = if is_hidden { 150 } else { 255 };
    let fill = Color32::from_rgba_unmultiplied(
        p.folder_fill.r(),
        p.folder_fill.g(),
        p.folder_fill.b(),
        alpha,
    );
    let tab = Color32::from_rgba_unmultiplied(
        p.folder_tab.r(),
        p.folder_tab.g(),
        p.folder_tab.b(),
        alpha,
    );

    let tab_rect = Rect::from_min_max(
        Pos2::new(r.left(), r.top() + r.height() * 0.12),
        Pos2::new(r.left() + r.width() * 0.48, r.top() + r.height() * 0.36),
    );
    painter.rect_filled(tab_rect, CornerRadius::same(2), tab);

    let body_rect = Rect::from_min_max(
        Pos2::new(r.left(), r.top() + r.height() * 0.24),
        Pos2::new(r.right(), r.bottom() - r.height() * 0.08),
    );
    painter.rect_filled(body_rect, CornerRadius::same(2), fill);

    if is_hidden {
        painter.rect_stroke(
            body_rect,
            CornerRadius::same(2),
            Stroke::new(1.0, p.text_secondary),
            egui::StrokeKind::Inside,
        );
    }
}

pub fn draw_file_icon(
    painter: &Painter,
    rect: Rect,
    p: &Palette,
    kind_label: &str,
    is_hidden: bool,
) {
    let r = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * 0.64, rect.height() * 0.80),
    );
    let alpha = if is_hidden { 160 } else { 255 };
    let body_bg = Color32::from_rgba_unmultiplied(
        p.window_bg.r(),
        p.window_bg.g(),
        p.window_bg.b(),
        alpha,
    );
    let border_col = Color32::from_rgba_unmultiplied(
        p.text_secondary.r(),
        p.text_secondary.g(),
        p.text_secondary.b(),
        alpha,
    );

    painter.rect_filled(r, CornerRadius::same(2), body_bg);
    painter.rect_stroke(
        r,
        CornerRadius::same(2),
        Stroke::new(1.1, border_col),
        egui::StrokeKind::Inside,
    );

    let accent = match kind_label {
        "Image" => Color32::from_rgb(30, 158, 137),
        "Video" => Color32::from_rgb(138, 79, 206),
        "Audio" => Color32::from_rgb(217, 102, 58),
        "Code" => Color32::from_rgb(38, 121, 219),
        "Archive" => Color32::from_rgb(196, 134, 28),
        "Document" => Color32::from_rgb(198, 63, 63),
        _ => p.text_secondary,
    };

    let bar_rect = Rect::from_min_max(
        Pos2::new(r.left() + 2.0, r.top() + r.height() * 0.25),
        Pos2::new(r.right() - 2.0, r.top() + r.height() * 0.42),
    );
    painter.rect_filled(bar_rect, CornerRadius::same(1), accent);

    let line1 = Pos2::new(r.left() + r.width() * 0.22, r.top() + r.height() * 0.60);
    let line1_end = Pos2::new(r.right() - r.width() * 0.22, line1.y);
    painter.line_segment([line1, line1_end], Stroke::new(1.0, border_col));

    let line2 = Pos2::new(r.left() + r.width() * 0.22, r.top() + r.height() * 0.77);
    let line2_end = Pos2::new(r.right() - r.width() * 0.34, line2.y);
    painter.line_segment([line2, line2_end], Stroke::new(1.0, border_col));
}

pub fn draw_drive_icon(painter: &Painter, rect: Rect, p: &Palette, removable: bool) {
    let r = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * 0.84, rect.height() * 0.56),
    );
    let fill = if removable {
        Color32::from_rgb(66, 133, 214)
    } else {
        Color32::from_rgb(122, 135, 152)
    };
    painter.rect_filled(r, CornerRadius::same(3), fill);
    painter.rect_stroke(
        r,
        CornerRadius::same(3),
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );

    let slot = Rect::from_min_max(
        Pos2::new(r.left() + r.width() * 0.14, r.bottom() - r.height() * 0.34),
        Pos2::new(r.right() - r.width() * 0.32, r.bottom() - r.height() * 0.18),
    );
    painter.rect_filled(slot, CornerRadius::same(1), Color32::from_rgb(230, 236, 244));

    let led_center = Pos2::new(r.right() - r.width() * 0.16, r.bottom() - r.height() * 0.26);
    painter.circle_filled(led_center, (r.height() * 0.09).max(1.5), Color32::from_rgb(132, 232, 168));
}

pub fn draw_home_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width() * 0.36;
    let h = rect.height() * 0.36;
    let roof = vec![
        Pos2::new(c.x, c.y - h),
        Pos2::new(c.x + w * 1.15, c.y - h * 0.05),
        Pos2::new(c.x - w * 1.15, c.y - h * 0.05),
    ];
    painter.add(Shape::convex_polygon(roof, color, Stroke::NONE));
    let base = Rect::from_min_max(
        Pos2::new(c.x - w * 0.78, c.y - h * 0.08),
        Pos2::new(c.x + w * 0.78, c.y + h * 0.92),
    );
    painter.rect_filled(base, CornerRadius::same(1), color);
}

pub fn draw_star_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r_outer = rect.width().min(rect.height()) * 0.42;
    let r_inner = r_outer * 0.45;
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { r_outer } else { r_inner };
        pts.push(Pos2::new(c.x + rad * angle.cos(), c.y + rad * angle.sin()));
    }
    painter.add(Shape::closed_line(pts, Stroke::new(1.4, color)));
}

pub fn draw_standard_folder_icon(
    painter: &Painter,
    rect: Rect,
    p: &Palette,
    kind: FolderKind,
) {
    match kind {
        FolderKind::Home => draw_home_icon(painter, rect, p.accent),
        FolderKind::Downloads => {
            draw_folder_icon(painter, rect, p, false);
            let c = rect.center();
            let s = Stroke::new(1.5, p.text_primary);
            painter.line_segment(
                [Pos2::new(c.x, c.y - 2.0), Pos2::new(c.x, c.y + 4.0)],
                s,
            );
            painter.line_segment(
                [Pos2::new(c.x - 3.0, c.y + 1.0), Pos2::new(c.x, c.y + 4.0)],
                s,
            );
            painter.line_segment(
                [Pos2::new(c.x + 3.0, c.y + 1.0), Pos2::new(c.x, c.y + 4.0)],
                s,
            );
        }
        _ => draw_folder_icon(painter, rect, p, false),
    }
}

pub fn draw_search_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = Pos2::new(rect.center().x - rect.width() * 0.08, rect.center().y - rect.height() * 0.08);
    let r = rect.width().min(rect.height()) * 0.27;
    painter.circle_stroke(c, r, Stroke::new(1.5, color));
    let start = Pos2::new(c.x + r * 0.72, c.y + r * 0.72);
    let end = Pos2::new(rect.right() - rect.width() * 0.16, rect.bottom() - rect.height() * 0.16);
    painter.line_segment([start, end], Stroke::new(1.7, color));
}

pub fn draw_arrow_left(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let d = rect.width().min(rect.height()) * 0.28;
    let s = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(c.x + d, c.y), Pos2::new(c.x - d, c.y)], s);
    painter.line_segment([Pos2::new(c.x - d, c.y), Pos2::new(c.x, c.y - d)], s);
    painter.line_segment([Pos2::new(c.x - d, c.y), Pos2::new(c.x, c.y + d)], s);
}

pub fn draw_arrow_right(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let d = rect.width().min(rect.height()) * 0.28;
    let s = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(c.x - d, c.y), Pos2::new(c.x + d, c.y)], s);
    painter.line_segment([Pos2::new(c.x + d, c.y), Pos2::new(c.x, c.y - d)], s);
    painter.line_segment([Pos2::new(c.x + d, c.y), Pos2::new(c.x, c.y + d)], s);
}

pub fn draw_arrow_up(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let d = rect.width().min(rect.height()) * 0.28;
    let s = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(c.x, c.y + d), Pos2::new(c.x, c.y - d)], s);
    painter.line_segment([Pos2::new(c.x, c.y - d), Pos2::new(c.x - d, c.y)], s);
    painter.line_segment([Pos2::new(c.x, c.y - d), Pos2::new(c.x + d, c.y)], s);
}

pub fn draw_refresh_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.28;
    let mut pts = Vec::with_capacity(14);
    for i in 0..14 {
        let angle = -0.3 + (i as f32) * (std::f32::consts::TAU * 0.78) / 13.0;
        pts.push(Pos2::new(c.x + r * angle.cos(), c.y + r * angle.sin()));
    }
    let s = Stroke::new(1.5, color);
    painter.add(Shape::line(pts, s));
    let tip = Pos2::new(c.x + r * (-0.3f32).cos(), c.y + r * (-0.3f32).sin());
    painter.line_segment([tip, Pos2::new(tip.x - 3.5, tip.y - 1.5)], s);
    painter.line_segment([tip, Pos2::new(tip.x + 1.0, tip.y - 4.0)], s);
}
