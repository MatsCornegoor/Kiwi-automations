//! Draws a dashboard snapshot: primitives only (components were expanded
//! when the run published it), styled with the app's own theme tokens.

use crate::widgets::{self, medium, pal, semibold, Pal, ERR, OK};
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, Sense, Stroke, Ui};
use kiwi_core::db::{Run, RunStatus};
use serde_json::Value;
use std::collections::HashMap;

/// What the user did while the snapshot was drawn.
pub enum Event {
    /// Start `automation` with this item (a dashboard action).
    Action { automation: String, item: kiwi_connector_sdk::Item },
    /// Set `key` in lookup table `table` (`None` clears it).
    Pick { table: String, key: String, value: Option<Value> },
    /// Show a run.
    OpenRun(String),
}

/// Data the view reads besides the snapshot.
pub struct View<'a> {
    pub automation: &'a str,
    pub run_id: &'a str,
    pub title: &'a str,
    /// Latest run per action item id.
    pub action_runs: &'a HashMap<String, Run>,
    /// Lookup tables: name → rows.
    pub lookups: &'a HashMap<String, serde_json::Map<String, Value>>,
    pub events: Vec<Event>,
    /// Inner height a stat or card in a grid row stretches to (the row's
    /// tallest content, measured the frame before).
    pub stretch: Option<f32>,
    /// The tallest content measured in the current grid row.
    pub natural: f32,
}

/// The item id a dashboard action's run gets, so its state can be found.
pub fn action_item_id(automation: &str, run_id: &str, node: &Value) -> String {
    let key = node["key"].as_str().or(node["label"].as_str()).unwrap_or("action");
    format!("dashboard:{automation}/{run_id}/{key}")
}

/// Every `action` and `lookup_pick` node (to load their state).
pub fn collect<'v>(nodes: &'v [Value], kinds: &[&str], out: &mut Vec<&'v Value>) {
    for n in nodes {
        if n["type"].as_str().is_some_and(|t| kinds.contains(&t)) {
            out.push(n);
        }
        if let Some(c) = n["children"].as_array() {
            collect(c, kinds, out);
        }
        for t in n["tabs"].as_array().into_iter().flatten() {
            if let Some(c) = t["children"].as_array() {
                collect(c, kinds, out);
            }
        }
    }
}

// ---------------------------------------------------------------- tokens

pub fn tone(_p: &Pal, dark: bool, t: Option<&str>) -> Color32 {
    let c = |l: u32, d: u32| {
        let v = if dark { d } else { l };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    };
    match t.unwrap_or("neutral") {
        // Spotify-style tiles: the brand green first, then warm, saturated
        // colors; the same in both themes.
        "accent" => c(0x509bf5, 0x509bf5),
        "good" => c(0x1ed760, 0x1ed760),
        "warn" => c(0xffa42b, 0xffa42b),
        "bad" => c(0xe91429, 0xf15e6c),
        "info" => c(0x4ec9e0, 0x4ec9e0),
        "c1" => c(0x1ed760, 0x1ed760),
        "c2" => c(0x509bf5, 0x509bf5),
        "c3" => c(0xff6437, 0xff6437),
        "c4" => c(0xaf2896, 0xc23ba8),
        "c5" => c(0xf573a0, 0xf573a0),
        "c6" => c(0xffc864, 0xffc864),
        "c7" => c(0x2d46b9, 0x4a63d6),
        "c8" => c(0xb49bc8, 0xb49bc8),
        // Zinc 600 / 400: a mid grey reads with neither white nor black.
        _ => c(0x52525b, 0xa1a1aa),
    }
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio, 1–21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `c` drawn with opacity `a` over `bg`, as it ends up on screen.
fn over(c: Color32, a: f32, bg: Color32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 * a + y as f32 * (1.0 - a)).round() as u8;
    Color32::from_rgb(m(c.r(), bg.r()), m(c.g(), bg.g()), m(c.b(), bg.b()))
}

