use crate::drives::FolderKind;
use crate::ui::theme::Palette;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};

pub fn draw_folder_icon(painter: &Painter, rect: Rect, p: &Palette, is_hidden: bool) {
    draw_folder_icon_colored(painter, rect, p, is_hidden, None);
}

pub fn draw_folder_icon_colored(
    painter: &Painter,
    rect: Rect,
    p: &Palette,
    is_hidden: bool,
    custom_rgb: Option<[u8; 3]>,
) {
    let r = rect.shrink(rect.width() * 0.1);
    let alpha = if is_hidden { 150 } else { 255 };
    let (base_fill, base_tab) = if let Some([cr, cg, cb]) = custom_rgb {
        let luma = (u16::from(cr) * 299 + u16::from(cg) * 587 + u16::from(cb) * 114) / 1000;
        let tab = if luma < 45 {
            Color32::from_rgb(cr.saturating_add(44), cg.saturating_add(44), cb.saturating_add(44))
        } else {
            Color32::from_rgb(
                ((u16::from(cr) * 3) / 4) as u8,
                ((u16::from(cg) * 3) / 4) as u8,
                ((u16::from(cb) * 3) / 4) as u8,
            )
        };
        (Color32::from_rgb(cr, cg, cb), tab)
    } else {
        (p.folder_fill, p.folder_tab)
    };
    let fill = Color32::from_rgba_unmultiplied(base_fill.r(), base_fill.g(), base_fill.b(), alpha);
    let tab = Color32::from_rgba_unmultiplied(base_tab.r(), base_tab.g(), base_tab.b(), alpha);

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
    } else if custom_rgb.is_some() {
        painter.rect_stroke(
            body_rect,
            CornerRadius::same(2),
            Stroke::new(0.8, with_alpha(p.border, 140)),
            egui::StrokeKind::Inside,
        );
    }
}

fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

fn file_accent_color(p: &Palette, kind_label: &str, ext: &str) -> (Color32, bool) {
    let ext_lower = ext.to_ascii_lowercase();
    match ext_lower.as_str() {
        "xls" | "xlsx" | "numbers" | "csv" => (Color32::from_rgb(44, 166, 98), true),
        "doc" | "docx" | "pages" | "rtf" => (Color32::from_rgb(56, 128, 224), true),
        "ppt" | "pptx" | "key" => (Color32::from_rgb(220, 96, 54), true),
        "pdf" => (Color32::from_rgb(222, 68, 68), true),
        _ => match kind_label {
            "Image" => (Color32::from_rgb(28, 174, 146), true),
            "Video" => (Color32::from_rgb(150, 88, 226), true),
            "Audio" => (Color32::from_rgb(232, 114, 58), true),
            "Archive" => (Color32::from_rgb(218, 152, 34), true),
            "Installer" => (Color32::from_rgb(112, 116, 244), true),
            "Application" => (Color32::from_rgb(76, 138, 238), true),
            "Code" => (Color32::from_rgb(48, 142, 236), true),
            "Text" => (Color32::from_rgb(104, 138, 178), true),
            "Document" => (Color32::from_rgb(214, 74, 74), true),
            _ => (p.text_secondary, false),
        },
    }
}

