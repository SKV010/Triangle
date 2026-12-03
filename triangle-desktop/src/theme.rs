use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, Vec2};

// Prototype palette (matching Assets/Triangle.png)
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x0F);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x0F);
pub const BG_TOPBAR: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x0F);
pub const BG_CARD: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
pub const BORDER_CARD_HOVER: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2E);
pub const DIVIDER: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);

pub const SHARING_GREEN: Color32 = Color32::from_rgb(0x1B, 0x7A, 0x2B);
pub const SHARING_GREEN_HOVER: Color32 = Color32::from_rgb(0x22, 0x96, 0x35);
pub const SHARING_OFF_BG: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
pub const SHARING_OFF_HOVER: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2E);
pub const ONLINE_GREEN: Color32 = Color32::from_rgb(0x34, 0xD0, 0x58);

// Shared surface/control tokens used by players and modals
pub const BG_SURFACE: Color32 = BG_SIDEBAR;
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
pub const BG_HOVER_STRONG: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3A);
pub const BG_INPUT: Color32 = BG_CARD;

pub const ACCENT_RED: Color32 = Color32::from_rgb(0x22, 0x96, 0x35);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xE8);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA0, 0xA0, 0xA0);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6C, 0x6C, 0x6C);

pub const CHIP_ACTIVE_BG: Color32 = Color32::from_rgb(0xE8, 0xE8, 0xE8);
pub const CHIP_ACTIVE_FG: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
pub const ERROR_RED: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x6B);

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = (f32::from(a.r()) + (f32::from(b.r()) - f32::from(a.r())) * t).round() as u8;
    let g = (f32::from(a.g()) + (f32::from(b.g()) - f32::from(a.g())) * t).round() as u8;
    let bl = (f32::from(a.b()) + (f32::from(b.b()) - f32::from(a.b())) * t).round() as u8;
    let al = (f32::from(a.a()) + (f32::from(b.a()) - f32::from(a.a())) * t).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, bl, al)
}

pub fn apply_triangle_dark_visuals(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 28.0;

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_CANVAS;
    visuals.faint_bg_color = BG_CARD;
    visuals.extreme_bg_color = BG_CANVAS;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0, DIVIDER);
    visuals.menu_corner_radius = CornerRadius::same(8);

    visuals.widgets.noninteractive.bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = BG_HOVER;
    visuals.widgets.inactive.weak_bg_fill = BG_HOVER;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = BG_HOVER_STRONG;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER_STRONG;
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x45, 0x45, 0x45);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x45, 0x45, 0x45);
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.selection.bg_fill = SHARING_GREEN;
    visuals.selection.stroke = Stroke::new(1.0, TEXT_PRIMARY);

    style.visuals = visuals;
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// Draws a smoothly rotating accordion chevron (`>` when 0.0, `v` when 1.0).
pub fn draw_chevron_icon(
    painter: &egui::Painter,
    center: Pos2,
    expanded_t: f32,
    color: Color32,
) {
    let angle = expanded_t * std::f32::consts::FRAC_PI_2;
    let (sin_a, cos_a) = angle.sin_cos();
    let rotate = |p: Vec2| -> Pos2 {
        Pos2::new(
            center.x + p.x * cos_a - p.y * sin_a,
            center.y + p.x * sin_a + p.y * cos_a,
        )
    };
    let p1 = rotate(Vec2::new(-2.0, -4.0));
    let p2 = rotate(Vec2::new(2.5, 0.0));
    let p3 = rotate(Vec2::new(-2.0, 4.0));
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([p1, p2], stroke);
    painter.line_segment([p2, p3], stroke);
}

/// Draws a smoothly rotating circular sync/refresh icon.
pub fn draw_sync_ring_icon(
    painter: &egui::Painter,
    center: Pos2,
    angle_rad: f32,
    color: Color32,
) {
    let stroke = Stroke::new(1.5, color);
    let r = 7.0;
    for arc_idx in 0..2 {
        let base = angle_rad + (arc_idx as f32) * std::f32::consts::PI;
        let pts: Vec<Pos2> = (0..=8)
            .map(|i| {
                let t = base + (i as f32 / 8.0) * (std::f32::consts::PI * 0.72);
                Pos2::new(center.x + r * t.cos(), center.y + r * t.sin())
            })
            .collect();
        for pair in pts.windows(2) {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
        if let Some(&end) = pts.last() {
            let end_angle = base + std::f32::consts::PI * 0.72;
            let tangent = Vec2::new(-end_angle.sin(), end_angle.cos());
            let normal = Vec2::new(end_angle.cos(), end_angle.sin());
            painter.line_segment([end, end - tangent * 3.2 + normal * 1.8], stroke);
            painter.line_segment([end, end - tangent * 2.5 - normal * 2.4], stroke);
        }
    }
}

pub fn draw_settings_icon(painter: &egui::Painter, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    painter.circle_stroke(center, 4.0, stroke);
    for i in 0..6 {
        let angle = (i as f32) * std::f32::consts::PI / 3.0;
        let inner = Pos2::new(center.x + 4.5 * angle.cos(), center.y + 4.5 * angle.sin());
        let outer = Pos2::new(center.x + 6.8 * angle.cos(), center.y + 6.8 * angle.sin());
        painter.line_segment([inner, outer], Stroke::new(1.8, color));
    }
}

pub fn draw_video_thumbnail_icon(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let circle_r = size * 0.5;
    painter.circle_filled(center, circle_r, Color32::from_rgb(0x20, 0x20, 0x20));
    painter.circle_stroke(center, circle_r, Stroke::new(1.2, Color32::from_rgb(0x38, 0x38, 0x38)));
    let dx = circle_r * 0.34;
    let dy = circle_r * 0.42;
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x - dx * 0.7, center.y - dy),
            Pos2::new(center.x + dx * 1.2, center.y),
            Pos2::new(center.x - dx * 0.7, center.y + dy),
        ],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_play_icon(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let r = size * 0.5;
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x - r * 0.65, center.y - r * 0.85),
            Pos2::new(center.x + r * 0.95, center.y),
            Pos2::new(center.x - r * 0.65, center.y + r * 0.85),
        ],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_pause_icon(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let w = size * 0.24;
    let h = size * 0.82;
    let gap = size * 0.18;
    let left = Rect::from_center_size(Pos2::new(center.x - gap - w * 0.5, center.y), Vec2::new(w, h));
    let right = Rect::from_center_size(Pos2::new(center.x + gap + w * 0.5, center.y), Vec2::new(w, h));
    painter.rect_filled(left, CornerRadius::same(1), color);
    painter.rect_filled(right, CornerRadius::same(1), color);
}

