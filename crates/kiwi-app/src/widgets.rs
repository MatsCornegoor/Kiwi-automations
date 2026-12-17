//! shadcn/ui-style theme (zinc palette, light + dark, Geist) and widgets.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, Frame, Margin, RichText, Shadow, Stroke, Ui};
use kiwi_core::db::RunStatus;

pub const OK: Color32 = Color32::from_rgb(22, 163, 74);
pub const ERR: Color32 = Color32::from_rgb(220, 38, 38);
pub const WARN: Color32 = Color32::from_rgb(217, 119, 6);
pub const RUN: Color32 = Color32::from_rgb(59, 130, 246);

/// Design tokens (shadcn "zinc").
#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub fg: Color32,
    pub card: Color32,
    pub muted: Color32,
    pub muted_fg: Color32,
    pub border: Color32,
    pub primary: Color32,
    pub primary_fg: Color32,
    pub accent: Color32,
    pub destructive: Color32,
    pub sidebar: Color32,
    pub ring: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const LIGHT: Pal = Pal {
    bg: hex(0xffffff),
    fg: hex(0x09090b),
    card: hex(0xffffff),
    muted: hex(0xf4f4f5),
    muted_fg: hex(0x71717a),
    border: hex(0xe4e4e7),
    primary: hex(0x18181b),
    primary_fg: hex(0xfafafa),
    accent: hex(0xf4f4f5),
    destructive: hex(0xdc2626),
    sidebar: hex(0xfafafa),
    ring: hex(0xa1a1aa),
};

pub const DARK: Pal = Pal {
    bg: hex(0x09090b),
    fg: hex(0xfafafa),
    card: hex(0x111113),
    muted: hex(0x27272a),
    muted_fg: hex(0xa1a1aa),
    border: hex(0x27272a),
    primary: hex(0xfafafa),
    primary_fg: hex(0x18181b),
    accent: hex(0x27272a),
    destructive: hex(0xdc2626),
    sidebar: hex(0x0f0f11),
    ring: hex(0x52525b),
};

pub fn pal(ui: &Ui) -> Pal {
    if ui.visuals().dark_mode {
        DARK
    } else {
        LIGHT
    }
}

pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

fn fonts() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    let add = |defs: &mut egui::FontDefinitions, name: &str, bytes: &'static [u8]| {
        defs.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    };
    add(&mut defs, "geist", include_bytes!("../assets/fonts/Geist-Regular.ttf"));
    add(&mut defs, "geist-medium", include_bytes!("../assets/fonts/Geist-Medium.ttf"));
    add(&mut defs, "geist-semibold", include_bytes!("../assets/fonts/Geist-SemiBold.ttf"));
    add(&mut defs, "geist-mono", include_bytes!("../assets/fonts/GeistMono-Regular.ttf"));
    // Keep egui's fonts as fallbacks for symbols Geist doesn't have.
    let fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    defs.families.entry(FontFamily::Proportional).or_default().insert(0, "geist".into());
    defs.families.entry(FontFamily::Monospace).or_default().insert(0, "geist-mono".into());
    for (fam, font) in [("medium", "geist-medium"), ("semibold", "geist-semibold")] {
        let mut list = vec![font.to_string()];
        list.extend(fallback.iter().cloned());
        defs.families.insert(FontFamily::Name(fam.into()), list);
    }
    defs
}

