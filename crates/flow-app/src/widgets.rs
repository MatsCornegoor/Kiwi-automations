//! Theme and small shared widgets.

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};
use flow_core::db::RunStatus;

pub const ACCENT: Color32 = Color32::from_rgb(91, 91, 214);
pub const OK: Color32 = Color32::from_rgb(38, 166, 104);
pub const ERR: Color32 = Color32::from_rgb(220, 72, 66);
pub const WARN: Color32 = Color32::from_rgb(214, 154, 30);
pub const RUN: Color32 = Color32::from_rgb(70, 130, 240);

pub fn apply_theme(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.hyperlink_color = ACCENT;
        let r = CornerRadius::same(7);
        style.visuals.widgets.noninteractive.corner_radius = r;
        style.visuals.widgets.inactive.corner_radius = r;
        style.visuals.widgets.hovered.corner_radius = r;
        style.visuals.widgets.active.corner_radius = r;
        style.visuals.widgets.open.corner_radius = r;
        style.visuals.window_corner_radius = CornerRadius::same(10);
        for (_, font) in style.text_styles.iter_mut() {
            font.size *= 1.06;
        }
    });
}

pub fn status_color(s: RunStatus) -> Color32 {
    match s {
        RunStatus::Succeeded => OK,
        RunStatus::Failed => ERR,
        RunStatus::Skipped => Color32::GRAY,
        RunStatus::Running | RunStatus::Queued => RUN,
    }
}

/// A coloured dot + label.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    Frame::new()
        .fill(color.gamma_multiply(0.16))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin { left: 8, right: 9, top: 2, bottom: 2 })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.5, color);
                ui.label(RichText::new(text).small().strong().color(color));
            })
        })
        .response
}

pub fn status_pill(ui: &mut Ui, s: RunStatus) -> egui::Response {
    pill(ui, s.as_str(), status_color(s))
}

pub fn chip(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin { left: 6, right: 6, top: 1, bottom: 1 })
        .show(ui, |ui| {
            ui.label(RichText::new(text).small());
        });
}

pub fn chips(ui: &mut Ui, items: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if items.is_empty() {
            ui.weak("–");
        }
        for i in items {
            chip(ui, i);
        }
    });
}

/// A bordered card.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(ui.visuals().extreme_bg_color.gamma_multiply(0.35))
        .stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.label(RichText::new(title).size(22.0).strong());
    if let Some(s) = subtitle {
        ui.weak(s);
    }
    ui.add_space(6.0);
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
}

/// Label column for forms.
pub fn field_label(ui: &mut Ui, text: &str, help: Option<&str>) {
    let r = ui.label(RichText::new(text).strong());
    if let Some(h) = help {
        r.on_hover_text(h);
    }
}

pub fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(ACCENT))
}

pub fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(ERR)))
}

pub fn ago(t: chrono::DateTime<chrono::Local>) -> String {
    let d = (chrono::Local::now() - t).num_seconds();
    if d < 0 {
        let f = -d;
        return if f < 90 {
            format!("in {f}s")
        } else if f < 5400 {
            format!("in {}m", f / 60)
        } else if f < 129_600 {
            format!("in {}h", f / 3600)
        } else {
            format!("in {}d", f / 86400)
        };
    }
    if d < 60 {
        "just now".into()
    } else if d < 3600 {
        format!("{}m ago", d / 60)
    } else if d < 86400 {
        format!("{}h ago", d / 3600)
    } else {
        format!("{}d ago", d / 86400)
    }
}

pub fn when(t: chrono::DateTime<chrono::Local>) -> String {
    t.format("%a %d %b %H:%M").to_string()
}

pub fn duration(run: &flow_core::db::Run) -> String {
    let Some(s) = run.started_at else { return "–".into() };
    let end = run.finished_at.unwrap_or_else(chrono::Local::now);
    let secs = (end - s).num_seconds().max(0);
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

pub fn cost(c: Option<f64>) -> String {
    c.map(|c| format!("${c:.2}")).unwrap_or_else(|| "–".into())
}

/// Multi-line text field holding one entry per line.
pub fn lines_edit(ui: &mut Ui, text: &mut String, hint: &str, rows: usize) -> egui::Response {
    ui.add(egui::TextEdit::multiline(text).hint_text(hint).desired_rows(rows).desired_width(f32::INFINITY).code_editor())
}

pub fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

/// iOS-style switch (from the egui demo).
pub fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = ui.spacing().interact_size.y * egui::vec2(1.7, 0.85);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = 0.5 * rect.height();
        let bg = if *on { ACCENT } else { ui.visuals().widgets.inactive.bg_fill };
        ui.painter().rect_filled(rect, radius, bg);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), 0.78 * radius, Color32::WHITE);
    }
    response
}