pub fn draw_file_icon(
    painter: &Painter,
    rect: Rect,
    p: &Palette,
    kind_label: &str,
    ext: &str,
    is_hidden: bool,
) {
    let r = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * 0.68, rect.height() * 0.84),
    );
    let alpha: u8 = if is_hidden { 145 } else { 255 };
    let (base_accent, has_category) = file_accent_color(p, kind_label, ext);
    let accent = with_alpha(base_accent, alpha);
    let fold = (r.width() * 0.30).clamp(3.0, 9.0);

    let tint_alpha = if has_category {
        if is_hidden { 28 } else { 44 }
    } else if is_hidden {
        18
    } else {
        26
    };
    let fill = with_alpha(base_accent, tint_alpha);
    let border_col = if has_category {
        accent
    } else {
        with_alpha(p.text_secondary, alpha)
    };

    // Document body with chamfered top-right corner.
    let poly = vec![
        Pos2::new(r.left(), r.top()),
        Pos2::new(r.right() - fold, r.top()),
        Pos2::new(r.right(), r.top() + fold),
        Pos2::new(r.right(), r.bottom()),
        Pos2::new(r.left(), r.bottom()),
    ];
    painter.add(Shape::convex_polygon(
        poly.clone(),
        with_alpha(p.window_bg, alpha),
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        poly.clone(),
        fill,
        Stroke::new(1.15, border_col),
    ));

    // Folded corner flap.
    let flap = vec![
        Pos2::new(r.right() - fold, r.top()),
        Pos2::new(r.right(), r.top() + fold),
        Pos2::new(r.right() - fold, r.top() + fold),
    ];
    painter.add(Shape::convex_polygon(flap, accent, Stroke::NONE));

    // Category-specific mini glyph inside the page body.
    let body = Rect::from_min_max(
        Pos2::new(r.left() + r.width() * 0.18, r.top() + fold.max(r.height() * 0.24) + 1.5),
        Pos2::new(r.right() - r.width() * 0.18, r.bottom() - r.height() * 0.14),
    );
    let line_stroke = Stroke::new((r.height() * 0.08).clamp(1.0, 1.8), accent);

    match kind_label {
        "Image" => {
            let sun = Pos2::new(body.left() + body.width() * 0.25, body.top() + body.height() * 0.24);
            painter.circle_filled(sun, (body.width() * 0.14).max(1.2), accent);
            let mtn = vec![
                Pos2::new(body.left(), body.bottom()),
                Pos2::new(body.left() + body.width() * 0.36, body.top() + body.height() * 0.42),
                Pos2::new(body.left() + body.width() * 0.62, body.bottom() - body.height() * 0.22),
                Pos2::new(body.left() + body.width() * 0.78, body.top() + body.height() * 0.52),
                Pos2::new(body.right(), body.bottom()),
            ];
            painter.add(Shape::line(mtn, line_stroke));
        }
        "Video" => {
            let c = body.center();
            let d = body.width().min(body.height()) * 0.36;
            let tri = vec![
                Pos2::new(c.x - d * 0.75, c.y - d),
                Pos2::new(c.x + d, c.y),
                Pos2::new(c.x - d * 0.75, c.y + d),
            ];
            painter.add(Shape::convex_polygon(tri, accent, Stroke::NONE));
        }
        "Audio" => {
            let bars = [0.45f32, 0.90, 0.60];
            for (idx, h_frac) in bars.iter().enumerate() {
                let x = body.left() + body.width() * (0.20 + idx as f32 * 0.30);
                let top_y = body.bottom() - body.height() * *h_frac;
                painter.line_segment([Pos2::new(x, body.bottom()), Pos2::new(x, top_y)], line_stroke);
            }
        }
        "Archive" => {
            let cx = body.center().x;
            for step in 0..3 {
                let y = body.top() + body.height() * (0.16 + step as f32 * 0.30);
                let dx = if step % 2 == 0 { -2.0 } else { 0.0 };
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(cx + dx, y), Vec2::new(2.2, 2.0)),
                    CornerRadius::ZERO,
                    accent,
                );
            }
        }
        "Installer" => {
            let cx = body.center().x;
            let top = body.top() + body.height() * 0.12;
            let bot = body.bottom() - body.height() * 0.15;
            let w = body.width() * 0.28;
            painter.line_segment([Pos2::new(cx, top), Pos2::new(cx, bot)], line_stroke);
            painter.line_segment([Pos2::new(cx - w, bot - w), Pos2::new(cx, bot)], line_stroke);
            painter.line_segment([Pos2::new(cx + w, bot - w), Pos2::new(cx, bot)], line_stroke);
        }
        "Application" => {
            let sq = (body.width().min(body.height()) * 0.34).max(2.0);
            let gap = sq * 0.4;
            let cx = body.center().x;
            let cy = body.center().y;
            for dx in [-1.0f32, 1.0] {
                for dy in [-1.0f32, 1.0] {
                    let center = Pos2::new(cx + dx * (sq * 0.5 + gap * 0.4), cy + dy * (sq * 0.5 + gap * 0.4));
                    painter.rect_filled(
                        Rect::from_center_size(center, Vec2::splat(sq)),
                        CornerRadius::same(1),
                        accent,
                    );
                }
            }
        }
        "Code" => {
            let y1 = body.top() + body.height() * 0.22;
            let y2 = body.top() + body.height() * 0.54;
            let y3 = body.top() + body.height() * 0.86;
            painter.line_segment(
                [Pos2::new(body.left(), y1), Pos2::new(body.left() + body.width() * 0.65, y1)],
                line_stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(body.left() + body.width() * 0.22, y2),
                    Pos2::new(body.right(), y2),
                ],
                line_stroke,
            );
            painter.line_segment(
                [Pos2::new(body.left(), y3), Pos2::new(body.left() + body.width() * 0.50, y3)],
                line_stroke,
            );
        }
        _ => {
            let y1 = body.top() + body.height() * 0.25;
            let y2 = body.top() + body.height() * 0.55;
            let y3 = body.top() + body.height() * 0.85;
            painter.line_segment([Pos2::new(body.left(), y1), Pos2::new(body.right(), y1)], line_stroke);
            painter.line_segment([Pos2::new(body.left(), y2), Pos2::new(body.right(), y2)], line_stroke);
            painter.line_segment(
                [Pos2::new(body.left(), y3), Pos2::new(body.right() - body.width() * 0.30, y3)],
                line_stroke,
            );
        }
    }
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
    draw_star_toggle(painter, rect, color, false);
}