fn visuals(p: Pal, dark: bool) -> egui::Visuals {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let r = CornerRadius::same(6);
    v.override_text_color = None;
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = p.bg;
    v.text_edit_bg_color = Some(p.bg);
    v.faint_bg_color = p.muted.gamma_multiply(if dark { 0.45 } else { 0.6 });
    v.code_bg_color = p.muted;
    v.hyperlink_color = p.fg;
    v.weak_text_color = Some(p.muted_fg);
    v.error_fg_color = p.destructive;
    v.warn_fg_color = WARN;
    v.window_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if dark { 90 } else { 22 }) };
    v.popup_shadow = Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(if dark { 80 } else { 18 }) };
    v.selection.bg_fill = if dark { Color32::from_rgb(39, 52, 82) } else { Color32::from_rgb(219, 234, 254) };
    v.selection.stroke = Stroke::new(1.0, p.ring);
    v.striped = false;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.fg);
    w.noninteractive.corner_radius = r;

    // Default buttons are shadcn "outline" buttons.
    w.inactive.bg_fill = p.muted;
    w.inactive.weak_bg_fill = p.bg;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.fg);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.accent;
    w.hovered.weak_bg_fill = p.accent;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border);
    w.hovered.fg_stroke = Stroke::new(1.0, p.fg);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.accent;
    w.active.weak_bg_fill = p.accent;
    w.active.bg_stroke = Stroke::new(1.0, p.ring);
    w.active.fg_stroke = Stroke::new(1.0, p.fg);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open = w.hovered;
    v
}

pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    for (theme, p, dark) in [(egui::Theme::Light, LIGHT, false), (egui::Theme::Dark, DARK, true)] {
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(p, dark);
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            // 7.5 + 17 (14px text row) + 7.5 fills the 32px button height
            // exactly. Button text follows the parent layout's alignment, so
            // any slack would put it off-centre in top-aligned rows.
            style.spacing.button_padding = egui::vec2(12.0, 7.5);
            style.spacing.interact_size.y = 32.0;
            style.spacing.menu_margin = Margin::same(6);
            use egui::{FontId, TextStyle};
            style.text_styles = [
                (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(14.0, medium())),
                (TextStyle::Heading, FontId::new(24.0, semibold())),
                (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            ]
            .into();
        });
    }
}

pub fn status_color(s: RunStatus) -> Color32 {
    match s {
        RunStatus::Succeeded => OK,
        RunStatus::Failed => ERR,
        RunStatus::Skipped => Color32::GRAY,
        RunStatus::Running | RunStatus::Queued => RUN,
    }
}

/// shadcn "outline" badge with a coloured dot. Painted directly so it looks
/// the same in any parent layout. Compact, for tables and next to text; next
/// to buttons use [`tag`].
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    pill_sized(ui, text, color, 22.0)
}

/// A [`pill`] as tall as a button, for rows that hold buttons or dropdowns.
pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    pill_sized(ui, text, color, h)
}

fn pill_sized(ui: &mut Ui, text: &str, color: Color32, h: f32) -> egui::Response {
    let p = pal(ui);
    let font = egui::FontId::new(if h > 26.0 { 13.0 } else { 12.0 }, medium());
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, p.fg);
    let pad = if h > 26.0 { 14.0 } else { 12.0 };
    let size = egui::vec2(galley.size().x + pad + 16.0, h);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_stroke(rect, h / 2.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    painter.circle_filled(egui::pos2(rect.left() + pad, rect.center().y), 3.0, color);
    painter.galley(egui::pos2(rect.left() + pad + 8.0, rect.center().y - galley.size().y / 2.0), galley, p.fg);
    resp
}

pub fn status_pill(ui: &mut Ui, s: RunStatus) -> egui::Response {
    pill(ui, s.as_str(), status_color(s))
}

/// [`status_pill`] as tall as a button.
pub fn status_tag(ui: &mut Ui, s: RunStatus) -> egui::Response {
    tag(ui, s.as_str(), status_color(s))
}

/// shadcn "secondary" badge.
pub fn chip(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    Frame::new()
        .fill(p.muted)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin { left: 8, right: 8, top: 2, bottom: 2 })
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0).family(medium()).color(p.fg));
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

