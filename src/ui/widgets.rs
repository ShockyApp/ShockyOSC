//! Controls shared by the pages.
use super::{ACCENT, CARD, LINE, MUTED, OK};
use crate::Core;
use crate::config::{Config, MAX_INTENSITY, MAX_MS, MIN_MS};
use crate::rules::{ALL, Amount, Controls, GameValue, Kind, Num, Range, SLOT};
use eframe::egui::{self, ComboBox, DragValue, Margin, Response, RichText, Sense, Slider, Stroke, TextEdit, Ui, vec2};
use std::collections::HashSet;
use std::time::Instant;

/// VRChat's own parameters: they change all the time and are never what someone wants to pick.
const VRCHAT: &str = " VelocityX VelocityY VelocityZ VelocityMagnitude AngularY Viseme Voice GestureLeft GestureRight \
    GestureLeftWeight GestureRightWeight Upright Grounded TrackingType VRMode MuteSelf InStation Seated AFK Earmuffs \
    ScaleModified ScaleFactor ScaleFactorInverse EyeHeightAsMeters EyeHeightAsPercent VRCEmote VRCFaceBlendH \
    VRCFaceBlendV IsOnFriendsList AvatarVersion PreviewMode IsAnimatorEnabled IsLocal ";

/// A running Detect: which box it fills, and what to ignore.
pub struct Detect {
    id: String,
    since: Instant,
    noisy: HashSet<String>,
}

/// Gives a control its name for screen readers, where the visible label is a separate widget.
pub trait Named {
    fn named(self, name: &str) -> Self;
}

impl Named for Response {
    fn named(self, name: &str) -> Self {
        self.ctx.accesskit_node_builder(self.id, |node| node.set_label(name));
        self
    }
}

pub fn primary(label: &'static str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label).color(super::DEEP)).fill(ACCENT)
}

pub fn heading(ui: &mut Ui, title: &str) {
    let size = if ui.available_width() <= 680.0 { 19.0 } else { 21.0 };
    ui.heading(RichText::new(title).size(size).strong());
}

pub fn delete(ui: &mut Ui, kind: &str, name: &str) -> bool {
    let id = ui.make_persistent_id(("delete", kind, name));
    let opening = ui.button(RichText::new("Delete…").color(super::ERROR)).clicked();
    if !opening && !ui.data(|d| d.get_temp::<bool>(id).unwrap_or_default()) {
        return false;
    }
    let mut confirmed = false;
    let mut cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
    ui.vertical(|ui| {
        let name = if name.is_empty() { "Unnamed" } else { name };
        ui.label(format!("Remove {kind} “{name}”? This cannot be undone."));
        ui.horizontal(|ui| {
            let button = ui.button("Cancel");
            if opening {
                button.request_focus();
            }
            cancel |= button.clicked();
            confirmed = ui.button(RichText::new("Remove").color(super::ERROR)).clicked();
        });
    });
    ui.data_mut(|d| d.insert_temp(id, !cancel && !confirmed));
    confirmed && !cancel
}

pub fn dim(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(RichText::new(text).small().color(MUTED))
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(12, 10));
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    shown.inner
}

/// A labelled line of a form. The label stays at the top when the content is tall.
pub fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let size = vec2(72.0, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.label(label);
        });
        add(ui);
    });
}

/// A status light with its name. Filled = good, hollow = not, so it doesn't rely on colour.
pub fn dot(ui: &mut Ui, on: bool, text: &str) -> Response {
    let shown = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        if on {
            ui.painter().circle_filled(rect.center(), 4.0, OK);
        } else {
            ui.painter().circle_stroke(rect.center(), 4.0, Stroke::new(1.5, MUTED));
        }
        ui.label(text);
    });
    shown.response
}

/// Drop-down for a small set of choices.
pub fn choose<T: PartialEq + Copy>(ui: &mut Ui, label: &str, now: &mut T, all: &[(T, &str)]) -> bool {
    let before = *now;
    let shown = all.iter().find(|(v, _)| v == now).map_or("", |(_, name)| name);
    ComboBox::from_id_salt(label)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (v, name) in all {
                ui.selectable_value(now, *v, *name);
            }
        })
        .response
        .named(label);
    before != *now
}

pub const KINDS: &[(Kind, &str)] =
    &[(Kind::Bool, "On/off"), (Kind::Int, "Whole number"), (Kind::Float, "Radial (0 to 1)")];

/// Which shockers it's for. `{name}` in the parameter already says so.
pub fn shockers(ui: &mut Ui, param: &str, now: &mut String, cfg: &Config) {
    if param.contains(SLOT) {
        ui.label("the shocker with that name");
        return;
    }
    let names = cfg.all_names();
    let shown = match now.as_str() {
        ALL => "All shockers".into(),
        n if names.contains(n) => n.to_string(),
        n => format!("{n} (not set up)"),
    };
    ComboBox::from_id_salt("shockers")
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(now, ALL.into(), "All shockers");
            for n in names {
                ui.selectable_value(now, n.clone(), n);
            }
        })
        .response
        .named("Shockers");
}

