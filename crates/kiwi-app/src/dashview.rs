//! Draws a dashboard snapshot: primitives only (components were expanded
//! when the run published it), styled with the app's own theme tokens.

use crate::widgets::{self, medium, pal, semibold, Pal, ERR, OK};
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, Sense, Stroke, Ui};
use kiwi_core::db::{Run, RunStatus};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::RwLock;

/// Tone colors from the `dashboard_tones` setting: tone → (light, dark).
static TONE_OVERRIDES: RwLock<BTreeMap<String, (u32, u32)>> = RwLock::new(BTreeMap::new());

/// Use the `dashboard_tones` setting; entries that don't parse are skipped
/// (`settings_set` checks them, so only hand edits can be wrong).
pub fn set_tone_overrides(tones: &BTreeMap<String, String>) {
    let parsed = tones.iter().filter_map(|(t, c)| kiwi_core::dashboard::parse_tone_color(c).ok().map(|v| (t.clone(), v))).collect();
    if let Ok(mut o) = TONE_OVERRIDES.write() {
        *o = parsed;
    }
}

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
    let name = t.unwrap_or("neutral");
    if let Some((l, d)) = TONE_OVERRIDES.read().ok().and_then(|o| o.get(name).copied()) {
        return c(l, d);
    }
    builtin_tone(dark, name)
}