/// shadcn card: border, radius, a hint of shadow.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    let dark = ui.visuals().dark_mode;
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(10))
        .shadow(Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(if dark { 0 } else { 10 }) })
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A notice across the page: a coloured dot, a title with a line of text, and
/// buttons on the right (laid out right to left).
pub fn banner(ui: &mut Ui, color: Color32, title: &str, text: &str, buttons: impl FnOnce(&mut Ui)) {
    let p = pal(ui);
    Frame::new()
        .fill(color.gamma_multiply(0.08))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            // A fixed height: a centred layout would otherwise fill the page.
            let size = egui::vec2(ui.available_width(), 40.0);
            ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.set_min_size(size);
                buttons(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(title).family(semibold()).color(p.fg));
                        ui.add(egui::Label::new(RichText::new(text).color(p.muted_fg)).wrap());
                    });
                });
            });
        });
}

pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    let p = pal(ui);
    ui.label(RichText::new(title).size(24.0).family(semibold()).color(p.fg));
    if let Some(s) = subtitle {
        ui.label(RichText::new(s).color(p.muted_fg));
    }
    ui.add_space(10.0);
}

pub fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    let p = pal(ui);
    ui.add(egui::Button::new(RichText::new(text).color(p.primary_fg).family(medium())).fill(p.primary).stroke(Stroke::NONE))
}

pub fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    let p = pal(ui);
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE).family(medium())).fill(p.destructive).stroke(Stroke::NONE))
}

/// A muted breadcrumb link.
pub fn back_link(ui: &mut Ui, text: &str) -> egui::Response {
    let p = pal(ui);
    let r = ui.add(egui::Label::new(RichText::new(format!("‹  {text}")).color(p.muted_fg)).sense(egui::Sense::click()));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Sidebar item: full width, accent background when active or hovered.
/// A nested sidebar entry (a pinned dashboard), indented under its page.
pub fn nav_sub_item(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.accent);
    }
    let color = if selected || resp.hovered() { p.fg } else { p.muted_fg };
    let galley = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::new(13.0, FontFamily::Proportional), color);
    let clip = rect.shrink2(egui::vec2(8.0, 0.0));
    ui.painter().with_clip_rect(clip).galley(egui::pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label)
}