pub fn draw_star_toggle(painter: &Painter, rect: Rect, color: Color32, filled: bool) {
    let c = rect.center();
    let r_outer = rect.width().min(rect.height()) * 0.42;
    let r_inner = r_outer * 0.45;
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { r_outer } else { r_inner };
        pts.push(Pos2::new(c.x + rad * angle.cos(), c.y + rad * angle.sin()));
    }
    if filled {
        let inner_pentagon = vec![pts[1], pts[3], pts[5], pts[7], pts[9]];
        painter.add(Shape::convex_polygon(inner_pentagon.clone(), color, Stroke::NONE));
        painter.add(Shape::closed_line(inner_pentagon, Stroke::new(1.0, color)));
        for i in (0..10).step_by(2) {
            let tri = vec![pts[(i + 9) % 10], pts[i], pts[(i + 1) % 10]];
            painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        painter.add(Shape::closed_line(pts, Stroke::new(1.0, color)));
    } else {
        painter.add(Shape::closed_line(pts, Stroke::new(1.4, color)));
    }
}

pub fn draw_sort_arrow(painter: &Painter, center: Pos2, ascending: bool, color: Color32) {
    let hw = 3.5;
    let hh = 2.5;
    let pts = if ascending {
        vec![
            Pos2::new(center.x, center.y - hh),
            Pos2::new(center.x + hw, center.y + hh),
            Pos2::new(center.x - hw, center.y + hh),
        ]
    } else {
        vec![
            Pos2::new(center.x - hw, center.y - hh),
            Pos2::new(center.x + hw, center.y - hh),
            Pos2::new(center.x, center.y + hh),
        ]
    };
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_standard_folder_icon(
    painter: &Painter,
    rect: Rect,
    p: &Palette,
    kind: FolderKind,
) {
    let col = p.text_secondary;
    let s = Stroke::new(1.4, col);
    let r = rect.shrink(1.5);
    match kind {
        FolderKind::Home => draw_home_icon(painter, rect, p.accent),
        FolderKind::Desktop => {
            let scr = Rect::from_min_max(
                r.min,
                Pos2::new(r.right(), r.bottom() - r.height() * 0.25),
            );
            painter.rect_stroke(scr, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            let cx = r.center().x;
            painter.line_segment(
                [Pos2::new(cx, scr.bottom()), Pos2::new(cx, r.bottom())],
                s,
            );
            painter.line_segment(
                [
                    Pos2::new(cx - r.width() * 0.25, r.bottom()),
                    Pos2::new(cx + r.width() * 0.25, r.bottom()),
                ],
                s,
            );
        }
        FolderKind::Downloads => {
            let cx = r.center().x;
            painter.line_segment(
                [Pos2::new(cx, r.top() + 1.0), Pos2::new(cx, r.bottom() - 3.5)],
                s,
            );
            painter.line_segment(
                [Pos2::new(cx - 3.5, r.bottom() - 6.5), Pos2::new(cx, r.bottom() - 3.5)],
                s,
            );
            painter.line_segment(
                [Pos2::new(cx + 3.5, r.bottom() - 6.5), Pos2::new(cx, r.bottom() - 3.5)],
                s,
            );
            painter.line_segment(
                [Pos2::new(r.left() + 1.5, r.bottom() - 1.0), Pos2::new(r.right() - 1.5, r.bottom() - 1.0)],
                s,
            );
        }
        FolderKind::Documents => {
            let doc = r.shrink2(Vec2::new(1.5, 0.5));
            painter.rect_stroke(doc, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            let l = doc.left() + 3.0;
            let ri = doc.right() - 3.0;
            painter.line_segment([Pos2::new(l, doc.top() + 4.5), Pos2::new(ri, doc.top() + 4.5)], s);
            painter.line_segment([Pos2::new(l, doc.center().y), Pos2::new(ri, doc.center().y)], s);
            painter.line_segment(
                [Pos2::new(l, doc.bottom() - 3.5), Pos2::new(ri - 2.0, doc.bottom() - 3.5)],
                s,
            );
        }
        FolderKind::Pictures => {
            painter.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            painter.circle_filled(Pos2::new(r.left() + 4.0, r.top() + 4.0), 1.3, col);
            let pts = vec![
                Pos2::new(r.left() + 1.5, r.bottom() - 2.0),
                Pos2::new(r.center().x - 1.0, r.center().y + 0.5),
                Pos2::new(r.center().x + 1.5, r.bottom() - 3.0),
                Pos2::new(r.right() - 2.5, r.center().y),
                Pos2::new(r.right() - 1.5, r.bottom() - 2.0),
            ];
            painter.add(Shape::line(pts, s));
        }
        FolderKind::Videos => {
            painter.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
            let c = r.center();
            let d = r.width().min(r.height()) * 0.24;
            let tri = vec![
                Pos2::new(c.x - d * 0.6, c.y - d),
                Pos2::new(c.x + d * 0.9, c.y),
                Pos2::new(c.x - d * 0.6, c.y + d),
            ];
            painter.add(Shape::convex_polygon(tri, col, Stroke::NONE));
        }
        FolderKind::Music => {
            let x1 = r.left() + r.width() * 0.36;
            let x2 = r.right() - r.width() * 0.18;
            let top = r.top() + 1.5;
            let bot1 = r.bottom() - 2.5;
            let bot2 = r.bottom() - 3.5;
            painter.line_segment([Pos2::new(x1, top + 1.5), Pos2::new(x2, top)], s);
            painter.line_segment([Pos2::new(x1, top + 1.5), Pos2::new(x1, bot1)], s);
            painter.line_segment([Pos2::new(x2, top), Pos2::new(x2, bot2)], s);
            painter.circle_filled(Pos2::new(x1 - 1.6, bot1), 2.1, col);
            painter.circle_filled(Pos2::new(x2 - 1.6, bot2), 2.1, col);
        }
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

pub fn draw_play_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let d = rect.width().min(rect.height()) * 0.34;
    let tri = vec![
        Pos2::new(c.x - d * 0.65, c.y - d),
        Pos2::new(c.x + d * 0.95, c.y),
        Pos2::new(c.x - d * 0.65, c.y + d),
    ];
    painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
}

pub fn draw_pause_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let h = rect.height() * 0.60;
    let w = (rect.width() * 0.16).max(2.2);
    let gap = w * 1.1;
    let left = Rect::from_center_size(Pos2::new(c.x - gap, c.y), Vec2::new(w, h));
    let right = Rect::from_center_size(Pos2::new(c.x + gap, c.y), Vec2::new(w, h));
    painter.rect_filled(left, CornerRadius::same(1), color);
    painter.rect_filled(right, CornerRadius::same(1), color);
}

pub fn draw_volume_icon(painter: &Painter, rect: Rect, color: Color32, muted: bool) {
    let c = rect.center();
    let h = rect.height() * 0.56;
    let w = rect.width() * 0.56;
    let box_rect = Rect::from_min_max(
        Pos2::new(c.x - w * 0.5, c.y - h * 0.28),
        Pos2::new(c.x - w * 0.15, c.y + h * 0.28),
    );
    painter.rect_filled(box_rect, CornerRadius::same(1), color);
    let cone = vec![
        Pos2::new(c.x - w * 0.18, c.y - h * 0.28),
        Pos2::new(c.x + w * 0.20, c.y - h * 0.54),
        Pos2::new(c.x + w * 0.20, c.y + h * 0.54),
        Pos2::new(c.x - w * 0.18, c.y + h * 0.28),
    ];
    painter.add(Shape::convex_polygon(cone, color, Stroke::NONE));
    if muted {
        let s = Stroke::new(1.6, Color32::from_rgb(225, 86, 86));
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.30, c.y - h * 0.28),
                Pos2::new(c.x + w * 0.62, c.y + h * 0.28),
            ],
            s,
        );
        painter.line_segment(
            [
                Pos2::new(c.x + w * 0.62, c.y - h * 0.28),
                Pos2::new(c.x + w * 0.30, c.y + h * 0.28),
            ],
            s,
        );
    } else {
        let s = Stroke::new(1.4, color);
        let arc_x = c.x + w * 0.38;
        painter.line_segment(
            [Pos2::new(arc_x, c.y - h * 0.26), Pos2::new(arc_x, c.y + h * 0.26)],
            s,
        );
        let arc2_x = c.x + w * 0.58;
        painter.line_segment(
            [Pos2::new(arc2_x, c.y - h * 0.42), Pos2::new(arc2_x, c.y + h * 0.42)],
            s,
        );
    }
}