/// Kiwi's own color for a tone.
fn builtin_tone(dark: bool, name: &str) -> Color32 {
    let c = |l: u32, d: u32| {
        let v = if dark { d } else { l };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    };
    match name {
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
                let text = styled(&p, dark, &text_of(&n["text"]), s("style"), s("tone"));
                match s("url").filter(|u| kiwi_core::dashboard::is_safe_url(u)) {
                    Some(u) => link(ui, text, u),
                    None => {
                        ui.add(egui::Label::new(text).wrap());
                    }
                }
            }
            "link" => {
                let text = styled(&p, dark, &text_of(&n["text"]), s("style"), s("tone"));
                match s("url").filter(|u| kiwi_core::dashboard::is_safe_url(u)) {
                    Some(u) => link(ui, text, u),
                    None => {
                        ui.add(egui::Label::new(text).wrap());
                    }
                }
            }
            "markdown" => markdown(ui, &p, &text_of(&n["text"])),
            "spark" => {
                let vals = numbers_of(&n["values"]);
                ui.horizontal(|ui| {
                    if let Some(l) = n.get("label") {
                        ui.label(RichText::new(text_of(l)).size(12.0).color(p.muted_fg));
                    }
                    let w = ui.available_width().min(160.0);
                    let c = tone(&p, dark, Some(s("tone").unwrap_or("accent")));
                    spark(ui, &vals, c, s("kind") == Some("bar"), n["min"].as_f64(), n["max"].as_f64(), egui::vec2(w, 24.0));
                });
            }
            "stat" => {
                let stretch = self.stretch.take();
                let url = s("url").filter(|u| kiwi_core::dashboard::is_safe_url(u)).map(String::from);
                let trend = numbers_of(&n["trend"]);
                let framed = Frame::new()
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
                        if trend.len() > 1 {
                            let c = tone(&p, dark, Some(s("tone").unwrap_or("accent")));
                            spark(ui, &trend, c, false, None, None, egui::vec2(ui.available_width(), 26.0));
                        }
                        self.fill_to(ui, stretch);
                    });
                if let Some(u) = url {
                    let r = framed.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.hovered() {
                        ui.painter().rect_stroke(r.rect, 10.0, Stroke::new(1.0, p.fg.gamma_multiply(0.4)), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(u));
                    }
                }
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
                let longest = rows.iter().map(|r| cell_width(&r[key])).max().unwrap_or(0);
                header.max(longest).clamp(4, 48) as f32
            })
            .collect();
        let sum: f32 = weights.iter().sum();
        let inner = total - 16.0;
        let widths: Vec<f32> = weights.iter().map(|w| inner * w / sum).collect();
        let cell = |ui: &mut Ui, col: &Value, w: f32, content: Cell| {
            let align = match col["align"].as_str() {
                Some("end") => egui::Align::Max,
                Some("center") => egui::Align::Center,
                _ => egui::Align::Min,
            };
            ui.allocate_ui_with_layout(egui::vec2(w - 12.0, 20.0), egui::Layout::top_down(align), |ui| {
                ui.set_width(w - 12.0);
                match content {
                    Cell::Text(text) => {
                        ui.add(egui::Label::new(text).wrap());
                    }
                    Cell::Link(text, url) => link(ui, text, &url),
                    Cell::Spark(vals, c) => spark(ui, &vals, c, false, None, None, egui::vec2((w - 12.0).min(120.0), 18.0)),
                }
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
                        cell(ui, c, *w, Cell::Text(RichText::new(label).size(12.0).family(medium()).color(p.muted_fg)));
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
                            let v = &row[key];
                            let content = if let Some(sp) = v.get("spark") {
                                Cell::Spark(numbers_of(sp), tone(&p, dark, Some(v["tone"].as_str().unwrap_or("accent"))))
                            } else if v.is_object() {
                                let text = styled(&p, dark, &text_of(&v["text"]), c["style"].as_str(), v["tone"].as_str());
                                match v["url"].as_str().filter(|u| kiwi_core::dashboard::is_safe_url(u)) {
                                    Some(u) => Cell::Link(text, u.to_string()),
                                    None => Cell::Text(text),
                                }
                            } else {
                                Cell::Text(styled(&p, dark, &text_of(v), c["style"].as_str(), None))
                            };
                            cell(ui, c, *w, content);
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
        let kind = n["kind"].as_str().unwrap_or("bar");
        let unit = n["unit"].as_str().unwrap_or("");
        let h = n["height"].as_f64().unwrap_or(180.0).clamp(80.0, 600.0) as f32;
        if x.is_empty() || series.is_empty() {
            return;
        }
        if matches!(kind, "pie" | "donut") {
            return self.pie(ui, n, &x, &series[0], kind == "donut", unit, h);
        }
        let line = kind == "line";
        let stacked = n["stacked"].as_bool().unwrap_or(false);
        let vals = |s: &Value, i: usize| s["values"].get(i).and_then(Value::as_f64);
        let color = |k: usize, s: &Value| tone(&p, dark, Some(s["tone"].as_str().unwrap_or(&format!("c{}", k % 8 + 1))));
        // Stacked: each series sits on the ones before it.
        let base = |k: usize, i: usize| -> f64 { if stacked { series[..k].iter().filter_map(|s| vals(s, i)).sum() } else { 0.0 } };
        let mut tops: Vec<f64> = vec![];
        for (k, s) in series.iter().enumerate() {
            for i in 0..x.len() {
                if let Some(v) = vals(s, i) {
                    tops.push(base(k, i) + v);
                }
            }
        }
        let data_lo = tops.iter().copied().fold(0.0, f64::min);
        let data_hi = tops.iter().copied().fold(0.0, f64::max);
        let lo = n["min"].as_f64().unwrap_or(data_lo);
        let hi = n["max"].as_f64().unwrap_or(data_hi).max(lo + 1e-9);
        // Legend.
        if series.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                for (k, s) in series.iter().enumerate() {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, color(k, s));
                    ui.label(RichText::new(text_of(&s["name"])).size(12.0).color(p.muted_fg));
                    ui.add_space(8.0);
                }
            });
        }
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h + 20.0), Sense::hover());
        let plot = egui::Rect::from_min_max(rect.min + egui::vec2(36.0, 4.0), rect.max - egui::vec2(0.0, 20.0));
        let painter = ui.painter_at(rect);
        let yof = |v: f64| plot.bottom() - plot.height() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        // Grid lines at min, middle and max.
        for f in [0.0, 0.5, 1.0] {
            let v = lo + (hi - lo) * f;
            let y = yof(v);
            painter.hline(plot.x_range(), y, Stroke::new(1.0, p.border.gamma_multiply(if f == 0.0 { 1.0 } else { 0.6 })));
            painter.text(egui::pos2(plot.left() - 6.0, y), egui::Align2::RIGHT_CENTER, format!("{}{unit}", fmt_num(v)), FontId::new(10.0, FontFamily::Proportional), p.muted_fg);
        }
        let step = plot.width() / x.len() as f32;
        let label_every = ((x.len() as f32 * 40.0 / plot.width()).ceil() as usize).max(1);
        for (i, l) in x.iter().enumerate() {
            if i % label_every == 0 {
                painter.text(egui::pos2(plot.left() + step * (i as f32 + 0.5), plot.bottom() + 4.0), egui::Align2::CENTER_TOP, l, FontId::new(10.0, FontFamily::Proportional), p.muted_fg);
            }
        }
        let zero = yof(0.0_f64.clamp(lo, hi));
        for (k, s) in series.iter().enumerate() {
            let c = color(k, s);
            if line {
                let pts: Vec<egui::Pos2> = (0..x.len()).filter_map(|i| vals(s, i).map(|v| egui::pos2(plot.left() + step * (i as f32 + 0.5), yof(base(k, i) + v)))).collect();
                painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, c)));
                for pt in pts {
                    painter.circle_filled(pt, 2.5, c);
                }
            } else {
                let group = step * 0.72;
                let bw = if stacked { group } else { group / series.len() as f32 };
                for i in 0..x.len() {
                    if let Some(v) = vals(s, i) {
                        let x0 = plot.left() + step * i as f32 + (step - group) / 2.0 + if stacked { 0.0 } else { bw * k as f32 };
                        let (from, to) = if stacked { (yof(base(k, i)), yof(base(k, i) + v)) } else { (zero, yof(v)) };
                        let r = egui::Rect::from_two_pos(egui::pos2(x0 + 1.0, from), egui::pos2(x0 + bw - 1.0, to));
                        let top = !stacked || k == series.len() - 1;
                        let radius = if top && v >= 0.0 { CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 } } else { CornerRadius::ZERO };
                        painter.rect_filled(r, radius, c);
                    }
                }
            }
        }
        if let Some(pos) = resp.hover_pos().filter(|p| plot.x_range().contains(p.x)) {
            let i = (((pos.x - plot.left()) / step) as usize).min(x.len() - 1);
            let cx = plot.left() + step * (i as f32 + 0.5);
            painter.vline(cx, plot.y_range(), Stroke::new(1.0, p.ring.gamma_multiply(0.5)));
            let mut lines: Vec<String> = series.iter().map(|s| format!("{}: {}{unit}", text_of(&s["name"]), vals(s, i).map(fmt_num).unwrap_or("–".into()))).collect();
            if stacked && series.len() > 1 {
                lines.push(format!("Total: {}{unit}", fmt_num(series.iter().filter_map(|s| vals(s, i)).sum())));
            }
            resp.on_hover_text(format!("{}\n{}", x[i], lines.join("\n")));
        }
    }

    /// A pie or donut: one slice per `x` label, with a legend beside it.
    #[allow(clippy::too_many_arguments)]
    fn pie(&mut self, ui: &mut Ui, n: &Value, x: &[String], series: &Value, donut: bool, unit: &str, h: f32) {
        let p = pal(ui);
        let dark = ui.visuals().dark_mode;
        let values: Vec<f64> = (0..x.len()).map(|i| series["values"].get(i).and_then(Value::as_f64).unwrap_or(0.0).max(0.0)).collect();
        let total: f64 = values.iter().sum();
        let tones = n["tones"].as_array();
        let color = |i: usize| tone(&p, dark, Some(tones.and_then(|t| t.get(i)).and_then(Value::as_str).unwrap_or(&format!("c{}", i % 8 + 1))));
        let size = h.min(ui.available_width() * 0.5);
        ui.horizontal_top(|ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
            let center = rect.center();
            let outer = size / 2.0 - 2.0;
            let inner = if donut { outer * 0.58 } else { 0.0 };
            let painter = ui.painter_at(rect);
            if total <= 0.0 {
                painter.circle_stroke(center, outer, Stroke::new(1.0, p.border));
                return;
            }
            let tau = std::f32::consts::TAU;
            let start = -std::f32::consts::FRAC_PI_2;
            let mut a0 = start;
            let mut ranges = vec![];
            for (i, v) in values.iter().enumerate() {
                let sweep = (*v / total) as f32 * tau;
                if sweep <= 0.0 {
                    ranges.push((a0, a0));
                    continue;
                }
                let c = color(i);
                let steps = ((sweep / tau) * 96.0).ceil().max(2.0) as usize;
                let mut mesh = egui::Mesh::default();
                for s in 0..=steps {
                    let a = a0 + sweep * s as f32 / steps as f32;
                    let dir = egui::vec2(a.cos(), a.sin());
                    mesh.colored_vertex(center + dir * outer, c);
                    mesh.colored_vertex(center + dir * inner, c);
                }
                for s in 0..steps as u32 {
                    let b = s * 2;
                    mesh.add_triangle(b, b + 1, b + 2);
                    mesh.add_triangle(b + 1, b + 3, b + 2);
                }
                painter.add(egui::Shape::mesh(mesh));
                // A thin gap between slices, in the card's color.
                if values.iter().filter(|v| **v > 0.0).count() > 1 {
                    let dir = egui::vec2(a0.cos(), a0.sin());
                    painter.line_segment([center + dir * inner, center + dir * (outer + 1.0)], Stroke::new(1.5, p.card));
                }
                ranges.push((a0, a0 + sweep));
                a0 += sweep;
            }
            if donut {
                painter.text(center, egui::Align2::CENTER_CENTER, format!("{}{unit}", fmt_num(total)), FontId::new(16.0, semibold()), p.fg);
            }
            if let Some(pos) = resp.hover_pos() {
                let d = pos - center;
                if d.length() <= outer && d.length() >= inner {
                    let mut a = d.y.atan2(d.x);
                    while a < start {
                        a += tau;
                    }
                    if let Some(i) = ranges.iter().position(|(from, to)| a >= *from && a < *to) {
                        resp.on_hover_text(format!("{}: {}{unit} ({:.0}%)", x[i], fmt_num(values[i]), values[i] / total * 100.0));
                    }
                }
            }
        });
        // Legend below: label, value and share.
        ui.horizontal_wrapped(|ui| {
            for (i, l) in x.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, color(i));
                let pct = if total > 0.0 { values[i] / total * 100.0 } else { 0.0 };
                ui.label(RichText::new(format!("{l} · {}{unit} ({pct:.0}%)", fmt_num(values[i]))).size(12.0).color(p.muted_fg));
                ui.add_space(8.0);
            }
        });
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

