//! Feedback: what the app tells the avatar.
use super::App;
use super::widgets::{self, choose, dim, param, row};
use crate::rules::{ALL, Kind, Output, Source};
use eframe::egui::Ui;

const SOURCES: &[(Source, &str)] = &[
    (Source::Active, "running"),
    (Source::Cooldown, "busy or cooling down"),
    (Source::Online, "online"),
    (Source::Intensity, "at this intensity"),
];

impl App {
    pub(super) fn feedback(&mut self, ui: &mut Ui) {
        dim(ui, "Avatar parameters this app sets. Includes shocks from the website and share links.");
        let mut remove = None;
        for (i, o) in self.rules.outputs.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                row(ui, "Set", |ui| {
                    let id = format!("output-{i}");
                    if let Some(kind) = param(ui, &self.core, &mut self.detect, &id, &mut o.param, &self.cfg) {
                        o.kind = kind;
                    }
                });
                row(ui, "When", |ui| {
                    ui.horizontal(|ui| {
                        widgets::shockers(ui, &o.param, &mut o.shockers, &self.cfg);
                        ui.label("is");
                        if choose(ui, "Shows", &mut o.source, SOURCES) && o.source == Source::Intensity {
                            o.kind = Kind::Float;
                        }
                    });
                });
                row(ui, "As", |ui| {
                    choose(ui, "Type", &mut o.kind, widgets::KINDS);
                    if widgets::delete(ui, "feedback parameter", &o.param) {
                        remove = Some(i);
                    }
                });
                ui.separator();
            });
        }
        if ui.button("Add feedback").clicked() {
            let new = Output { param: String::new(), kind: Kind::Bool, source: Source::Active, shockers: ALL.into() };
            self.rules.outputs.push(new);
        }
        if let Some(i) = remove {
            self.rules.outputs.remove(i);
            self.detect = None;
        }
    }
}