pub fn draw_list_icon(painter: &Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.5);
    let s = Stroke::new(1.4, color);
    for row in 0..3 {
        let y = r.top() + r.height() * (0.2 + (row as f32) * 0.3);
        painter.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], s);
    }
}

pub fn draw_tiles_icon(painter: &Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.5);
    let s = Stroke::new(1.2, color);
    let cell = (r.width().min(r.height()) - 2.5) * 0.5;
    for dx in [0.0f32, cell + 2.5] {
        for dy in [0.0f32, cell + 2.5] {
            let box_r = Rect::from_min_size(r.min + Vec2::new(dx, dy), Vec2::splat(cell));
            painter.rect_stroke(box_r, CornerRadius::same(1), s, egui::StrokeKind::Inside);
        }
    }
}

pub fn draw_split_icon(painter: &Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.5);
    let s = Stroke::new(1.3, color);
    painter.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
    let cx = r.center().x;
    painter.line_segment([Pos2::new(cx, r.top() + 1.0), Pos2::new(cx, r.bottom() - 1.0)], s);
}

pub fn draw_preview_icon(painter: &Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.5);
    let s = Stroke::new(1.3, color);
    painter.rect_stroke(r, CornerRadius::same(2), s, egui::StrokeKind::Inside);
    let div_x = r.left() + r.width() * 0.60;
    painter.line_segment(
        [Pos2::new(div_x, r.top() + 1.0), Pos2::new(div_x, r.bottom() - 1.0)],
        s,
    );
}