/// What a table cell shows.
enum Cell {
    Text(RichText),
    Link(RichText, String),
    Spark(Vec<Option<f64>>, Color32),
}

/// Characters a table cell needs, for sizing its column.
fn cell_width(v: &Value) -> usize {
    if v.get("spark").is_some() {
        12
    } else if v.is_object() {
        text_of(&v["text"]).chars().count()
    } else {
        text_of(v).chars().count()
    }
}

fn numbers_of(v: &Value) -> Vec<Option<f64>> {
    v.as_array().into_iter().flatten().map(Value::as_f64).collect()
}

/// A link that opens `url` in the browser; the URL shows on hover.
fn link(ui: &mut Ui, text: RichText, url: &str) {
    let r = ui.add(egui::Label::new(text.underline()).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(url);
    if r.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// A small trend without axes; gaps (`None`) break the line.
fn spark(ui: &mut Ui, vals: &[Option<f64>], c: Color32, bars: bool, min: Option<f64>, max: Option<f64>, size: egui::Vec2) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let known: Vec<f64> = vals.iter().flatten().copied().collect();
    if known.is_empty() {
        return;
    }
    let lo = min.unwrap_or_else(|| if bars { known.iter().copied().fold(0.0, f64::min) } else { known.iter().copied().fold(f64::INFINITY, f64::min) });
    let hi = max.unwrap_or_else(|| known.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let span = (hi - lo).max(1e-9);
    let y = |v: f64| rect.bottom() - 2.0 - (rect.height() - 4.0) * ((v - lo) / span).clamp(0.0, 1.0) as f32;
    let painter = ui.painter_at(rect);
    let n = vals.len().max(1);
    let step = rect.width() / n as f32;
    if bars {
        for (i, v) in vals.iter().enumerate() {
            if let Some(v) = v {
                let x0 = rect.left() + step * i as f32;
                let r = egui::Rect::from_min_max(egui::pos2(x0 + step * 0.15, y(*v)), egui::pos2(x0 + step * 0.85, y(lo.max(0.0).min(hi))));
                painter.rect_filled(r, 1.0, c);
            }
        }
    } else {
        let x = |i: usize| if n == 1 { rect.center().x } else { rect.left() + 2.0 + (rect.width() - 4.0) * i as f32 / (n - 1) as f32 };
        let mut run: Vec<egui::Pos2> = vec![];
        for (i, v) in vals.iter().enumerate() {
            match v {
                Some(v) => run.push(egui::pos2(x(i), y(*v))),
                None => {
                    if run.len() > 1 {
                        painter.add(egui::Shape::line(std::mem::take(&mut run), Stroke::new(1.5, c)));
                    }
                    run.clear();
                }
            }
        }
        if run.len() > 1 {
            painter.add(egui::Shape::line(run, Stroke::new(1.5, c)));
        }
        if let Some((i, Some(v))) = vals.iter().enumerate().rev().find(|(_, v)| v.is_some()) {
            painter.circle_filled(egui::pos2(x(i), y(*v)), 2.0, c);
        }
    }
    if let (Some(first), Some(last)) = (known.first(), known.last()) {
        resp.on_hover_text(format!("{} → {} (low {}, high {})", fmt_num(*first), fmt_num(*last), fmt_num(known.iter().copied().fold(f64::INFINITY, f64::min)), fmt_num(known.iter().copied().fold(f64::NEG_INFINITY, f64::max))));
    }
}

fn fmt_num(f: f64) -> String {
    text_of(&serde_json::json!(f))
}

/// One inline piece of markdown.
#[derive(Debug, PartialEq)]
struct Span {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    url: Option<String>,
}

/// Inline markdown: **bold**, *italic* / _italic_, `code`, [label](url), and `\` escapes.
fn inline_spans(s: &str) -> Vec<Span> {
    let chars: Vec<char> = s.chars().collect();
    let mut out: Vec<Span> = vec![];
    let (mut bold, mut italic) = (false, false);
    let mut buf = String::new();
    let flush = |buf: &mut String, out: &mut Vec<Span>, bold: bool, italic: bool| {
        if !buf.is_empty() {
            out.push(Span { text: std::mem::take(buf), bold, italic, code: false, url: None });
        }
    };
    let find = |from: usize, pat: &[char]| (from..chars.len().saturating_sub(pat.len() - 1)).find(|&j| chars[j..j + pat.len()] == *pat);
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let prev_word = i > 0 && chars[i - 1].is_alphanumeric();
        let next_word = chars.get(i + 1).is_some_and(|c| c.is_alphanumeric());
        match ch {
            '\\' if i + 1 < chars.len() => {
                buf.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '`' => {
                if let Some(end) = find(i + 1, &['`']) {
                    flush(&mut buf, &mut out, bold, italic);
                    out.push(Span { text: chars[i + 1..end].iter().collect(), bold: false, italic: false, code: true, url: None });
                    i = end + 1;
                    continue;
                }
            }
            '*' if chars.get(i + 1) == Some(&'*') => {
                flush(&mut buf, &mut out, bold, italic);
                bold = !bold;
                i += 2;
                continue;
            }
            '*' => {
                flush(&mut buf, &mut out, bold, italic);
                italic = !italic;
                i += 1;
                continue;
            }
            '_' if (!italic && !prev_word && next_word) || (italic && prev_word && !next_word) => {
                flush(&mut buf, &mut out, bold, italic);
                italic = !italic;
                i += 1;
                continue;
            }
            '[' => {
                if let Some(mid) = find(i + 1, &[']', '(']) {
                    if let Some(end) = find(mid + 2, &[')']) {
                        flush(&mut buf, &mut out, bold, italic);
                        let url: String = chars[mid + 2..end].iter().collect();
                        let label: String = chars[i + 1..mid].iter().collect();
                        let safe = kiwi_core::dashboard::is_safe_url(&url);
                        out.push(Span { text: label, bold, italic, code: false, url: safe.then_some(url) });
                        i = end + 1;
                        continue;
                    }
                }
            }
            _ => {}
        }
        buf.push(ch);
        i += 1;
    }
    flush(&mut buf, &mut out, bold, italic);
    out
}

/// One line of inline markdown, wrapping across its pieces, after an
/// optional list marker.
fn inline(ui: &mut Ui, p: &Pal, text: &str, size: f32, strong: bool, marker: Option<&str>) {
    // Rows as tall as the text, not as a button (read when the row starts).
    let keep = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = 0.0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().interact_size.y = keep;
        if let Some(m) = marker {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{m}  ")).size(size).color(p.muted_fg));
        }
        for sp in inline_spans(text) {
            let mut r = RichText::new(&sp.text).size(size).color(p.fg);
            if sp.bold || strong {
                r = r.family(semibold());
            }
            if sp.italic {
                r = r.italics();
            }
            if sp.code {
                r = RichText::new(&sp.text).size(size - 1.0).family(FontFamily::Monospace).color(p.fg).background_color(p.muted);
            }
            match &sp.url {
                Some(u) => link(ui, r, u),
                None => {
                    ui.label(r);
                }
            }
        }
    });
    ui.spacing_mut().interact_size.y = keep;
}