/// Parameter name box with Detect. Returns the type when one was picked from the game.
pub fn param(
    ui: &mut Ui,
    core: &Core,
    detect: &mut Option<Detect>,
    id: &str,
    name: &mut String,
    cfg: &Config,
) -> Option<Kind> {
    let mut picked = None;
    ui.vertical(|ui| {
        let detecting = detect.as_ref().is_some_and(|d| d.id == id);
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(name).id_salt(id).hint_text("Avatar parameter").desired_width(240.0);
            if ui.add(edit).named("Avatar parameter").changed()
                && let Some(short) = name.strip_prefix("/avatar/parameters/")
            {
                *name = short.into();
            }
            if ui.button(if detecting { "Cancel" } else { "Detect" }).clicked() {
                let fresh = || core.with(|e, now| Detect { id: id.into(), since: now, noisy: e.noisy(now) });
                *detect = if detecting { None } else { Some(fresh()) };
            }
        });
        let Some(d) = detect.as_ref().filter(|d| d.id == id) else {
            if name.contains(SLOT) {
                dim(ui, format!("{SLOT} stands for each shocker name in Setup"));
            } else if !name.is_empty() {
                let now = core.with(|e, _| e.params.get(name.as_str()).map(|p| (p.kind, p.value)));
                dim(
                    ui,
                    match now {
                        None => "Not seen on this avatar yet".into(),
                        Some((Kind::Bool, v)) => format!("In game now: {}", if v > 0.0 { "on" } else { "off" }),
                        Some((Kind::Int, v)) => format!("In game now: {v}"),
                        Some((_, v)) => format!("In game now: {v:.2}"),
                    },
                );
            }
            return;
        };
        ui.colored_label(MUTED, "Now touch it, or press it in your avatar menu");
        let mut hits = core.with(|e, _| {
            let moved = e
                .params
                .iter()
                .filter(|(n, p)| p.changed > d.since && !d.noisy.contains(*n) && !VRCHAT.contains(&format!(" {n} ")));
            moved.map(|(n, p)| (p.changed, n.clone(), p.kind)).collect::<Vec<_>>()
        });
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, hit, kind) in hits.into_iter().take(8) {
            if ui.button(&hit).clicked() {
                // Picked "Shocky/Shock/leftleg" where it said "Shocky/Shock/{name}": keep it working for every name
                // The longest name in it, and the last one if there are more: "Rig/L" is L, not R
                let found = cfg.all_names().into_iter().filter_map(|n| hit.rfind(&n).map(|at| (n.len(), at))).max();
                let mut hit = hit;
                if let Some((len, at)) = found
                    && name.contains(SLOT)
                {
                    hit.replace_range(at..at + len, SLOT);
                }
                *name = hit;
                picked = Some(kind);
            }
        }
    });
    if picked.is_some() {
        *detect = None;
    }
    picked
}

pub fn length(ui: &mut Ui, ms: &mut u32) -> Response {
    let mut secs = f64::from(*ms) / 1000.0;
    let range = f64::from(MIN_MS) / 1000.0..=f64::from(MAX_MS) / 1000.0;
    let r = ui.add(Slider::new(&mut secs, range).logarithmic(true).fixed_decimals(1).suffix(" s"));
    if r.changed() {
        *ms = (secs * 10.0).round() as u32 * 100;
    }
    r
}

pub fn seconds(ui: &mut Ui, ms: &mut u32, max: f64) -> Response {
    let mut secs = f64::from(*ms) / 1000.0;
    let r = ui.add(DragValue::new(&mut secs).range(0.0..=max).speed(0.05).max_decimals(2).suffix(" s"));
    if r.changed() {
        *ms = (secs * 1000.0).round() as u32;
    }
    r
}

/// A sensible mapping for the parameter's type.
fn set_kind(v: &mut GameValue, kind: Kind, controls: Controls) {
    v.kind = kind;
    v.scale = match (controls, kind) {
        (Controls::Intensity, Kind::Int) => 1.0,
        (Controls::Intensity, _) => 100.0,
        (Controls::Length, Kind::Int) => 500.0,
        (Controls::Length, _) => 10_000.0,
    };
}

