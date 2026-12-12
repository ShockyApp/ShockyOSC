//! The window. One file per page; widgets.rs has the shared controls.
//!
//! Pages edit `cfg` and `rules` directly. Changes are saved and handed to the engine once they settle.
mod feedback;
mod setup;
mod share;
mod triggers;
mod widgets;

use crate::Core;
use crate::config::{Config, Store};
use crate::hub::Login;
use crate::rules::Rules;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontId, Layout, Margin, RichText, Stroke, TextStyle, vec2,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use widgets::{Detect, dim, dot};

// Same palette as the Shocky website
const DEEP: Color32 = Color32::from_rgb(18, 19, 23);
const BG: Color32 = Color32::from_rgb(16, 17, 20);
const CARD: Color32 = Color32::from_rgb(27, 29, 34);
const RAISED: Color32 = Color32::from_rgb(41, 43, 50);
const HOVER: Color32 = Color32::from_rgb(42, 42, 45);
const LINE: Color32 = Color32::from_rgb(52, 54, 61);
const TEXT: Color32 = Color32::from_rgb(245, 245, 246);
const MUTED: Color32 = Color32::from_rgb(173, 177, 188);
const ACCENT: Color32 = Color32::from_rgb(255, 185, 79);
const OK: Color32 = Color32::from_rgb(105, 223, 172);
const ERROR: Color32 = Color32::from_rgb(255, 146, 150);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Triggers,
    Setup,
}

struct App {
    core: Arc<Core>,
    store: Store,
    login: watch::Sender<Login>,
    cfg: Config,
    rules: Rules,
    /// What's saved and running. Differs from `cfg` and `rules` while something is being edited.
    applied: (Config, Rules),
    edited: Option<Instant>,
    values_changed: Option<Instant>,
    page: Page,
    open_trigger: Option<usize>,
    /// "What it does" is unfolded in the open trigger.
    details: bool,
    detect: Option<Detect>,
    picking: Option<share::Picking>,
    error: Option<String>,
    /// Login boxes, applied with Connect.
    draft: Login,
}

pub fn run(
    core: Arc<Core>,
    store: Store,
    cfg: Config,
    rules: Rules,
    login: watch::Sender<Login>,
) -> Result<(), String> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).map_err(|e| e.to_string())?;
    let viewport = egui::ViewportBuilder::default().with_inner_size([640.0, 680.0]).with_min_inner_size([600.0, 400.0]);
    let options = eframe::NativeOptions { viewport: viewport.with_icon(icon), ..Default::default() };
    let app = App::new(core, store, cfg, rules, login);
    let start = |cc: &eframe::CreationContext| -> Result<Box<dyn eframe::App>, _> {
        theme(&cc.egui_ctx);
        Ok(Box::new(app))
    };
    eframe::run_native("Shocky OSC", options, Box::new(start)).map_err(|e| format!("Can't open the window: {e}"))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.ctx().request_repaint_after(Duration::from_millis(150)); // live status, values and Detect
        self.draw(ui);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.cfg.values = self.core.with(|e, _| e.values().clone());
        self.apply();
    }
}