/// Simple markdown: headings, lists, paragraphs and inline styles.
fn markdown(ui: &mut Ui, p: &Pal, text: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let mut para: Vec<&str> = vec![];
        let flush = |ui: &mut Ui, para: &mut Vec<&str>| {
            if !para.is_empty() {
                inline(ui, p, &para.join(" "), 14.0, false, None);
                para.clear();
            }
        };
        for line in text.lines() {
            let t = line.trim();
            let numbered = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()));
            if t.is_empty() {
                flush(ui, &mut para);
                ui.add_space(4.0);
            } else if let Some((level, rest)) = ["### ", "## ", "# "].iter().enumerate().find_map(|(i, h)| t.strip_prefix(h).map(|r| (i, r))) {
                flush(ui, &mut para);
                let size = [14.0, 16.0, 20.0][level];
                ui.add_space(if level == 2 { 6.0 } else { 4.0 });
                inline(ui, p, rest, size, true, None);
            } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                flush(ui, &mut para);
                inline(ui, p, rest, 14.0, false, Some("•"));
            } else if let Some((n, rest)) = numbered {
                flush(ui, &mut para);
                inline(ui, p, rest, 14.0, false, Some(&format!("{n}.")));
            } else {
                para.push(t);
            }
        }
        flush(ui, &mut para);
    });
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

    #[test]
    fn parses_inline_markdown() {
        let spans = inline_spans("a **b** *c* `d` [e](https://x.y) [f](javascript:x) snake_case_name");
        let t: Vec<(&str, bool, bool, bool, Option<&str>)> = spans.iter().map(|s| (s.text.as_str(), s.bold, s.italic, s.code, s.url.as_deref())).collect();
        assert_eq!(
            t,
            [
                ("a ", false, false, false, None),
                ("b", true, false, false, None),
                (" ", false, false, false, None),
                ("c", false, true, false, None),
                (" ", false, false, false, None),
                ("d", false, false, true, None),
                (" ", false, false, false, None),
                ("e", false, false, false, Some("https://x.y")),
                (" ", false, false, false, None),
                ("f", false, false, false, None),
                (" snake_case_name", false, false, false, None),
            ]
        );
        assert_eq!(inline_spans("\\*not italic\\*")[0].text, "*not italic*");
    }

    /// Only this test sets overrides (others read tones in parallel), and
    /// it uses a tone no other test checks.
    #[test]
    fn tone_overrides_apply() {
        let p = LIGHT;
        set_tone_overrides(&[("no-such-tone".to_string(), "#010203/#040506".to_string()), ("c1".to_string(), "bad".to_string())].into());
        assert_eq!(tone(&p, false, Some("no-such-tone")), Color32::from_rgb(1, 2, 3));
        assert_eq!(tone(&p, true, Some("no-such-tone")), Color32::from_rgb(4, 5, 6));
        assert_eq!(tone(&p, false, Some("c1")), builtin_tone(false, "c1"), "a bad color is skipped");
        set_tone_overrides(&BTreeMap::new());
        assert_eq!(tone(&p, false, Some("no-such-tone")), builtin_tone(false, "neutral"));
    }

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