pub fn draw_gear_icon(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let rad = rect.width().min(rect.height()) * 0.28;
    let s = Stroke::new(1.4, color);
    painter.circle_stroke(c, rad, s);
    for i in 0..8 {
        let a = (i as f32) * std::f32::consts::FRAC_PI_4;
        let p0 = Pos2::new(c.x + (rad + 0.8) * a.cos(), c.y + (rad + 0.8) * a.sin());
        let p1 = Pos2::new(c.x + (rad + 2.4) * a.cos(), c.y + (rad + 2.4) * a.sin());
        painter.line_segment([p0, p1], s);
    }
}

pub fn draw_chevron_right(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let d = rect.width().min(rect.height()) * 0.28;
    let s = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(c.x - d * 0.4, c.y - d), Pos2::new(c.x + d * 0.6, c.y)], s);
    painter.line_segment([Pos2::new(c.x + d * 0.6, c.y), Pos2::new(c.x - d * 0.4, c.y + d)], s);
}

pub fn draw_shelf_icon(painter: &Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.5);
    let s = Stroke::new(1.3, color);
    let tray_top = r.center().y;
    let pts = vec![
        Pos2::new(r.left(), tray_top),
        Pos2::new(r.left() + r.width() * 0.16, r.bottom()),
        Pos2::new(r.right() - r.width() * 0.16, r.bottom()),
        Pos2::new(r.right(), tray_top),
    ];
    painter.add(Shape::line(pts, s));
    let cx = r.center().x;
    painter.line_segment(
        [Pos2::new(cx, r.top() + 1.0), Pos2::new(cx, r.bottom() - 3.5)],
        s,
    );
    painter.line_segment(
        [Pos2::new(cx - 3.0, r.bottom() - 6.5), Pos2::new(cx, r.bottom() - 3.5)],
        s,
    );
    painter.line_segment(
        [Pos2::new(cx + 3.0, r.bottom() - 6.5), Pos2::new(cx, r.bottom() - 3.5)],
        s,
    );
}