pub fn nav_item(ui: &mut Ui, icon: Option<Icon>, label: &str, badge: &str, selected: bool) -> egui::Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.accent);
    }
    let fam = FontFamily::Proportional;
    let mut x = rect.left() + 10.0;
    if let Some(icon) = icon {
        let color = if selected || resp.hovered() { p.fg } else { p.muted_fg };
        let r = egui::Rect::from_center_size(egui::pos2(x + 8.0, rect.center().y), egui::vec2(16.0, 16.0));
        paint_icon(ui.painter(), icon, r, color);
        x += 26.0;
    }
    ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::new(14.0, fam), p.fg);
    if !badge.is_empty() {
        ui.painter().text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            badge,
            egui::FontId::new(12.0, FontFamily::Proportional),
            p.muted_fg,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Line icons for the sidebar, drawn in the style of Lucide (24-unit grid,
/// round strokes) so no icon font or image assets are needed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Zap,
    Play,
    Plug,
    Folder,
    Gear,
    Terminal,
    Chart,
}

/// Paint `icon` scaled into `rect` (a square; the 24-unit grid fills it).
pub fn paint_icon(painter: &egui::Painter, icon: Icon, rect: egui::Rect, color: Color32) {
    let k = rect.width() / 24.0;
    let at = |x: f32, y: f32| egui::pos2(rect.left() + x * k, rect.top() + y * k);
    let stroke = Stroke::new(1.5, color);
    let closed = |pts: &[(f32, f32)], r: f32| egui::Shape::closed_line(rounded(pts, r).into_iter().map(|(x, y)| at(x, y)).collect(), stroke);
    let line = |a: (f32, f32), b: (f32, f32)| egui::Shape::line_segment([at(a.0, a.1), at(b.0, b.1)], stroke);
    match icon {
        Icon::Zap => {
            painter.add(closed(&[(13.5, 2.0), (4.0, 14.0), (12.0, 14.0), (10.5, 22.0), (20.0, 10.0), (12.0, 10.0)], 1.2));
        }
        Icon::Play => {
            painter.circle_stroke(at(12.0, 12.0), 10.0 * k, stroke);
            painter.add(closed(&[(10.0, 8.0), (16.0, 12.0), (10.0, 16.0)], 0.8));
        }
        Icon::Plug => {
            painter.add(line((9.0, 2.0), (9.0, 7.0)));
            painter.add(line((15.0, 2.0), (15.0, 7.0)));
            let mut body = vec![(6.0, 7.0), (18.0, 7.0), (18.0, 11.0)];
            body.extend((1..12).map(|i| {
                let a = std::f32::consts::PI * i as f32 / 12.0;
                (12.0 + 6.0 * a.cos(), 11.0 + 6.0 * a.sin())
            }));
            body.push((6.0, 11.0));
            painter.add(closed(&body, 1.0));
            painter.add(line((12.0, 17.0), (12.0, 22.0)));
        }
        Icon::Folder => {
            painter.add(closed(&[(2.0, 4.0), (9.0, 4.0), (11.0, 7.0), (22.0, 7.0), (22.0, 20.0), (2.0, 20.0)], 2.0));
        }
        Icon::Gear => {
            let (teeth, mut pts) = (8, vec![]);
            for t in 0..teeth {
                let base = std::f32::consts::TAU * t as f32 / teeth as f32;
                for (da, r) in [(-0.30, 7.6), (-0.17, 10.0), (0.17, 10.0), (0.30, 7.6)] {
                    let a = base + da;
                    pts.push((12.0 + r * a.cos(), 12.0 + r * a.sin()));
                }
            }
            painter.add(closed(&pts, 0.7));
            painter.circle_stroke(at(12.0, 12.0), 3.0 * k, stroke);
        }
        Icon::Chart => {
            painter.add(closed(&[(3.0, 3.0), (21.0, 3.0), (21.0, 21.0), (3.0, 21.0)], 2.5));
            painter.add(line((8.0, 17.0), (8.0, 12.0)));
            painter.add(line((12.0, 17.0), (12.0, 8.0)));
            painter.add(line((16.0, 17.0), (16.0, 14.0)));
        }
        Icon::Terminal => {
            painter.add(closed(&[(2.0, 4.0), (22.0, 4.0), (22.0, 20.0), (2.0, 20.0)], 2.5));
            painter.add(egui::Shape::line(vec![at(7.0, 9.0), at(10.5, 12.0), at(7.0, 15.0)], stroke));
            painter.add(line((13.0, 15.0), (17.0, 15.0)));
        }
    }
}

/// Round the corners of a closed polygon with radius `r` (clamped to half of
/// each edge), sampling each corner as a quadratic curve.
fn rounded(pts: &[(f32, f32)], r: f32) -> Vec<(f32, f32)> {
    let n = pts.len();
    let mut out = Vec::with_capacity(n * 5);
    for i in 0..n {
        let (a, v, b) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        let towards = |p: (f32, f32)| {
            let (dx, dy) = (p.0 - v.0, p.1 - v.1);
            let len = (dx * dx + dy * dy).sqrt();
            let d = r.min(len / 2.0) / len;
            (v.0 + dx * d, v.1 + dy * d)
        };
        let (p1, p2) = (towards(a), towards(b));
        for s in 0..=4 {
            let t = s as f32 / 4.0;
            let (u, w) = ((1.0 - t) * (1.0 - t), t * t);
            let m = 2.0 * t * (1.0 - t);
            out.push((u * p1.0 + m * v.0 + w * p2.0, u * p1.1 + m * v.1 + w * p2.1));
        }
    }
    out
}

/// shadcn Tabs: a muted track with the active option raised.
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = pal(ui);
    let dark = ui.visuals().dark_mode;
    let mut changed = false;
    // Measure first so the track can be laid out left-to-right even inside
    // right-aligned rows (which would otherwise reverse the options).
    let font = egui::FontId::new(13.5, medium());
    let total: f32 = options
        .iter()
        .map(|(_, l)| ui.painter().layout_no_wrap(l.to_string(), font.clone(), p.fg).size().x + 24.0)
        .sum::<f32>()
        + 2.0 * options.len().saturating_sub(1) as f32;
    Frame::new().fill(p.muted).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.allocate_ui_with_layout(egui::vec2(total, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (opt, label) in options {
                let selected = value == opt;
                let font = font.clone();
                let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.fg);
                let size = egui::vec2(galley.size().x + 24.0, 28.0);
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 6.0, if dark { p.bg } else { p.card });
                    ui.painter().rect_stroke(
                        rect,
                        6.0,
                        Stroke::new(1.0, if dark { p.border } else { Color32::from_black_alpha(14) }),
                        egui::StrokeKind::Inside,
                    );
                }
                let color = if selected || resp.hovered() { p.fg } else { p.muted_fg };
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *label, font, color);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !selected {
                    *value = opt.clone();
                    changed = true;
                }
            }
        });
    });
    changed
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

