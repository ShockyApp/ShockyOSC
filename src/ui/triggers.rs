//! The main page: triggers, feedback and what happened recently.
use super::widgets::{self, Named, card, choose, param, row, seconds};
use super::{App, MUTED};
use crate::rules::{ALL, Action, Amount, Controls, Num, Range, Rules, TOUCH, Trigger, When};
use eframe::egui::{Align, CollapsingHeader, Grid, Label, Layout, RichText, TextEdit, Ui};

const ACTIONS: &[(Action, &str)] =
    &[(Action::Shock, "Shock"), (Action::Vibrate, "Vibrate"), (Action::Beep, "Beep"), (Action::Stop, "Stop")];
const WHENS: &[(When, &str)] =
    &[(When::Press, "It turns on"), (When::Release, "It turns off"), (When::Hold, "It's on, until let go")];

impl App {
    pub(super) fn triggers_page(&mut self, ui: &mut Ui) {
        let mut added = false;
        ui.horizontal(|ui| {
            widgets::heading(ui, "Triggers");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(widgets::primary("Add trigger")).clicked() {
                    added = true;
                    self.detect = None;
                    self.rules.triggers.push(Trigger {
                        name: "New trigger".into(),
                        enabled: true,
                        param: String::new(),
                        when: When::Press,
                        after_ms: 0,
                        grace_ms: Default::default(),
                        threshold: Default::default(),
                        action: Action::Vibrate,
                        shockers: ALL.into(),
                        intensity: Amount::One(Num::Fixed(10)),
                        duration_ms: Amount::One(Num::Fixed(1000)),
                        cooldown_ms: 3000,
                    });
                    (self.open_trigger, self.details) = (Some(self.rules.triggers.len() - 1), true);
                }
            });
        });
        let (mut remove, mut test) = (None, None);
        if self.cfg.all_names().is_empty() && self.rules.triggers.iter().any(Trigger::per_name) {
            ui.label("To start, connect and name your shockers under Setup.");
        }
        for (i, t) in self.rules.triggers.iter_mut().enumerate() {
            let open = self.open_trigger == Some(i);
            if added && open {
                ui.scroll_to_cursor(Some(Align::TOP));
            }
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut t.enabled, "").on_hover_text("On or off").named(&format!("{} on", t.name));
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 80.0).max(1.0));
                        ui.label(
                            RichText::new(if t.name.is_empty() { "Unnamed" } else { &t.name }).size(15.0).strong(),
                        );
                        if !open {
                            ui.label(RichText::new(summary(t)).color(MUTED));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(if open { "Close" } else { "Edit" }).clicked() {
                            self.open_trigger = if open { None } else { Some(i) };
                            (self.details, self.detect) = (false, None);
                        }
                    });
                });
                if !open {
                    return;
                }
                ui.push_id(i, |ui| {
                    let details = CollapsingHeader::new("What it does").open(Some(self.details)).show(ui, |ui| {
                        row(ui, "Name", |ui| {
                            ui.add(TextEdit::singleline(&mut t.name).desired_width(240.0)).named("Trigger name");
                        });
                        row(ui, "Parameter", |ui| {
                            param(ui, &self.core, &mut self.detect, "trigger", &mut t.param, &self.cfg);
                        });
                        row(ui, "When", |ui| {
                            choose(ui, "When", &mut t.when, WHENS);
                        });
                        row(ui, "Do", |ui| {
                            ui.horizontal(|ui| {
                                choose(ui, "Action", &mut t.action, ACTIONS);
                                widgets::shockers(ui, &t.param, &mut t.shockers, &self.cfg);
                            });
                        });
                    });
                    if details.header_response.clicked() {
                        self.details = !self.details;
                    }
                    if matches!(t.action, Action::Shock | Action::Vibrate) {
                        row(ui, "Intensity", |ui| {
                            let detect = &mut self.detect;
                            widgets::amount(ui, &self.core, detect, &self.cfg, &mut t.intensity, Controls::Intensity);
                        });
                    }
                    if t.action != Action::Stop {
                        row(ui, if t.when == When::Hold { "Longest" } else { "Length" }, |ui| {
                            let detect = &mut self.detect;
                            widgets::amount(ui, &self.core, detect, &self.cfg, &mut t.duration_ms, Controls::Length);
                        });
                    }
                    row(ui, "Touch for", |ui| {
                        seconds(ui, &mut t.after_ms, 60.0).named("Time on first").on_hover_text("0 = straight away");
                    });
                    if t.action != Action::Stop {
                        row(ui, "Cooldown", |ui| drop(seconds(ui, &mut t.cooldown_ms, 3600.0).named("Cooldown time")));
                    }
                    ui.horizontal(|ui| {
                        let tip = "Vibrates its shockers for the trigger's length. Never shocks";
                        if t.action != Action::Stop && ui.button("Test with vibrate").on_hover_text(tip).clicked() {
                            test = Some(i);
                        }
                        if widgets::delete(ui, "trigger", &t.name) {
                            remove = Some(i);
                        }
                    });
                });
            });
        }
        ui.horizontal_wrapped(|ui| {
            if self.rules.triggers.is_empty()
                && ui.button("Add Touch").clicked()
                && let Ok(touch) = Rules::parse(TOUCH)
            {
                self.rules.add(touch, true);
                (self.open_trigger, self.details) = (Some(0), false);
            }
            if ui.button("Import").on_hover_text("Adds someone's triggers, switched off").clicked() {
                self.pick(None);
            }
            if ui.button("Export").on_hover_text("Your key, limits and shockers aren't in the file").clicked() {
                self.pick(Some(self.rules.clone()));
            }
        });
        if let Some(i) = remove {
            self.rules.triggers.remove(i);
            (self.open_trigger, self.detect) = (None, None);
        }
        if let Some(i) = test {
            self.apply(); // test what's on screen, not what was last saved
            let one = Rules { triggers: vec![self.rules.triggers[i].clone()], outputs: vec![] };
            let each = one.expand(&self.cfg.all_names()).triggers;
            self.core.with(|e, now| each.iter().for_each(|t| e.test(t, now)));
        }

        ui.collapsing("Feedback to your avatar", |ui| self.feedback(ui));
        ui.add_space(8.0);
        ui.label(RichText::new("Recent").strong());
        let log =
            self.core.with(|e, now| e.log.iter().map(|(t, s)| ((now - *t).as_secs(), s.clone())).collect::<Vec<_>>());
        Grid::new("log").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            for (secs, text) in log {
                let ago = match secs {
                    0..60 => format!("{secs} s ago"),
                    60..3600 => format!("{} min ago", secs / 60),
                    _ => format!("{} h ago", secs / 3600),
                };
                ui.label(RichText::new(ago).monospace().color(MUTED));
                ui.add(Label::new(text).wrap());
                ui.end_row();
            }
        });
    }
}

fn summary(t: &Trigger) -> String {
    let amount = |a: &Amount, what: &str, unit: &dyn Fn(u32) -> String| match a {
        Amount::One(Num::Fixed(x))
        | Amount::Range(Range { random: false, random_param: None, max: Num::Fixed(x), .. }) => unit(*x),
        Amount::Range(Range { random: true, random_param: None, min: Num::Fixed(a), max: Num::Fixed(b) }) => {
            format!("{} to {}", unit(*a), unit(*b))
        }
        _ => format!("{what} set in game"),
    };
    let action = t.action.as_str();
    let pct = amount(&t.intensity, "intensity", &|x| format!("{x}%"));
    let secs = amount(&t.duration_ms, "length", &|x| format!("{:.1} s", f64::from(x) / 1000.0));
    match t.action {
        Action::Stop => action.into(),
        Action::Beep => format!("{action}, {secs}"),
        _ => format!("{action}, {pct}, {secs}"),
    }
}