/// White or near-black, whichever reads better on `bg`.
pub fn text_on(bg: Color32) -> Color32 {
    let (white, black) = (Color32::WHITE, Color32::BLACK);
    if contrast(white, bg) >= contrast(black, bg) { white } else { black }
}

/// The color a cell with value `v` (0–1) of `base` is filled with. Light
/// mode fades the neon toward the card; dark mode fades it toward a deep
/// shade of itself, so even a faint cell stays in its hue.
pub fn cell_fill(p: &Pal, dark: bool, base: Color32, v: f32) -> Color32 {
    let a = 0.15 + 0.85 * v.clamp(0.0, 1.0);
    let under = if dark { Color32::from_rgb((base.r() as f32 * 0.2) as u8, (base.g() as f32 * 0.2) as u8, (base.b() as f32 * 0.2) as u8) } else { p.card };
    over(base, a, under)
}

/// A label for a cell filled with `base`, drawn as `shown`: like a neon
/// sign, a deep shade of the same color on a bright fill and the neon color
/// itself on a dark one. White or black only when neither reads (4.5:1).
pub fn cell_text(base: Color32, shown: Color32) -> Color32 {
    let deep = Color32::from_rgb((base.r() as f32 * 0.16) as u8, (base.g() as f32 * 0.16) as u8, (base.b() as f32 * 0.16) as u8);
    [deep, base].into_iter().find(|c| contrast(*c, shown) >= 4.5).unwrap_or_else(|| text_on(shown))
}

/// A tone for text on a card: moved toward the text color until it reaches
/// 4.5:1 (WCAG AA).
fn tone_text(p: &Pal, dark: bool, t: Option<&str>) -> Color32 {
    let mut c = tone(p, dark, t);
    for _ in 0..10 {
        if contrast(c, p.card) >= 4.5 {
            break;
        }
        c = over(p.fg, 0.12, c);
    }
    c
}

fn size(t: Option<&str>, default: f32) -> f32 {
    match t {
        Some("none") => 0.0,
        Some("xs") => 4.0,
        Some("sm") => 8.0,
        Some("md") => 12.0,
        Some("lg") => 16.0,
        Some("xl") => 24.0,
        _ => default,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or_default();
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", f as i64)
            } else {
                format!("{}", (f * 100.0).round() / 100.0)
            }
        }
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn styled(p: &Pal, dark: bool, text: &str, style: Option<&str>, t: Option<&str>) -> RichText {
    let r = RichText::new(text);
    let r = match style.unwrap_or("body") {
        "title" => r.size(20.0).family(semibold()).color(p.fg),
        "heading" => r.size(15.0).family(semibold()).color(p.fg),
        "muted" => r.size(14.0).color(p.muted_fg),
        "caption" => r.size(12.0).color(p.muted_fg),
        "mono" => r.size(13.0).family(FontFamily::Monospace).color(p.fg),
        "number" => r.size(14.0).family(medium()).color(p.fg),
        _ => r.size(14.0).color(p.fg),
    };
    match t {
        Some(t) => r.color(tone_text(p, dark, Some(t))),
        None => r,
    }
}

// ---------------------------------------------------------------- nodes