pub fn duration(run: &kiwi_core::db::Run) -> String {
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
    ui.add(egui::TextEdit::multiline(text).hint_text(hint).desired_rows(rows).desired_width(f32::INFINITY).code_editor().margin(Margin::symmetric(10, 8)))
}

pub fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

/// shadcn Switch.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let p = pal(ui);
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(36.0, 20.0), egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = 0.5 * rect.height();
        ui.painter().rect_filled(rect, radius, if *on { p.primary } else { p.border });
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let knob = if ui.visuals().dark_mode && *on { p.primary_fg } else { Color32::WHITE };
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), radius - 2.0, knob);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_check(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let c = rect.center();
    let pts = vec![egui::pos2(c.x - 3.5, c.y + 0.2), egui::pos2(c.x - 1.0, c.y + 2.8), egui::pos2(c.x + 3.8, c.y - 2.6)];
    painter.add(egui::Shape::line(pts, Stroke::new(1.6, color)));
}

fn paint_chevron(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let pts = vec![egui::pos2(center.x - 4.0, center.y - 2.0), egui::pos2(center.x, center.y + 2.0), egui::pos2(center.x + 4.0, center.y - 2.0)];
    painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}

/// shadcn-style multi-select combobox, options as `(value, label)`: the
/// field shows the selection as removable tags; clicking opens a popup with
/// search and checkable options. `selected` holds values. Returns true when
/// the selection changed.
pub fn multi_select_labeled(
    ui: &mut Ui,
    id_salt: &str,
    selected: &mut Vec<String>,
    options: &[(String, String)],
    search: &mut String,
    placeholder: &str,
) -> bool {
    let p = pal(ui);
    let label_of = |v: &str| options.iter().find(|(o, _)| o == v).map(|(_, l)| l.clone()).unwrap_or_else(|| v.to_string());
    let mut changed = false;
    let width = ui.available_width();
    let mut remove = None;

    // The field. Its click sense sits below the tags, so their × still works.
    let field = ui.scope_builder(egui::UiBuilder::new().id_salt((id_salt, "field")).sense(egui::Sense::click()), |ui| {
        Frame::new()
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin { left: 8, right: 32, top: 5, bottom: 5 })
            .show(ui, |ui| {
                // Margins (8 + 32) and the 1px border on each side.
                ui.set_width(width - 42.0);
                ui.set_min_height(22.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                    if selected.is_empty() {
                        ui.label(RichText::new(placeholder).color(p.muted_fg));
                    }
                    for (i, s) in selected.iter().enumerate() {
                        // Frames don't wrap on their own: measure the tag and
                        // start a new line when it won't fit.
                        let text = label_of(s);
                        let fonts = |t: &str, color| ui.painter().layout_no_wrap(t.to_string(), egui::FontId::new(12.5, medium()), color);
                        let tag_w = fonts(&text, p.fg).size().x + fonts("×", p.muted_fg).size().x + 5.0 + 12.0;
                        if i > 0 && ui.cursor().min.x + tag_w > ui.max_rect().right() {
                            ui.end_row();
                        }
                        Frame::new().fill(p.muted).corner_radius(CornerRadius::same(4)).inner_margin(Margin { left: 7, right: 5, top: 1, bottom: 1 }).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                ui.label(RichText::new(text).size(12.5).family(medium()).color(p.fg));
                                let x = ui.add(egui::Label::new(RichText::new("×").color(p.muted_fg)).sense(egui::Sense::click()));
                                if x.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Remove").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    }
                });
            });
    });
    let resp = field.response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let rect = resp.rect;
    paint_chevron(ui.painter(), egui::pos2(rect.right() - 16.0, rect.center().y), p.muted_fg);
    if let Some(i) = remove {
        selected.remove(i);
        changed = true;
    }

    // Test hook (screenshots): open this picker on the first frame.
    let hook = egui::Id::unique("kiwi-open-picker");
    if ui.ctx().data_mut(|d| d.remove_temp::<String>(hook)).as_deref() == Some(id_salt) {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&resp));
    }

    // The popup.
    egui::Popup::from_toggle_button_response(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(rect.width())
        .show(|ui| {
            ui.add(egui::TextEdit::singleline(search).hint_text("Search…").desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)))
                .request_focus();
            ui.add_space(2.0);
            let q = search.trim().to_lowercase();
            let matches: Vec<&(String, String)> = options.iter().filter(|(v, l)| q.is_empty() || l.to_lowercase().contains(&q) || v.to_lowercase().contains(&q)).collect();
            if matches.is_empty() {
                ui.add_space(6.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No results.").color(p.muted_fg)));
                ui.add_space(6.0);
            }
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (o, label) in matches {
                    let is_sel = selected.contains(o);
                    let (row, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
                    if r.hovered() {
                        ui.painter().rect_filled(row, 4.0, p.accent);
                    }
                    let bx = egui::Rect::from_center_size(egui::pos2(row.left() + 16.0, row.center().y), egui::vec2(16.0, 16.0));
                    if is_sel {
                        ui.painter().rect_filled(bx, 4.0, p.primary);
                        paint_check(ui.painter(), bx, p.primary_fg);
                    } else {
                        ui.painter().rect_stroke(bx, 4.0, Stroke::new(1.0, p.ring), egui::StrokeKind::Inside);
                    }
                    ui.painter().text(
                        egui::pos2(row.left() + 32.0, row.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::new(14.0, FontFamily::Proportional),
                        p.fg,
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        if is_sel {
                            selected.retain(|s| s != o);
                        } else {
                            selected.push(o.clone());
                        }
                        changed = true;
                    }
                }
            });
            if options.len() > 1 {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.small_button("Select all").clicked() {
                        *selected = options.iter().map(|(v, _)| v.clone()).collect();
                        changed = true;
                    }
                    if ui.small_button("Clear").clicked() {
                        selected.clear();
                        changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} of {} selected", selected.len(), options.len())).size(12.0).color(p.muted_fg));
                    });
                });
            }
        });
    changed
}