pub fn draw_volume_icon(painter: &egui::Painter, center: Pos2, muted: bool, color: Color32) {
    let body = Rect::from_center_size(Pos2::new(center.x - 4.5, center.y), Vec2::new(4.0, 6.0));
    painter.rect_filled(body, CornerRadius::same(1), color);
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(center.x - 3.0, center.y - 3.0),
            Pos2::new(center.x + 1.5, center.y - 6.5),
            Pos2::new(center.x + 1.5, center.y + 6.5),
            Pos2::new(center.x - 3.0, center.y + 3.0),
        ],
        color,
        Stroke::NONE,
    ));
    if muted {
        let s = Stroke::new(1.8, ERROR_RED);
        painter.line_segment(
            [
                Pos2::new(center.x + 3.5, center.y - 3.5),
                Pos2::new(center.x + 8.5, center.y + 3.5),
            ],
            s,
        );
        painter.line_segment(
            [
                Pos2::new(center.x + 8.5, center.y - 3.5),
                Pos2::new(center.x + 3.5, center.y + 3.5),
            ],
            s,
        );
    } else {
        let s = Stroke::new(1.5, color);
        painter.line_segment(
            [
                Pos2::new(center.x + 4.0, center.y - 3.0),
                Pos2::new(center.x + 5.5, center.y),
            ],
            s,
        );
        painter.line_segment(
            [
                Pos2::new(center.x + 5.5, center.y),
                Pos2::new(center.x + 4.0, center.y + 3.0),
            ],
            s,
        );
        painter.line_segment(
            [
                Pos2::new(center.x + 6.5, center.y - 5.2),
                Pos2::new(center.x + 8.5, center.y),
            ],
            s,
        );
        painter.line_segment(
            [
                Pos2::new(center.x + 8.5, center.y),
                Pos2::new(center.x + 6.5, center.y + 5.2),
            ],
            s,
        );
    }
}

pub fn draw_fullscreen_icon(painter: &egui::Painter, center: Pos2, is_fullscreen: bool, color: Color32) {
    let s = Stroke::new(1.7, color);
    let d = 6.5;
    let arm = 3.5;
    if !is_fullscreen {
        painter.line_segment([Pos2::new(center.x - d, center.y - d + arm), Pos2::new(center.x - d, center.y - d)], s);
        painter.line_segment([Pos2::new(center.x - d, center.y - d), Pos2::new(center.x - d + arm, center.y - d)], s);
        painter.line_segment([Pos2::new(center.x + d - arm, center.y - d), Pos2::new(center.x + d, center.y - d)], s);
        painter.line_segment([Pos2::new(center.x + d, center.y - d), Pos2::new(center.x + d, center.y - d + arm)], s);
        painter.line_segment([Pos2::new(center.x - d, center.y + d - arm), Pos2::new(center.x - d, center.y + d)], s);
        painter.line_segment([Pos2::new(center.x - d, center.y + d), Pos2::new(center.x - d + arm, center.y + d)], s);
        painter.line_segment([Pos2::new(center.x + d - arm, center.y + d), Pos2::new(center.x + d, center.y + d)], s);
        painter.line_segment([Pos2::new(center.x + d, center.y + d), Pos2::new(center.x + d, center.y + d - arm)], s);
    } else {
        let inner = 2.5;
        painter.line_segment([Pos2::new(center.x - d, center.y - inner), Pos2::new(center.x - inner, center.y - inner)], s);
        painter.line_segment([Pos2::new(center.x - inner, center.y - inner), Pos2::new(center.x - inner, center.y - d)], s);
        painter.line_segment([Pos2::new(center.x + inner, center.y - d), Pos2::new(center.x + inner, center.y - inner)], s);
        painter.line_segment([Pos2::new(center.x + inner, center.y - inner), Pos2::new(center.x + d, center.y - inner)], s);
        painter.line_segment([Pos2::new(center.x - d, center.y + inner), Pos2::new(center.x - inner, center.y + inner)], s);
        painter.line_segment([Pos2::new(center.x - inner, center.y + inner), Pos2::new(center.x - inner, center.y + d)], s);
        painter.line_segment([Pos2::new(center.x + inner, center.y + d), Pos2::new(center.x + inner, center.y + inner)], s);
        painter.line_segment([Pos2::new(center.x + inner, center.y + inner), Pos2::new(center.x + d, center.y + inner)], s);
    }
}