impl View<'_> {
    pub fn nodes(&mut self, ui: &mut Ui, nodes: &[Value], path: &str) {
        for (i, n) in nodes.iter().enumerate() {
            self.node(ui, n, &format!("{path}.{i}"));
        }
    }

    fn node(&mut self, ui: &mut Ui, n: &Value, path: &str) {
        let tooltip = n["tooltip"].as_str().map(String::from).or_else(|| n["tooltip"].as_f64().map(|f| f.to_string()));
        let ty = n["type"].as_str().unwrap_or("");
        // Cells and charts handle their own hover.
        if matches!(ty, "cell" | "chart") {
            self.draw(ui, n, ty, path);
            return;
        }
        let r = ui.scope(|ui| self.draw(ui, n, ty, path)).response;
        if let Some(t) = tooltip {
            r.on_hover_text(t);
        }
    }

    fn draw(&mut self, ui: &mut Ui, n: &Value, ty: &str, path: &str) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let s = |k: &str| n[k].as_str();
        let children = |n: &Value| n["children"].as_array().cloned().unwrap_or_default();
        match ty {
            "column" => {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = size(s("gap"), 8.0);
                    self.nodes(ui, &children(n), path);
                });
            }
            "row" => {
                let gap = size(s("gap"), 8.0);
                let align = match s("align") {
                    Some("center") => egui::Align::Center,
                    Some("end") => egui::Align::Max,
                    _ => egui::Align::Min,
                };
                let layout = egui::Layout::left_to_right(align).with_main_wrap(n["wrap"].as_bool().unwrap_or(false));
                ui.with_layout(layout, |ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.spacing_mut().item_spacing.y = gap;
                    self.nodes(ui, &children(n), path);
                });
            }
            "grid" => self.grid(ui, n, path),
            "card" => {
                let stretch = self.stretch.take();
                let border = s("tone").map(|t| tone(&p, dark, Some(t)).gamma_multiply(0.6)).unwrap_or(p.border);
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = size(s("gap"), 10.0);
                        if let Some(t) = n.get("title") {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(RichText::new(text_of(t)).size(15.0).family(semibold()).color(p.fg));
                                if let Some(st) = n.get("subtitle") {
                                    ui.label(RichText::new(text_of(st)).size(13.0).color(p.muted_fg));
                                }
                            });
                        }
                        self.nodes(ui, &children(n), path);
                        self.fill_to(ui, stretch);
                    });
            }
            "text" => {
                ui.add(egui::Label::new(styled(&p, dark, &text_of(&n["text"]), s("style"), s("tone"))).wrap());
            }
            "stat" => {
                let stretch = self.stretch.take();
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            if s("tone").is_some() {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.5, tone(&p, dark, s("tone")));
                            }
                            ui.label(RichText::new(text_of(&n["label"])).size(13.0).family(medium()).color(p.muted_fg));
                        });
                        ui.label(RichText::new(text_of(&n["value"])).size(26.0).family(semibold()).color(p.fg));
                        if let Some(d) = n.get("detail") {
                            ui.label(RichText::new(text_of(d)).size(12.0).color(p.muted_fg));
                        }
                        self.fill_to(ui, stretch);
                    });
            }
            "badge" => {
                widgets::pill(ui, &text_of(&n["text"]), tone(&p, dark, s("tone")));
            }
            "meter" => {
                let value = n["value"].as_f64().unwrap_or(0.0);
                let max = n["max"].as_f64().filter(|m| *m > 0.0).unwrap_or(1.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if let Some(l) = n.get("label") {
                        ui.label(RichText::new(text_of(l)).size(12.0).color(p.muted_fg));
                    }
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), Sense::hover());
                    ui.painter().rect_filled(rect, 4.0, p.muted);
                    let frac = (value / max).clamp(0.0, 1.0) as f32;
                    let mut fill = rect;
                    fill.set_width(rect.width() * frac);
                    ui.painter().rect_filled(fill, 4.0, tone(&p, dark, Some(s("tone").unwrap_or("accent"))));
                });
            }
            "cell" => self.cell(ui, n),
            "table" => self.table(ui, n),
            "bars" => self.bars(ui, n),
            "chart" => self.chart(ui, n, path),
            "tabs" => {
                let tabs = n["tabs"].as_array().cloned().unwrap_or_default();
                let id = egui::Id::unique(("dash-tab", self.run_id, path));
                let mut sel: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0).min(tabs.len().saturating_sub(1));
                let labels: Vec<String> = tabs.iter().map(|t| text_of(&t["label"])).collect();
                let options: Vec<(usize, &str)> = labels.iter().enumerate().map(|(i, l)| (i, l.as_str())).collect();
                if widgets::segmented(ui, &mut sel, &options) {
                    ui.data_mut(|d| d.insert_temp(id, sel));
                }
                ui.add_space(6.0);
                if let Some(t) = tabs.get(sel) {
                    let c = children(t);
                    self.nodes(ui, &c, &format!("{path}.t{sel}"));
                }
            }
            "collapsible" => {
                // An accordion card: the whole header toggles it.
                let id = egui::Id::unique(("dash-col", self.run_id, path));
                let mut open: bool = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| n["open"].as_bool().unwrap_or(false));
                let title = text_of(&n["title"]);
                let detail = n.get("detail").map(text_of);
                Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let header = ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(RichText::new(&title).size(15.0).family(semibold()).color(p.fg));
                                if let Some(d) = &detail {
                                    ui.label(RichText::new(d).size(13.0).color(p.muted_fg));
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                                let c = r.center();
                                let dy = if open { -2.0 } else { 2.0 };
                                let pts = vec![egui::pos2(c.x - 4.0, c.y - dy), egui::pos2(c.x, c.y + dy), egui::pos2(c.x + 4.0, c.y - dy)];
                                ui.painter().add(egui::Shape::line(pts, Stroke::new(1.5, p.muted_fg)));
                            });
                        });
                        let resp = ui.interact(header.response.rect, id.with("header"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            open = !open;
                        }
                        ui.data_mut(|d| d.insert_temp(id, open));
                        if open {
                            ui.add_space(4.0);
                            ui.spacing_mut().item_spacing.y = 10.0;
                            self.nodes(ui, &children(n), path);
                        }
                    });
            }
            "divider" => {
                ui.separator();
            }
            "spacer" => ui.add_space(size(s("size"), 12.0)),
            "action" => self.action(ui, n),
            "lookup_pick" => self.lookup_pick(ui, n, path),
            other => {
                ui.label(RichText::new(format!("unknown node `{other}`")).color(ERR));
            }
        }
    }

    /// Note this box's content height for its grid row, and pad it to the
    /// row's tallest.
    fn fill_to(&mut self, ui: &mut Ui, stretch: Option<f32>) {
        let natural = ui.min_rect().height();
        self.natural = self.natural.max(natural);
        // Pad with empty space; the space itself is preceded by one item gap.
        let gap = ui.spacing().item_spacing.y;
        if let Some(t) = stretch.filter(|t| *t - natural > gap) {
            ui.allocate_space(egui::vec2(0.0, t - natural - gap));
        }
    }

    fn grid(&mut self, ui: &mut Ui, n: &Value, path: &str) {
        let cols = n["columns"].as_u64().unwrap_or(1).clamp(1, 24) as usize;
        let gap = size(n["gap"].as_str(), 8.0);
        let kids = n["children"].as_array().cloned().unwrap_or_default();
        let total = ui.available_width();
        let w = ((total - gap * (cols as f32 - 1.0)) / cols as f32).max(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = gap;
            let outer = self.natural;
            for (r, chunk) in kids.chunks(cols).enumerate() {
                // Boxes in a row get the height of the tallest one.
                let id = egui::Id::unique(("dash-grid-row", self.run_id, path, r));
                let target: Option<f32> = ui.data(|d| d.get_temp(id));
                self.natural = 0.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (c, child) in chunk.iter().enumerate() {
                        ui.allocate_ui_with_layout(egui::vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(w);
                            self.stretch = target;
                            self.node(ui, child, &format!("{path}.{}", r * cols + c));
                            self.stretch = None;
                        });
                    }
                });
                if target.is_none_or(|t| (t - self.natural).abs() > 0.5) {
                    ui.data_mut(|d| d.insert_temp(id, self.natural));
                    ui.ctx().request_repaint();
                }
            }
            self.natural = outer;
        });
    }

    fn cell(&mut self, ui: &mut Ui, n: &Value) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let h = match n["size"].as_str() {
            Some("xs") => 12.0,
            Some("md") => 30.0,
            Some("lg") => 40.0,
            Some("xl") => 52.0,
            _ => 22.0,
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(8.0), h), Sense::hover());
        let v = n["value"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let base = tone(&p, dark, Some(n["tone"].as_str().unwrap_or("accent")));
        let shown = if v <= 0.0 { over(p.muted, if dark { 0.6 } else { 0.7 }, p.card) } else { cell_fill(&p, dark, base, v) };
        let fill = shown;
        ui.painter().rect_filled(rect, 4.0, fill);
        if let Some(o) = n["outline"].as_str() {
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.5, tone(&p, dark, Some(o))), egui::StrokeKind::Inside);
        }
        // Only cells with something in them react to the pointer.
        let empty = v <= 0.0 && n.get("label").is_none() && n.get("tooltip").is_none();
        if resp.hovered() && !empty {
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, p.fg.gamma_multiply(0.5)), egui::StrokeKind::Inside);
        }
        if let Some(l) = n.get("label").map(text_of).filter(|l| !l.is_empty()) {
            let fg = if v <= 0.0 { text_on(shown) } else { cell_text(base, shown) };
            let start = n["align"].as_str() == Some("start");
            // Calendar-style cells keep each line whole and cut it at the
            // edge; lines after the first are smaller and lighter.
            let wrap = if start { f32::INFINITY } else { rect.width() - 4.0 };
            let mut job = egui::text::LayoutJob::default();
            for (i, line) in l.split('\n').enumerate() {
                let (text, font, color) = if i == 0 { (line.to_string(), FontId::new(11.0, medium()), fg) } else { (format!("\n{line}"), FontId::new(10.0, FontFamily::Proportional), fg.gamma_multiply(0.85)) };
                job.append(&text, 0.0, egui::TextFormat { font_id: font, color, ..Default::default() });
            }
            job.wrap.max_width = wrap;
            let galley = ui.painter().layout_job(job);
            let pos = if start {
                egui::pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0)
            } else {
                rect.center() - galley.size() / 2.0
            };
            ui.painter().with_clip_rect(rect).galley(pos, galley, fg);
        }
        if let Some(t) = n.get("tooltip").map(text_of) {
            resp.on_hover_text(t);
        }
    }

    fn table(&mut self, ui: &mut Ui, n: &Value) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let cols = n["columns"].as_array().cloned().unwrap_or_default();
        let rows = n["rows"].as_array().cloned().unwrap_or_default();
        if cols.is_empty() {
            return;
        }
        let total = ui.available_width();
        // Column widths follow their content: the longest text (capped),
        // so short numbers stay narrow and descriptions get the room.
        let weights: Vec<f32> = cols
            .iter()
            .map(|c| {
                let key = c["key"].as_str().unwrap_or("");
                let header = c["label"].as_str().or(c["key"].as_str()).unwrap_or("").chars().count();
                let longest = rows.iter().map(|r| text_of(&r[key]).chars().count()).max().unwrap_or(0);
                header.max(longest).clamp(4, 48) as f32
            })
            .collect();
        let sum: f32 = weights.iter().sum();
        let inner = total - 16.0;
        let widths: Vec<f32> = weights.iter().map(|w| inner * w / sum).collect();
        let cell = |ui: &mut Ui, col: &Value, w: f32, text: RichText| {
            let align = match col["align"].as_str() {
                Some("end") => egui::Align::Max,
                Some("center") => egui::Align::Center,
                _ => egui::Align::Min,
            };
            ui.allocate_ui_with_layout(egui::vec2(w - 12.0, 20.0), egui::Layout::top_down(align), |ui| {
                ui.set_width(w - 12.0);
                ui.add(egui::Label::new(text).wrap());
            });
            ui.add_space(12.0);
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (c, w) in cols.iter().zip(&widths) {
                        let label = c["label"].as_str().or(c["key"].as_str()).unwrap_or("");
                        cell(ui, c, *w, RichText::new(label).size(12.0).family(medium()).color(p.muted_fg));
                    }
                });
            });
            for row in &rows {
                let (rr, _) = ui.allocate_exact_size(egui::vec2(total, 1.0), Sense::hover());
                ui.painter().hline(rr.x_range(), rr.center().y, Stroke::new(1.0, p.border));
                let fill = row["_tone"].as_str().map(|t| tone(&p, dark, Some(t)).gamma_multiply(if dark { 0.18 } else { 0.10 })).unwrap_or(Color32::TRANSPARENT);
                let r = Frame::new().fill(fill).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                    ui.set_min_width(total - 16.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (c, w) in cols.iter().zip(&widths) {
                            let key = c["key"].as_str().unwrap_or("");
                            let text = text_of(&row[key]);
                            cell(ui, c, *w, styled(&p, dark, &text, c["style"].as_str(), None));
                        }
                    });
                });
                if let Some(t) = row["_tooltip"].as_str() {
                    r.response.on_hover_text(t);
                }
            }
        });
    }

    fn bars(&mut self, ui: &mut Ui, n: &Value) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let items = n["items"].as_array().cloned().unwrap_or_default();
        let max = n["max"].as_f64().unwrap_or_else(|| items.iter().filter_map(|i| i["value"].as_f64()).fold(0.0, f64::max)).max(1e-9);
        let unit = n["unit"].as_str().unwrap_or("");
        let total = ui.available_width();
        let label_w = (total * 0.28).clamp(80.0, 220.0);
        let value_w = 64.0;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for it in &items {
                let r = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.allocate_ui_with_layout(egui::vec2(label_w, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(label_w);
                        ui.add(egui::Label::new(RichText::new(text_of(&it["label"])).size(13.0).color(p.fg)).truncate());
                    });
                    let bar_w = (total - label_w - value_w - 16.0).max(20.0);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, 14.0), Sense::hover());
                    ui.painter().rect_filled(rect, 3.0, p.muted.gamma_multiply(0.6));
                    let frac = (it["value"].as_f64().unwrap_or(0.0) / max).clamp(0.0, 1.0) as f32;
                    let mut fill = rect;
                    fill.set_width((rect.width() * frac).max(2.0));
                    ui.painter().rect_filled(fill, 3.0, tone(&p, dark, Some(it["tone"].as_str().unwrap_or("accent"))));
                    ui.label(RichText::new(format!("{}{unit}", text_of(&it["value"]))).size(13.0).family(medium()).color(p.fg));
                });
                if let Some(d) = it.get("detail").or(it.get("tooltip")) {
                    r.response.on_hover_text(text_of(d));
                }
            }
        });
    }

    fn chart(&mut self, ui: &mut Ui, n: &Value, _path: &str) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let x: Vec<String> = n["x"].as_array().into_iter().flatten().map(text_of).collect();
        let series = n["series"].as_array().cloned().unwrap_or_default();
        let line = n["kind"].as_str() == Some("line");
        let unit = n["unit"].as_str().unwrap_or("");
        let h = n["height"].as_f64().unwrap_or(180.0).clamp(80.0, 600.0) as f32;
        if x.is_empty() || series.is_empty() {
            return;
        }
        let vals = |s: &Value, i: usize| s["values"].get(i).and_then(Value::as_f64);
        let max = series.iter().flat_map(|s| (0..x.len()).filter_map(move |i| vals(s, i))).fold(0.0, f64::max).max(1e-9);
        // Legend.
        if series.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                for (k, s) in series.iter().enumerate() {
                    let c = tone(&p, dark, Some(s["tone"].as_str().unwrap_or(&format!("c{}", k % 8 + 1))));
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, c);
                    ui.label(RichText::new(text_of(&s["name"])).size(12.0).color(p.muted_fg));
                    ui.add_space(8.0);
                }
            });
        }
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h + 20.0), Sense::hover());
        let plot = egui::Rect::from_min_max(rect.min + egui::vec2(36.0, 4.0), rect.max - egui::vec2(0.0, 20.0));
        let painter = ui.painter_at(rect);
        // Grid lines at 0, ½ and max.
        for f in [0.0, 0.5, 1.0] {
            let y = plot.bottom() - plot.height() * f as f32;
            painter.hline(plot.x_range(), y, Stroke::new(1.0, p.border.gamma_multiply(if f == 0.0 { 1.0 } else { 0.6 })));
            painter.text(
                egui::pos2(plot.left() - 6.0, y),
                egui::Align2::RIGHT_CENTER,
                format!("{}{unit}", text_of(&serde_json::json!(max * f))),
                FontId::new(10.0, FontFamily::Proportional),
                p.muted_fg,
            );
        }
        let step = plot.width() / x.len() as f32;
        let label_every = ((x.len() as f32 * 40.0 / plot.width()).ceil() as usize).max(1);
        for (i, l) in x.iter().enumerate() {
            if i % label_every == 0 {
                painter.text(
                    egui::pos2(plot.left() + step * (i as f32 + 0.5), plot.bottom() + 4.0),
                    egui::Align2::CENTER_TOP,
                    l,
                    FontId::new(10.0, FontFamily::Proportional),
                    p.muted_fg,
                );
            }
        }
        let yof = |v: f64| plot.bottom() - plot.height() * (v / max) as f32;
        for (k, s) in series.iter().enumerate() {
            let c = tone(&p, dark, Some(s["tone"].as_str().unwrap_or(&format!("c{}", k % 8 + 1))));
            if line {
                let pts: Vec<egui::Pos2> = (0..x.len()).filter_map(|i| vals(s, i).map(|v| egui::pos2(plot.left() + step * (i as f32 + 0.5), yof(v)))).collect();
                painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, c)));
                for pt in pts {
                    painter.circle_filled(pt, 2.5, c);
                }
            } else {
                let group = step * 0.72;
                let bw = group / series.len() as f32;
                for i in 0..x.len() {
                    if let Some(v) = vals(s, i) {
                        let x0 = plot.left() + step * i as f32 + (step - group) / 2.0 + bw * k as f32;
                        let r = egui::Rect::from_min_max(egui::pos2(x0 + 1.0, yof(v)), egui::pos2(x0 + bw - 1.0, plot.bottom()));
                        painter.rect_filled(r, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, c);
                    }
                }
            }
        }
        if let Some(pos) = resp.hover_pos().filter(|p| plot.x_range().contains(p.x)) {
            let i = (((pos.x - plot.left()) / step) as usize).min(x.len() - 1);
            let cx = plot.left() + step * (i as f32 + 0.5);
            painter.vline(cx, plot.y_range(), Stroke::new(1.0, p.ring.gamma_multiply(0.5)));
            let lines: Vec<String> = series
                .iter()
                .map(|s| format!("{}: {}{unit}", text_of(&s["name"]), vals(s, i).map(|v| text_of(&serde_json::json!(v))).unwrap_or("–".into())))
                .collect();
            resp.on_hover_text(format!("{}\n{}", x[i], lines.join("\n")));
        }
    }

    fn action(&mut self, ui: &mut Ui, n: &Value) {
        let p = pal(ui);
        let automation = n["automation"].as_str().unwrap_or("").to_string();
        let label = text_of(&n["label"]);
        let id = action_item_id(self.automation, self.run_id, n);
        let last = self.action_runs.get(&id);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                let busy = last.is_some_and(|r| matches!(r.status, RunStatus::Queued | RunStatus::Running));
                let done = last.is_some_and(|r| r.status == RunStatus::Succeeded);
                let mut fire = false;
                if busy {
                    ui.add_enabled(false, egui::Button::new(RichText::new(&label).family(medium())));
                    ui.spinner();
                    ui.label(RichText::new("running…").size(12.0).color(p.muted_fg));
                } else if done {
                    ui.add_enabled(false, egui::Button::new(RichText::new(format!("{label}: done")).family(medium())));
                    if ui.button("Run again").on_hover_text("Starts it once more with the same input").clicked() {
                        fire = true;
                    }
                } else if widgets::primary_button(ui, &label).on_hover_text(format!("Starts the `{automation}` automation")).clicked() {
                    fire = true;
                }
                if let Some(r) = last {
                    widgets::status_tag(ui, r.status);
                    let link = ui.add(egui::Label::new(RichText::new(format!("{} · {}", r.id, r.result.as_deref().map(first_line).unwrap_or_default())).size(12.0).color(p.muted_fg)).truncate().sense(Sense::click()));
                    if link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.events.push(Event::OpenRun(r.id.clone()));
                    }
                }
                if fire {
                    let mut fields = match &n["input"] {
                        Value::Object(m) => m.clone(),
                        Value::Null => serde_json::Map::new(),
                        other => [("input".to_string(), other.clone())].into_iter().collect(),
                    };
                    fields.insert("title".into(), Value::String(format!("{label} · {}", self.title)));
                    fields.insert(
                        "snapshot".into(),
                        serde_json::json!({ "automation": self.automation, "run_id": self.run_id, "title": self.title }),
                    );
                    let item = kiwi_connector_sdk::Item { id: id.clone(), rev: chrono::Local::now().to_rfc3339(), fields };
                    self.events.push(Event::Action { automation: automation.clone(), item });
                }
            });
            if let Some(d) = n.get("detail") {
                ui.label(RichText::new(text_of(d)).size(12.0).color(p.muted_fg));
            }
        });
    }

    fn lookup_pick(&mut self, ui: &mut Ui, n: &Value, path: &str) {
        let p = pal(ui);
        let table = n["table"].as_str().unwrap_or("").to_string();
        let key = n["key"].as_str().unwrap_or("").to_string();
        let options = n["options"].as_array().cloned().unwrap_or_default();
        let current = self.lookups.get(&table).and_then(|rows| rows.get(&key)).cloned();
        ui.horizontal(|ui| {
            if let Some(l) = n.get("label") {
                ui.label(RichText::new(text_of(l)).size(13.0).color(p.fg));
            }
            let shown = match &current {
                Some(v) => kiwi_core::lookup::label(v),
                None => "Choose…".to_string(),
            };
            egui::ComboBox::from_id_salt(("dash-pick", self.run_id, path)).selected_text(shown).width(260.0).show_ui(ui, |ui| {
                for o in &options {
                    let value = o["value"].clone();
                    let selected = current.as_ref() == Some(&value);
                    if ui.selectable_label(selected, text_of(&o["label"])).clicked() && !selected {
                        self.events.push(Event::Pick { table: table.clone(), key: key.clone(), value: Some(value) });
                    }
                }
                if current.is_some() && ui.selectable_label(false, RichText::new("Clear").color(p.muted_fg)).clicked() {
                    self.events.push(Event::Pick { table: table.clone(), key: key.clone(), value: None });
                }
            });
            if current.is_some() {
                widgets::tag(ui, &format!("in {table}"), OK);
            }
        });
    }
}

fn first_line(s: &str) -> String {
    let l = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if l.chars().count() > 80 {
        format!("{}…", l.chars().take(79).collect::<String>())
    } else {
        l.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{DARK, LIGHT};

    /// Every tone, at every fill a cell can have, gets a label that passes
    /// WCAG AA (4.5:1), and so does toned text on a card.
    #[test]
    fn labels_and_toned_text_are_readable() {
        let tones = ["neutral", "accent", "good", "warn", "bad", "info", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8"];
        for (p, dark) in [(LIGHT, false), (DARK, true)] {
            for t in tones {
                for i in 1..=20 {
                    let v = i as f32 / 20.0;
                    let bg = cell_fill(&p, dark, tone(&p, dark, Some(t)), v);
                    let c = contrast(cell_text(tone(&p, dark, Some(t)), bg), bg);
                    assert!(c >= 4.5, "{t} at {v} (dark {dark}): {c:.2}");
                }
                let c = contrast(tone_text(&p, dark, Some(t)), p.card);
                assert!(c >= 4.5, "{t} as text (dark {dark}): {c:.2}");
            }
        }
    }
}