/// Single-select combobox with search. `options` are `(value, label)`; while
/// they load (`None`) the popup shows a spinner. Typed text that matches no
/// option can still be used as the value. Returns true when the value changed.
pub fn search_select(
    ui: &mut Ui,
    id_salt: &str,
    value: &mut String,
    options: Option<&[(String, String)]>,
    search: &mut String,
    placeholder: &str,
    width: f32,
) -> bool {
    let p = pal(ui);
    let mut changed = false;
    let shown = options
        .and_then(|o| o.iter().find(|(v, _)| v == value))
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| value.clone());

    let field = ui.scope_builder(egui::UiBuilder::new().id_salt((id_salt, "field")).sense(egui::Sense::click()), |ui| {
        Frame::new()
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin { left: 8, right: 32, top: 5, bottom: 5 })
            .show(ui, |ui| {
                ui.set_width(width - 42.0);
                ui.set_min_height(22.0);
                if shown.is_empty() {
                    ui.label(RichText::new(placeholder).color(p.muted_fg));
                } else {
                    ui.add(egui::Label::new(RichText::new(&shown).color(p.fg)).truncate());
                }
            });
    });
    let resp = field.response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let rect = resp.rect;
    paint_chevron(ui.painter(), egui::pos2(rect.right() - 16.0, rect.center().y), p.muted_fg);

    egui::Popup::from_toggle_button_response(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(rect.width())
        .show(|ui| {
            ui.add(egui::TextEdit::singleline(search).hint_text("Search…").desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)))
                .request_focus();
            ui.add_space(2.0);
            let q = search.trim().to_lowercase();
            let mut pick = None;
            let mut row = |ui: &mut Ui, v: &str, label: &str| {
                let (row, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
                if r.hovered() || v == value.as_str() {
                    ui.painter().rect_filled(row, 4.0, p.accent);
                }
                ui.painter().text(egui::pos2(row.left() + 10.0, row.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::new(14.0, FontFamily::Proportional), p.fg);
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    pick = Some(v.to_string());
                }
            };
            match options {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Loading…").color(p.muted_fg));
                    });
                }
                Some(opts) => {
                    let matches: Vec<&(String, String)> =
                        opts.iter().filter(|(v, l)| q.is_empty() || v.to_lowercase().contains(&q) || l.to_lowercase().contains(&q)).collect();
                    let typed = search.trim().to_string();
                    let exact = opts.iter().any(|(v, _)| v.eq_ignore_ascii_case(&typed));
                    if matches.is_empty() && typed.is_empty() {
                        ui.add_space(6.0);
                        ui.vertical_centered(|ui| ui.label(RichText::new("No results.").color(p.muted_fg)));
                        ui.add_space(6.0);
                    }
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for (v, l) in matches {
                            row(ui, v, l);
                        }
                        if !typed.is_empty() && !exact {
                            row(ui, &typed, &format!("Use “{typed}”"));
                        }
                    });
                }
            }
            if !value.is_empty() {
                ui.separator();
                if ui.small_button("Clear").clicked() {
                    pick = Some(String::new());
                }
            }
            if let Some(v) = pick {
                if v != *value {
                    *value = v;
                    changed = true;
                }
                search.clear();
                ui.close();
            }
        });
    changed
}

