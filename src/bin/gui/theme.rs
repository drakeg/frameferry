//! FrameFerry look: blue accent, rounded cards, roomier spacing; follows the system light/dark mode.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, RichText, Stroke, TextStyle, Vec2,
};

pub const ACCENT: Color32 = Color32::from_rgb(47, 123, 246);
pub const GREEN: Color32 = Color32::from_rgb(52, 168, 83);
pub const PURPLE: Color32 = Color32::from_rgb(142, 95, 230);
pub const RED: Color32 = Color32::from_rgb(226, 72, 72);
pub const AMBER: Color32 = Color32::from_rgb(222, 150, 30);

pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(20.0));
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(12.5));
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.combo_width = 230.0;

        let v = &mut s.visuals;
        let dark = v.dark_mode;
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = ACCENT;
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        let (panel, window, faint, extreme, idle, hover, line) = if dark {
            (
                Color32::from_rgb(24, 25, 28),
                Color32::from_rgb(32, 33, 37),
                Color32::from_rgb(34, 36, 40),
                Color32::from_rgb(18, 19, 21),
                Color32::from_rgb(46, 48, 54),
                Color32::from_rgb(58, 61, 68),
                Color32::from_rgb(50, 52, 58),
            )
        } else {
            (
                Color32::from_rgb(244, 245, 248),
                Color32::WHITE,
                Color32::WHITE,
                Color32::from_rgb(250, 250, 252),
                Color32::from_rgb(230, 232, 237),
                Color32::from_rgb(218, 222, 229),
                Color32::from_rgb(220, 223, 229),
            )
        };
        v.panel_fill = panel;
        v.window_fill = window;
        v.faint_bg_color = faint;
        v.extreme_bg_color = extreme;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
        v.widgets.inactive.bg_fill = idle;
        v.widgets.inactive.weak_bg_fill = idle;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.widgets.hovered.bg_fill = hover;
        v.widgets.hovered.weak_bg_fill = hover;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.6));
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(8);
        }
    });
}

/// A rounded card on the panel background.
pub fn card(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

/// Small uppercase section title.
pub fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).small().strong().weak());
}

/// Accent-filled primary button.
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(text.to_string())
            .color(Color32::WHITE)
            .strong(),
    )
    .fill(ACCENT)
    .corner_radius(CornerRadius::same(8))
}

/// Coloured status/kind badge.
pub fn pill(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    // sized to its text, not to the row it sits in
    let text = RichText::new(text).small().strong().color(color);
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Small,
    );
    let pad = Vec2::new(8.0, 3.0);
    let (rect, response) = ui.allocate_exact_size(galley.size() + 2.0 * pad, egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(10), color.gamma_multiply(0.16));
    p.galley(rect.min + pad, galley, color);
    response
}

/// The little app mark drawn in the header.
pub fn logo(ui: &mut egui::Ui) {
    logo_sized(ui, 36.0);
}

/// The app mark at any size (drawn, so it never depends on font glyphs).
pub fn logo_sized(ui: &mut egui::Ui, size: f32) {
    let k = size / 36.0;
    let w = Color32::WHITE;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same((9.0 * k) as u8), ACCENT);
    // film frame with sprocket holes and a forward arrow
    let inner = rect.shrink(8.0 * k);
    let r2 = CornerRadius::same((2.0 * k) as u8);
    p.rect_stroke(inner, r2, Stroke::new(1.6 * k, w), egui::StrokeKind::Inside);
    for i in 0..3 {
        let y = inner.top() + (3.0 + i as f32 * 6.0) * k;
        p.circle_filled(egui::pos2(inner.left() + 3.0 * k, y), k, w);
        p.circle_filled(egui::pos2(inner.right() - 3.0 * k, y), k, w);
    }
    let c = inner.center();
    let pts = vec![
        egui::pos2(c.x - 3.0 * k, c.y - 4.5 * k),
        egui::pos2(c.x + 4.5 * k, c.y),
        egui::pos2(c.x - 3.0 * k, c.y + 4.5 * k),
    ];
    p.add(egui::Shape::convex_polygon(pts, w, Stroke::NONE));
}