impl App {
    fn new(core: Arc<Core>, store: Store, cfg: Config, rules: Rules, login: watch::Sender<Login>) -> Self {
        App {
            page: if cfg.api_key.is_empty() { Page::Setup } else { Page::Triggers },
            open_trigger: (rules.triggers.len() == 1).then_some(0),
            details: false,
            draft: Login { server: cfg.server.clone(), key: cfg.api_key.clone() },
            applied: (cfg.clone(), rules.clone()),
            core,
            store,
            login,
            cfg,
            rules,
            edited: None,
            values_changed: None,
            detect: None,
            picking: None,
            error: None,
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        self.file_picked();
        let bar = egui::Frame::new().fill(CARD).inner_margin(Margin::symmetric(12, 7));
        egui::Panel::top("bar").frame(bar).show(ui, |ui| self.bar(ui));
        let body = egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(12, 10));
        egui::CentralPanel::default().frame(body).show(ui, |ui| {
            if let Some(e) = self.error.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(ERROR, e);
                    if ui.small_button("Dismiss").clicked() {
                        self.error = None;
                    }
                });
                ui.add_space(8.0);
            }
            egui::ScrollArea::vertical().id_salt(self.page as u8).auto_shrink(false).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(992.0));
                match self.page {
                    Page::Triggers => self.triggers_page(ui),
                    Page::Setup => self.setup_page(ui),
                }
            });
        });
        let busy = ui.input(|i| i.pointer.any_down());
        self.save_when_settled(busy);
    }

    fn bar(&mut self, ui: &mut egui::Ui) {
        let (hub_ok, status, route, osc) = self.core.with(|e, now| {
            let working = e.hub.as_ref().is_some_and(|h| h.limits.is_some());
            (working, e.hub_status.clone(), e.slowest_route(), e.last_osc.map(|t| (now - t).as_secs()))
        });
        ui.horizontal(|ui| {
            for (page, name) in [(Page::Triggers, "Triggers"), (Page::Setup, "Setup")] {
                let tab = if self.page == page {
                    Button::new(RichText::new(name).color(ACCENT).strong()).fill(RAISED)
                } else {
                    Button::new(RichText::new(name).color(MUTED)).frame(false)
                };
                if ui.add(tab).clicked() {
                    (self.page, self.detect) = (page, None);
                }
            }
            ui.add_space(4.0);
            dot(ui, hub_ok, "Shocky").on_hover_text(status);
            if let Some(r) = route {
                let how = if r.local { "Straight to your ESP32" } else { "Through the server to your ESP32" };
                dim(ui, r.to_string()).on_hover_text(format!("{how} and back. With several, this is the slowest"));
            }
            ui.add_space(8.0);
            let tip = match osc {
                None => "Nothing heard from VRChat yet. In the game, turn on OSC in the action menu".into(),
                Some(s) => format!("Last heard from VRChat {s} s ago"),
            };
            dot(ui, osc.is_some_and(|s| s < 60), "VRChat").on_hover_text(tip);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let stop = Button::new(RichText::new("Stop").size(15.0).strong().color(DEEP)).fill(TEXT);
                if ui.add(stop.min_size(vec2(84.0, 32.0))).on_hover_text("Stop every shocker now").clicked() {
                    self.core.with(|e, now| e.stop_all(now));
                }
            });
        });
    }

    fn save_when_settled(&mut self, busy: bool) {
        // The game changes these by itself: save them, but there's nothing to hand back to the engine
        let values = self.core.with(|e, _| (*e.values() != self.cfg.values).then(|| e.values().clone()));
        if let Some(values) = values {
            self.cfg.values = values.clone();
            self.applied.0.values = values;
            self.values_changed = Some(Instant::now());
        }
        if self.values_changed.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            self.values_changed = None;
            self.error = self.store.save(&self.applied.0, &self.applied.1).err().or(self.error.take());
        }
        if self.cfg == self.applied.0 && self.rules == self.applied.1 {
            self.edited = None;
        } else if self.edited.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(400) && !busy {
            self.apply();
        }
    }

    /// Save everything and hand it to the engine.
    fn apply(&mut self) {
        if let Err(e) = self.store.save(&self.cfg, &self.rules) {
            self.error = Some(e);
        }
        self.applied = (self.cfg.clone(), self.rules.clone());
        self.edited = None;
        self.core.with(|e, now| e.configure(self.cfg.clone(), self.rules.clone(), now));
    }
}

fn theme(ctx: &egui::Context) {
    // Windows' own font when it's there
    if let Ok(segoe) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(segoe)));
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
        ctx.set_fonts(fonts);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        for (style, size) in [(TextStyle::Body, 14.0), (TextStyle::Button, 14.0), (TextStyle::Small, 13.0)] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(9.0, 4.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.slider_width = 200.0;
        s.spacing.icon_width = 18.0;
        let v = &mut s.visuals;
        (v.panel_fill, v.window_fill, v.extreme_bg_color, v.faint_bg_color) = (BG, CARD, DEEP, CARD);
        v.window_stroke = Stroke::new(1.0, LINE);
        v.weak_text_color = Some(MUTED);
        v.hyperlink_color = TEXT;
        v.error_fg_color = ERROR;
        v.slider_trailing_fill = true;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        let w = &mut v.widgets;
        for (state, fill) in
            [(&mut w.inactive, RAISED), (&mut w.hovered, HOVER), (&mut w.active, HOVER), (&mut w.open, HOVER)]
        {
            (state.bg_fill, state.weak_bg_fill) = (fill, fill);
            state.fg_stroke = Stroke::new(1.0, TEXT);
            state.bg_stroke = Stroke::new(1.0, LINE);
            state.corner_radius = CornerRadius::same(6);
            state.expansion = 0.0;
        }
        w.hovered.bg_stroke.color = Color32::from_rgb(82, 86, 96);
        w.active.bg_stroke.color = ACCENT; // also the keyboard focus ring
        w.noninteractive.fg_stroke.color = TEXT;
        w.noninteractive.bg_stroke.color = LINE;
    });
}

#[cfg(test)]
mod tests;