// ---- settings list ----------------------------------------------------------

/// Space above each section, so sections read as separate groups.
const SECTION_GAP: f32 = 40.0;
/// Vertical padding of a row inside a section.
const ROW_PAD: f32 = 16.0;

/// A section heading on its own (for content that brings its own card).
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(SECTION_GAP);
    ui.label(RichText::new(title).size(15.0).family(semibold()).color(pal(ui).fg));
    ui.add_space(10.0);
}

/// A settings section: a heading above a bordered group holding its rows.
pub fn settings_section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    section_title(ui, title);
    let p = pal(ui);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(20, 0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Bottom padding of a row; the item spacing after its content already
/// counts towards it, so rows are as tall below their content as above.
fn row_end(ui: &mut Ui) {
    ui.add_space(ROW_PAD - ui.spacing().item_spacing.y);
}

/// Divider between rows inside a section.
fn row_divider(ui: &mut Ui) {
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, pal(ui).border));
}

/// One settings row: title (and optional muted description) on the left,
/// the control right-aligned, a hairline divider above unless `first`.
pub fn settings_row<R>(ui: &mut Ui, first: bool, title: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    if !first {
        row_divider(ui);
    }
    ui.add_space(ROW_PAD);
    let r = ui
        .horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 260.0).max(240.0));
                if desc.is_none() {
                    // Line up with a 32-34px control.
                    ui.add_space(7.0);
                }
                ui.label(RichText::new(title).size(14.5).color(p.fg));
                if let Some(d) = desc {
                    ui.add(egui::Label::new(RichText::new(d).size(13.0).color(p.muted_fg)).wrap());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control).inner
        })
        .inner;
    row_end(ui);
    r
}

