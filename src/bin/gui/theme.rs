//! FrameFerry look: blue accent, rounded cards, roomier spacing; follows the system light/dark mode.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, RichText, Stroke, TextStyle, Vec2,
};

/// Dark enough for white text on it.
pub const ACCENT: Color32 = Color32::from_rgb(37, 99, 235);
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
        v.weak_text_color = Some(if dark {
            Color32::from_rgb(168, 172, 180)
        } else {
            Color32::from_rgb(88, 92, 100)
        });
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = if dark {
            Color32::from_rgb(120, 165, 255)
        } else {
            ACCENT
        };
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
        // the ring around the control that has the keyboard focus
        let ring = if dark {
            Color32::WHITE
        } else {
            Color32::from_rgb(20, 22, 26)
        };
        v.widgets.active.bg_stroke = Stroke::new(2.0, ring);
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

/// Small uppercase section title. Screen readers get it as a heading, in normal case.
pub fn section_title(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let r = ui.label(RichText::new(text.to_uppercase()).small().strong().weak());
    ui.ctx().accesskit_node_builder(r.id, |n| {
        n.set_role(egui::accesskit::Role::Heading);
        n.clear_value();
        n.set_label(text);
    });
    r
}

/// Contrast ratio of two opaque colors, from 1 to 21 (WCAG 2).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |c: Color32| {
        let c = egui::Rgba::from(c); // linear light
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// `color`, made darker or lighter until it can be read as small text on `back`.
pub fn readable(color: Color32, back: Color32) -> Color32 {
    let white = contrast(back, Color32::WHITE) > contrast(back, Color32::BLACK);
    let to = if white {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let steps = (0..=20).map(|n| mix(color, to, n as f32 / 20.0));
    steps
        .into_iter()
        .find(|c| contrast(*c, back) >= 4.6)
        .unwrap_or(to)
}

/// Color for error texts.
pub fn error(ui: &egui::Ui) -> Color32 {
    readable(RED, ui.visuals().panel_fill)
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
    let r = badge(ui, text, color, egui::Sense::hover());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    r
}

/// A badge that can be clicked, or used with the keyboard. `name` is for screen readers.
pub fn pill_button(ui: &mut egui::Ui, text: &str, name: &str, color: Color32) -> egui::Response {
    let r = badge(ui, text, color, egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32, sense: egui::Sense) -> egui::Response {
    let back = mix(ui.visuals().faint_bg_color, color.to_opaque(), 0.16);
    // sized to its text, not to the row it sits in
    let text = RichText::new(text)
        .small()
        .strong()
        .color(readable(color.to_opaque(), back));
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Small,
    );
    let pad = Vec2::new(8.0, 3.0);
    let (rect, response) = ui.allocate_exact_size(galley.size() + 2.0 * pad, sense);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(10), back);
    if response.has_focus() || (sense.senses_click() && response.hovered()) {
        let ring = ui.visuals().widgets.active.bg_stroke;
        p.rect_stroke(
            rect,
            CornerRadius::same(10),
            ring,
            egui::StrokeKind::Outside,
        );
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_readable() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.1);
        assert!(contrast(ACCENT, Color32::WHITE) >= 4.5);
        let ctx = egui::Context::default();
        apply(&ctx);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let v = &ctx.style_of(theme).visuals;
            for back in [
                v.panel_fill,
                v.window_fill,
                v.faint_bg_color,
                v.extreme_bg_color,
            ] {
                assert!(contrast(v.weak_text_color(), back) >= 4.5, "{theme:?}");
                assert!(contrast(v.hyperlink_color, back) >= 4.5, "{theme:?}");
            }
            for c in [ACCENT, GREEN, PURPLE, RED, AMBER] {
                let back = mix(v.faint_bg_color, c, 0.16);
                assert!(contrast(readable(c, back), back) >= 4.5, "{theme:?} {c:?}");
            }
        }
    }
}
