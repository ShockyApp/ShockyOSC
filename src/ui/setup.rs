//! Setup: connection, limits, shocker names and ports.
use super::widgets::{Named, card, dim, length};
use super::{App, ERROR};
use crate::config::MAX_INTENSITY;
use crate::hub::{Login, server_url};
use crate::rules::ALL;
use eframe::egui::{self, DragValue, Grid, RichText, Slider, TextEdit, Ui};

impl App {
    pub(super) fn setup_page(&mut self, ui: &mut Ui) {
        let (hub, status) = self.core.with(|e, _| (e.hub.clone(), e.hub_status.clone()));

        super::widgets::heading(ui, "Setup");
        card(ui, |ui| {
            title(ui, "1. Connect to Shocky");
            Grid::new("login").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Server");
                let server = TextEdit::singleline(&mut self.draft.server).hint_text("shocky.app");
                ui.add(server.desired_width(300.0)).named("Server");
                ui.end_row();
                ui.label("API key");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.draft.key).password(true).desired_width(300.0))
                        .named("API key");
                    let typed = !self.draft.server.trim().is_empty();
                    if ui.add_enabled(typed, egui::Button::new("Get a key")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(server_url(&self.draft.server)));
                    }
                });
                ui.end_row();
            });
            dim(ui, "On the website, open the API tab and make a key with the read and control permissions.");
            ui.horizontal(|ui| {
                let button = super::widgets::primary(if hub.is_some() { "Reconnect" } else { "Connect" });
                if ui.add_enabled(!self.draft.server.trim().is_empty(), button).clicked() {
                    self.draft = Login { server: server_url(&self.draft.server), key: self.draft.key.trim().into() };
                    (self.cfg.server, self.cfg.api_key) = (self.draft.server.clone(), self.draft.key.clone());
                    self.login.send_replace(self.draft.clone());
                }
                ui.label(status);
            });
            if self.draft.server.trim().starts_with("http://") {
                ui.colored_label(ERROR, "http:// sends your key unencrypted. Only use it on your own network.");
            }
            if hub.as_ref().is_some_and(|h| !h.listening) {
                dim(ui, "This key can't read, so shocks from other people won't show on your avatar.");
            }
        });

        card(ui, |ui| {
            title(ui, "2. Set your limits");
            dim(ui, "Nothing this app sends can go over these, whatever the game asks for.");
            Grid::new("limits").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Max intensity");
                ui.add(Slider::new(&mut self.cfg.max_intensity, 1..=MAX_INTENSITY).suffix("%")).named("Max intensity");
                ui.end_row();
                ui.label("Max length");
                length(ui, &mut self.cfg.max_duration_ms).named("Max length");
                ui.end_row();
            });
            if let Some(l) = hub.as_ref().and_then(|h| h.limits.as_ref()) {
                let secs = f64::from(l.max_duration_ms) / 1000.0;
                dim(ui, format!("Your API key allows up to {}% for {secs:.1} s.", l.max_intensity));
            }
        });

        card(ui, |ui| {
            title(ui, "3. Name your shockers");
            dim(ui, "Use the names on your avatar: for Shocky/Shock/leftleg, type leftleg. Capitals matter.");
            let shockers = hub.as_ref().map(|h| h.shockers.as_slice()).unwrap_or_default();
            if shockers.is_empty() {
                dim(ui, "Connect to see your shockers.");
            }
            Grid::new("names").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                for s in shockers {
                    ui.label(if s.online { s.name.clone() } else { format!("{} (offline)", s.name) });
                    let name = self.cfg.names.entry(s.id).or_default();
                    let tip = "For several names, put commas between them. Shockers with the same name go off together";
                    // One cell: a grid squashes a text box that isn't in its last column
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(name).desired_width(240.0))
                            .named(&format!("{} on your avatar", s.name))
                            .on_hover_text(tip);
                        if let Some(r) = self.core.with(|e, _| e.route(s)) {
                            dim(ui, r.to_string());
                        }
                    });
                    ui.end_row();
                }
            });
            if self.cfg.names.values().any(|n| n.split(',').any(|n| n.trim() == ALL)) {
                ui.colored_label(ERROR, "\"all\" can't be used as a name.");
            }
        });

        ui.collapsing("VRChat connection", |ui| {
            Grid::new("ports").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Find VRChat");
                let mut auto = self.cfg.listen_port == 0;
                if ui.checkbox(&mut auto, "Automatically").changed() {
                    self.cfg.listen_port = if auto { 0 } else { 9001 };
                }
                ui.end_row();
                if !auto {
                    ui.label("Listening port");
                    ui.add(DragValue::new(&mut self.cfg.listen_port).range(1..=65535)).named("Listening port");
                    ui.end_row();
                }
                ui.label("VRChat's port");
                ui.add(DragValue::new(&mut self.cfg.send_port).range(1..=65535)).named("VRChat's port");
                ui.end_row();
            });
            dim(ui, "Only change this if VRChat doesn't connect. Restart the app afterwards.");
        });
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(15.0));
}