/// System / Light / Dark switch with icons (monitor, sun, moon).
pub fn theme_switch(ui: &mut Ui, value: &mut egui::ThemePreference) -> bool {
    use egui::ThemePreference as T;
    let p = pal(ui);
    let dark = ui.visuals().dark_mode;
    let mut changed = false;
    Frame::new().fill(p.muted).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        // Always left-to-right (monitor, sun, moon), even in right-aligned rows.
        ui.allocate_ui_with_layout(egui::vec2(100.0, 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (opt, tip) in [(T::System, "Match system"), (T::Light, "Light"), (T::Dark, "Dark")] {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 28.0), egui::Sense::click());
                let selected = *value == opt;
                if selected {
                    ui.painter().rect_filled(rect, 6.0, if dark { p.bg } else { p.card });
                    ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, if dark { p.border } else { Color32::from_black_alpha(14) }), egui::StrokeKind::Inside);
                }
                let col = if selected || resp.hovered() { p.fg } else { p.muted_fg };
                let s = Stroke::new(1.4, col);
                let c = rect.center();
                let painter = ui.painter();
                match opt {
                    T::System => {
                        let screen = egui::Rect::from_center_size(egui::pos2(c.x, c.y - 1.5), egui::vec2(15.0, 10.0));
                        painter.rect_stroke(screen, 2.0, s, egui::StrokeKind::Middle);
                        painter.line_segment([egui::pos2(c.x, c.y + 3.5), egui::pos2(c.x, c.y + 6.0)], s);
                        painter.line_segment([egui::pos2(c.x - 4.0, c.y + 6.0), egui::pos2(c.x + 4.0, c.y + 6.0)], s);
                    }
                    T::Light => {
                        painter.circle_stroke(c, 3.2, s);
                        for i in 0..8 {
                            let a = i as f32 * std::f32::consts::TAU / 8.0;
                            let (dx, dy) = (a.cos(), a.sin());
                            painter.line_segment([egui::pos2(c.x + dx * 5.4, c.y + dy * 5.4), egui::pos2(c.x + dx * 7.2, c.y + dy * 7.2)], s);
                        }
                    }
                    T::Dark => {
                        // Crescent: a circle with a background-coloured bite.
                        painter.circle_filled(c, 6.5, col);
                        let bite = if selected { if dark { p.bg } else { p.card } } else { p.muted };
                        painter.circle_filled(egui::pos2(c.x + 3.2, c.y - 2.6), 5.6, bite);
                    }
                }
                if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !selected {
                    *value = opt;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// A settings row whose control is too wide for the right side: title and
/// description, then the content full width underneath.
pub fn settings_block<R>(ui: &mut Ui, first: bool, title: &str, desc: Option<&str>, content: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    if !first {
        row_divider(ui);
    }
    ui.add_space(ROW_PAD);
    ui.label(RichText::new(title).size(14.5).color(p.fg));
    if let Some(d) = desc {
        ui.add(egui::Label::new(RichText::new(d).size(13.0).color(p.muted_fg)).wrap());
    }
    ui.add_space(10.0);
    let r = content(ui);
    row_end(ui);
    r
}

/// A prompt to paste into Claude Code, in a muted box with a Copy button
/// below it.
pub fn example_prompt(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    Frame::new()
        .fill(p.muted)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new("Example prompt").size(12.5).color(p.muted_fg));
            ui.add(egui::Label::new(RichText::new(text).size(14.5).color(p.fg)).wrap());
        });
    ui.add_space(8.0);
    let id = ui.scope_id().with(("copied", text));
    let copied = ui.ctx().data(|d| d.get_temp::<f64>(id)).is_some_and(|t| ui.input(|i| i.time) - t < 1.5);
    if ui.button(if copied { "Copied" } else { "Copy prompt" }).clicked() {
        ui.ctx().copy_text(text.to_string());
        let now = ui.input(|i| i.time);
        ui.ctx().data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(1600));
    }
}
