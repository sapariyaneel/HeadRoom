//! Visual design: color tokens, type scale, and the few custom widgets the UI uses.

use eframe::egui::{
    self, epaint::PathShape, Align, Align2, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Layout, Margin, Pos2, Rect, Response, RichText, Rounding, Sense, Shadow, Stroke, TextStyle, Ui, Vec2,
    WidgetInfo, WidgetType,
};

// Color tokens: charcoal black and white. White is the only accent; amber/red are kept
// solely as memory-pressure signals.
pub const BG: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub const SURFACE: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const RAISED: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2A);
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const BORDER: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2C);
pub const TEXT: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF5);
pub const MUTED: Color32 = Color32::from_rgb(0xA3, 0xA3, 0xA3);
pub const ACCENT: Color32 = Color32::from_rgb(0xFA, 0xFA, 0xFA);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xE0, 0xE0, 0xE0);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(0xC8, 0xC8, 0xC8);
/// Progress fill, slider trail and selected chips.
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub const WARNING: Color32 = Color32::from_rgb(0xE0, 0xA5, 0x26);
pub const DANGER: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);

// Spacing (4px scale) and radii.
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_6: f32 = 24.0;
const RADIUS_CONTROL: f32 = 8.0;
const RADIUS_CARD: f32 = 12.0;

const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Name(SEMIBOLD.into()))),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    // App text is not document text: no selection highlight on click/drag.
    style.interaction.selectable_labels = false;
    style.spacing.item_spacing = Vec2::new(SPACE_2, SPACE_2);
    style.spacing.button_padding = Vec2::new(SPACE_3, 6.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.window_margin = Margin::same(SPACE_4);
    style.spacing.menu_margin = Margin::same(SPACE_2);
    // Solid thin scrollbar that takes its own space instead of covering card edges.
    style.spacing.scroll = egui::style::ScrollStyle { bar_width: 6.0, ..egui::style::ScrollStyle::solid() };

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = BG;
    v.faint_bg_color = SURFACE;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.window_rounding = Rounding::same(RADIUS_CARD);
    v.menu_rounding = Rounding::same(RADIUS_CONTROL);
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_HOVER);
    v.slider_trailing_fill = true;
    v.interact_cursor = Some(CursorIcon::PointingHand);
    v.override_text_color = None;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    for state in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        state.rounding = Rounding::same(RADIUS_CONTROL);
        state.expansion = 0.0;
        state.fg_stroke = Stroke::new(1.0_f32, TEXT);
    }
    w.inactive.bg_fill = RAISED;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::NONE;
    w.hovered.bg_fill = RAISED_HOVER;
    w.hovered.weak_bg_fill = RAISED_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.active.bg_fill = RAISED_HOVER;
    w.active.weak_bg_fill = RAISED_HOVER;
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.open.bg_fill = RAISED;
    w.open.weak_bg_fill = RAISED;
    ctx.set_style(style);
}

/// Segoe UI (the Windows UI font) when available, egui's built-in fonts otherwise.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
    let regular = std::fs::read(dir.join("segoeui.ttf")).ok();
    let semibold = std::fs::read(dir.join("seguisb.ttf")).ok();

    let mut proportional = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(bytes) = regular {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(bytes));
        proportional.insert(0, "segoe".into());
        fonts.families.insert(FontFamily::Proportional, proportional.clone());
    }
    let mut semibold_family = proportional;
    if let Some(bytes) = semibold {
        fonts.font_data.insert("segoe-semibold".into(), FontData::from_owned(bytes));
        semibold_family.insert(0, "segoe-semibold".into());
    }
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), semibold_family);
    ctx.set_fonts(fonts);
}

/// Rounded surface with a hairline border.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::none()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(RADIUS_CARD)
        .inner_margin(Margin::symmetric(SPACE_4, SPACE_3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.add_space(SPACE_3);
    ui.label(RichText::new(text).font(semibold(13.0)).color(MUTED));
    ui.add_space(SPACE_1);
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

/// Label on the left, control on the right, fixed row height.
pub fn row(ui: &mut Ui, label: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

/// Row with a switch; returns true when toggled.
pub fn toggle_row(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let mut changed = false;
    row(ui, label, |ui| changed = toggle(ui, on, label).changed());
    changed
}

/// iOS-style switch. Keyboard: Tab to focus, Space/Enter to flip.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let size = Vec2::new(36.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *on, label));

    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = rect.height() / 2.0;
        let track = lerp_color(RAISED_HOVER, ACCENT, t);
        let track = if enabled { track } else { track.gamma_multiply(0.4) };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, track);
        let x = egui::lerp(rect.left() + radius..=rect.right() - radius, t);
        // Knob flips dark on the white "on" track so it stays visible.
        let knob = if enabled { lerp_color(MUTED, ON_ACCENT, t) } else { RAISED };
        painter.circle_filled(Pos2::new(x, rect.center().y), radius - 3.0, knob);
        if response.has_focus() {
            painter.rect_stroke(rect.expand(3.0), radius + 3.0, Stroke::new(2.0_f32, ACCENT_HOVER));
        }
    }
    response
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Full-width filled accent button.
/// Title bar button drawn with lines: minimize (a dash) or close (a cross, red on hover).
pub fn window_button(ui: &mut Ui, close: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    let active = response.hovered() || response.has_focus();
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, RADIUS_CONTROL, if close { DANGER } else { RAISED_HOVER });
    }
    let stroke = Stroke::new(1.5_f32, if active { TEXT } else { MUTED });
    let (c, r) = (rect.center(), 5.0);
    if close {
        painter.line_segment([c + Vec2::new(-r, -r), c + Vec2::new(r, r)], stroke);
        painter.line_segment([c + Vec2::new(r, -r), c + Vec2::new(-r, r)], stroke);
    } else {
        painter.line_segment([c + Vec2::new(-r, 0.0), c + Vec2::new(r, 0.0)], stroke);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let size = Vec2::new(ui.available_width(), 48.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, text));
    let fill = if !enabled {
        RAISED
    } else if response.is_pointer_button_down_on() {
        ACCENT_PRESSED
    } else if response.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, RADIUS_CONTROL + 2.0, fill);
    painter.text(rect.center(), Align2::CENTER_CENTER, text, semibold(16.0), if enabled { ON_ACCENT } else { MUTED });
    if response.has_focus() {
        painter.rect_stroke(rect.expand(2.0), RADIUS_CONTROL + 4.0, Stroke::new(2.0_f32, ACCENT_HOVER));
    }
    if !enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
    }
    response
}