/// Fixed or random, with each number set here or in game.
pub fn amount(
    ui: &mut Ui,
    core: &Core,
    detect: &mut Option<Detect>,
    cfg: &Config,
    amount: &mut Amount,
    controls: Controls,
) {
    ui.vertical(|ui| {
        let what = if controls == Controls::Intensity { "intensity" } else { "length" };
        let (was, mut in_game) = match amount {
            Amount::One(_) => (false, false),
            Amount::Range(r) => (core.with(|e, _| e.is_random(r)), r.random_param.is_some()),
        };
        let mut random = was;
        ui.horizontal(|ui| {
            ui.radio_value(&mut random, false, "Fixed");
            ui.radio_value(&mut random, true, "Random");
            let tip = "An on/off avatar parameter picks: on is random, off is fixed at the max";
            ui.checkbox(&mut in_game, "Switch in game").named(&format!("Switch {what} in game")).on_hover_text(tip);
        });
        if let Amount::One(n) = amount
            && (random || in_game)
        {
            // Two numbers can't share a dial
            let min = if let Num::Fixed(x) = n { Num::Fixed(*x) } else { Num::Fixed(0) };
            *amount = Amount::Range(Range { random, random_param: None, min, max: n.clone() });
        }
        if let Amount::Range(r) = amount {
            if random != was {
                r.random = random;
                core.with(|e, now| e.set_random(r, random, now));
            }
            if in_game != r.random_param.is_some() {
                (r.random, r.random_param) = (random, in_game.then(String::new));
            }
            if let Some(p) = &mut r.random_param {
                param(ui, core, detect, &format!("random {what}"), p, cfg);
            }
        }
        let mut number = |label: &str, n: &mut Num| {
            let id = format!("{label} {what}");
            ui.push_id(&id, |ui| {
                ui.horizontal(|ui| {
                    if !label.is_empty() {
                        ui.add_sized([32.0, 20.0], egui::Label::new(label));
                    }
                    number(ui, core, n, controls, id.trim());
                });
                if let Num::Game(v) = n {
                    if let Some(kind) = param(ui, core, detect, &id, &mut v.param, cfg) {
                        set_kind(v, kind, controls);
                    }
                    mapping(ui, v, controls);
                    if v.param.contains(SLOT) {
                        let each =
                            core.with(|e, _| e.value_per_name(controls, v)).into_iter().map(|(n, x)| match controls {
                                Controls::Intensity => format!("{n} {x:.0}%"),
                                Controls::Length => format!("{n} {:.1} s", x / 1000.0),
                            });
                        dim(ui, format!("Now: {}. The slider sets them all", each.collect::<Vec<_>>().join(", ")));
                    }
                }
            });
        };
        match amount {
            Amount::One(n) => number("", n),
            // With a switch for each shocker, some can be random while others are fixed
            Amount::Range(r) if !random && !r.switch().is_some_and(|p| p.contains(SLOT)) => number("", &mut r.max),
            Amount::Range(r) => {
                number("Min", &mut r.min);
                number("Max", &mut r.max);
            }
        }
    });
}

/// In game, the slider shows and moves the avatar's own dial.
fn number(ui: &mut Ui, core: &Core, n: &mut Num, controls: Controls, name: &str) {
    let before = match n {
        Num::Fixed(x) => *x,
        Num::Game(v) => core.with(|e, _| e.value(controls, v)).round() as u32,
    };
    let mut x = before;
    let slider = match controls {
        Controls::Intensity => ui.add(Slider::new(&mut x, 0..=MAX_INTENSITY).suffix("%")),
        Controls::Length => length(ui, &mut x),
    };
    let moved = slider.named(name).changed();
    let mut in_game = matches!(n, Num::Game(_));
    ui.checkbox(&mut in_game, "Set in game").on_hover_text("An avatar parameter sets this, like a menu dial");
    match n {
        Num::Fixed(_) if in_game => {
            let mut v = GameValue { param: String::new(), kind: Kind::Float, scale: 1.0, default: x.into() };
            set_kind(&mut v, Kind::Float, controls);
            *n = Num::Game(v);
        }
        Num::Game(v) if in_game => {
            if moved {
                v.default = x.into();
                core.with(|e, now| e.set_value(v, x.into(), now));
            }
        }
        Num::Game(_) => *n = Num::Fixed(x),
        Num::Fixed(old) => *old = x,
    }
}

/// What the parameter's values mean.
fn mapping(ui: &mut Ui, v: &mut GameValue, controls: Controls) {
    ui.horizontal(|ui| {
        let mut kind = v.kind;
        if choose(ui, "Type", &mut kind, KINDS) {
            set_kind(v, kind, controls);
        }
        ui.label(if v.kind == Kind::Int { "each step is" } else { "full is" });
        let (unit, suffix) = if controls == Controls::Intensity { (1.0, "%") } else { (1000.0, " s") };
        let mut shown = v.scale / unit;
        let drag = DragValue::new(&mut shown).range(0.01..=100.0).speed(0.1).max_decimals(2).suffix(suffix);
        if ui.add(drag).named("Full value").changed() {
            v.scale = shown * unit;
        }
    });
}