/// Same footprint as the primary button, showing progress while optimizing.
pub fn progress_button(ui: &mut Ui, fraction: f32, text: &str, counter: &str) {
    let size = Vec2::new(ui.available_width(), 48.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, text));
    let fraction = ui.ctx().animate_value_with_time(response.id, fraction.clamp(0.0, 1.0), 0.25);
    let painter = ui.painter();
    painter.rect_filled(rect, RADIUS_CONTROL + 2.0, RAISED);
    let filled = Rect::from_min_size(rect.min, Vec2::new(rect.width() * fraction, rect.height()));
    painter.rect_filled(filled, RADIUS_CONTROL + 2.0, ACCENT_SOFT);

    // Moving sweep: shows the app is working even while a single Windows call takes seconds.
    let time = ui.input(|i| i.time) as f32;
    let band = rect.width() * 0.3;
    let x = rect.left() - band + ((time * 0.7).fract()) * (rect.width() + band);
    let sweep = Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(x + band, rect.bottom()));
    painter.with_clip_rect(rect).rect_filled(sweep, 0.0, Color32::from_white_alpha(18));
    // Only drawn while optimizing, so continuous repaint stops as soon as it finishes.
    ui.ctx().request_repaint();

    let inner = rect.shrink2(Vec2::new(SPACE_4, 0.0));
    painter.text(inner.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(14.0), TEXT);
    painter.text(inner.right_center(), Align2::RIGHT_CENTER, counter, FontId::proportional(13.0), MUTED);
}

/// Thin rounded usage bar.
pub fn bar(ui: &mut Ui, fraction: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, RAISED);
    let width = (rect.width() * fraction.clamp(0.0, 1.0)).max(6.0);
    painter.rect_filled(Rect::from_min_size(rect.min, Vec2::new(width, rect.height())), 3.0, color);
}

/// Ring gauge with the percentage in the middle.
pub fn gauge(ui: &mut Ui, percentage: u32, color: Color32, caption: &str, diameter: f32) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, format!("{percentage}% {caption}")));
    // Not animated: memory refreshes every 5 s and animating each tick kept the GPU busy.
    let fraction = percentage.min(100) as f32 / 100.0;
    let painter = ui.painter();
    let width = 10.0_f32;
    let radius = diameter / 2.0 - width / 2.0;
    let center = rect.center();
    painter.circle_stroke(center, radius, Stroke::new(width, RAISED));
    if fraction > 0.0 {
        let start = -std::f32::consts::FRAC_PI_2;
        let segments = (fraction * 96.0).ceil().max(2.0) as usize;
        let points: Vec<Pos2> = (0..=segments)
            .map(|i| {
                let angle = start + std::f32::consts::TAU * fraction * i as f32 / segments as f32;
                center + radius * Vec2::angled(angle)
            })
            .collect();
        painter.add(PathShape::line(points, Stroke::new(width, color)));
    }
    painter.text(center - Vec2::new(0.0, 8.0), Align2::CENTER_CENTER, format!("{percentage}%"), semibold(30.0), TEXT);
    painter.text(center + Vec2::new(0.0, 18.0), Align2::CENTER_CENTER, caption, FontId::proportional(12.0), MUTED);
}

/// Dims everything behind a modal; returns true when the backdrop is clicked.
pub fn backdrop(ctx: &egui::Context) -> bool {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("modal-backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(160));
            response.clicked()
        })
        .inner
}

pub fn usage_color(used_percentage: u32, warning_level: u32, danger_level: u32) -> Color32 {
    if used_percentage >= danger_level {
        DANGER
    } else if used_percentage >= warning_level {
        WARNING
    } else {
        ACCENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let channel = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_meets_wcag_contrast() {
        assert!(contrast(TEXT, SURFACE) >= 4.5);
        assert!(contrast(MUTED, SURFACE) >= 4.5);
        assert!(contrast(MUTED, BG) >= 4.5);
        assert!(contrast(ON_ACCENT, ACCENT) >= 4.5);
        assert!(contrast(TEXT, RAISED) >= 4.5);
        assert!(contrast(TEXT, ACCENT_SOFT) >= 4.5);
    }

    #[test]
    fn usage_levels() {
        assert_eq!(usage_color(50, 80, 90), ACCENT);
        assert_eq!(usage_color(85, 80, 90), WARNING);
        assert_eq!(usage_color(95, 80, 90), DANGER);
    }
}
