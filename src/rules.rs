//! Triggers and feedback: which avatar parameters do what. Shareable: no keys, limits or shocker IDs in here.
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Every shocker the API key may use.
pub const ALL: &str = "all";
/// In any of its parameters: one copy for each shocker name, which acts on the shockers with that name.
pub const SLOT: &str = "{name}";

/// What a new install starts with.
pub const TOUCH: &str = include_str!("../presets/touch.toml");

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    pub triggers: Vec<Trigger>,
    pub outputs: Vec<Output>,
}

/// A number the avatar menu controls. The app remembers it and writes it back to the game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameValue {
    pub param: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// real value (% or ms) = parameter * scale. A radial (0 to 1) for 0-100% has scale 100.
    #[serde(default = "one")]
    pub scale: f64,
    /// Starting value, in % or ms.
    #[serde(default)]
    pub default: f64,
}

/// What a number is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controls {
    Intensity,
    Length,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Bool,
    Int,
    Float,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub param: String,
    #[serde(default)]
    pub when: When,
    /// How long it must stay on first.
    #[serde(default)]
    pub after_ms: u32,
    /// Removed settings, ignored so older trigger files still load.
    #[serde(default, skip_serializing)]
    pub grace_ms: IgnoredAny,
    #[serde(default, skip_serializing)]
    pub threshold: IgnoredAny,
    pub action: Action,
    /// "all", or a shocker name. Ignored when `param` has `{name}`.
    #[serde(default = "all")]
    pub shockers: String,
    #[serde(default)]
    pub intensity: Amount,
    #[serde(default = "second")]
    pub duration_ms: Amount,
    #[serde(default)]
    pub cooldown_ms: u32,
}

impl Trigger {
    /// Becomes one trigger per shocker name. A stop has no amounts, and must reach unnamed shockers too.
    pub fn per_name(&self) -> bool {
        let amounts = self.intensity.has_slot() || self.duration_ms.has_slot();
        self.param.contains(SLOT) || (self.action != Action::Stop && amounts)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Press,
    Release,
    /// Runs until let go, for at most `duration_ms`.
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Shock,
    Vibrate,
    Beep,
    Stop,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Shock => "shock",
            Action::Vibrate => "vibrate",
            Action::Beep => "beep",
            Action::Stop => "stop",
        }
    }
}

/// Fixed (`25`), or a range that's random (`{ min = 10, max = 25 }`) until `random` is off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Amount {
    One(Num),
    Range(Range),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    /// Off: always `max`. `min` is kept for later, and its dial in game stays at 0.
    #[serde(default = "yes")]
    pub random: bool,
    /// On/off parameter that switches `random` in game. `random` is then only the starting value.
    #[serde(default)]
    pub random_param: Option<String>,
    pub min: Num,
    pub max: Num,
}

impl Range {
    pub fn switch(&self) -> Option<&str> {
        self.random_param.as_deref().filter(|p| !p.is_empty())
    }
}

/// A number, or the avatar parameter that sets it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Num {
    Fixed(u32),
    Game(GameValue),
}

impl Num {
    pub fn is_set_by(&self, param: &str) -> bool {
        matches!(self, Num::Game(v) if v.param == param)
    }
}

impl Default for Amount {
    fn default() -> Self {
        Amount::One(Num::Fixed(0))
    }
}

impl Amount {
    fn nums(&self) -> impl Iterator<Item = &Num> {
        let (a, b) = match self {
            Amount::One(n) => (n, None),
            Amount::Range(r) => (&r.min, Some(&r.max)),
        };
        std::iter::once(a).chain(b)
    }

    /// With `{name}` in its parameters filled in.
    fn fill(&self, name: &str) -> Self {
        let num = |n: &Num| match n {
            Num::Game(v) => Num::Game(GameValue { param: v.param.replace(SLOT, name), ..v.clone() }),
            Num::Fixed(x) => Num::Fixed(*x),
        };
        match self {
            Amount::One(n) => Amount::One(num(n)),
            Amount::Range(r) => Amount::Range(Range {
                random: r.random,
                random_param: r.random_param.as_ref().map(|p| p.replace(SLOT, name)),
                min: num(&r.min),
                max: num(&r.max),
            }),
        }
    }

    fn has_slot(&self) -> bool {
        self.fill("") != *self
    }
}

/// Something the app tells the avatar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub param: String,
    #[serde(default, rename = "type")]
    pub kind: Kind,
    pub source: Source,
    /// "all", or a shocker name. Ignored when `param` has `{name}`.
    #[serde(default = "all")]
    pub shockers: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// One of the shockers is running a command, from anywhere.
    Active,
    /// Every one of them is busy or cooling down.
    Cooldown,
    /// Strength of what's running now: 0 to 1 as a float, % as an int.
    Intensity,
    /// One of the shockers is reachable.
    Online,
}

fn one() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}
fn all() -> String {
    ALL.into()
}
fn second() -> Amount {
    Amount::One(Num::Fixed(1000))
}

impl Rules {
    pub fn parse(text: &str) -> Result<Self, String> {
        let rules: Rules = toml::from_str(text).map_err(|e| e.to_string())?;
        let nums = rules.triggers.iter().flat_map(|t| t.intensity.nums().chain(t.duration_ms.nums()));
        for n in nums {
            if let Num::Game(v) = n
                && !(v.scale.is_finite() && v.scale > 0.0 && v.default.is_finite())
            {
                return Err(format!("\"{}\" needs a scale above 0", v.param));
            }
        }
        Ok(rules)
    }

    /// Intensity and length of the triggers that are on.
    pub fn amounts(&self) -> impl Iterator<Item = (Controls, &Amount)> {
        let on = self.triggers.iter().filter(|t| t.enabled && t.action != Action::Stop);
        on.flat_map(|t| [(Controls::Intensity, &t.intensity), (Controls::Length, &t.duration_ms)])
    }

    /// The ranges switched between fixed and random in game, with their parameter.
    pub fn switches(&self) -> impl Iterator<Item = (&str, &Range)> {
        self.amounts().filter_map(|(_, a)| match a {
            Amount::Range(r) => r.switch().map(|p| (p, r)),
            Amount::One(_) => None,
        })
    }

    /// The numbers set in game by triggers that are on.
    pub fn game_values(&self) -> impl Iterator<Item = (Controls, &GameValue)> {
        let nums = self.amounts().flat_map(|(c, a)| a.nums().map(move |n| (c, n)));
        nums.filter_map(|(c, n)| match n {
            Num::Game(v) if !v.param.is_empty() => Some((c, v)),
            _ => None,
        })
    }

    /// Add someone's triggers (or a preset's) to these.
    pub fn add(&mut self, more: Rules, enabled: bool) {
        self.triggers.extend(more.triggers.into_iter().map(|t| Trigger { enabled, ..t }));
        for o in more.outputs {
            if !self.outputs.contains(&o) {
                self.outputs.push(o);
            }
        }
    }

    /// With every `{name}` entry turned into one per shocker name.
    pub fn expand(self, names: &BTreeSet<String>) -> Self {
        let trigger = |t: Trigger| match t.per_name() {
            false => vec![t],
            true => {
                let fill = |n: &String| Trigger {
                    name: format!("{} {n}", t.name),
                    param: t.param.replace(SLOT, n),
                    shockers: n.clone(),
                    intensity: t.intensity.fill(n),
                    duration_ms: t.duration_ms.fill(n),
                    ..t.clone()
                };
                match t.param.contains(SLOT) || t.shockers == ALL {
                    true => names.iter().map(fill).collect(),
                    false => vec![fill(&t.shockers)],
                }
            }
        };
        let output = |o: Output| match o.param.contains(SLOT) {
            false => vec![o],
            true => {
                let fill = |n: &String| Output { param: o.param.replace(SLOT, n), shockers: n.clone(), ..o.clone() };
                names.iter().map(fill).collect()
            }
        };
        Rules {
            triggers: self.triggers.into_iter().flat_map(trigger).collect(),
            outputs: self.outputs.into_iter().flat_map(output).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_is_one_contact_per_name() {
        let touch = Rules::parse(TOUCH).unwrap();
        assert_eq!(Rules::parse(&toml::to_string(&touch).unwrap()).unwrap(), touch);
        let r = touch.clone().expand(&["leftleg", "tail"].map(String::from).into());
        let got: Vec<_> = r.triggers.iter().map(|t| [&t.name, &t.param, &t.shockers].map(String::as_str)).collect();
        assert_eq!(
            got,
            [["Touch leftleg", "Shocky/Shock/leftleg", "leftleg"], ["Touch tail", "Shocky/Shock/tail", "tail"]]
        );
        assert_eq!(r.outputs.len(), 2 * touch.outputs.len());
        assert_eq!(touch.expand(&BTreeSet::new()), Rules::default());
    }

    #[test]
    fn name_in_an_amount() {
        let text = |shockers, action| {
            format!(
                "[[triggers]]\nparam='a'\naction='{action}'\nshockers='{shockers}'\n\
                 intensity={{min=5,max={{param='Max/{{name}}',type='float'}},random_param='Random/{{name}}'}}"
            )
        };
        let names = ["L", "R"].map(String::from).into();
        let get = |shockers, action| {
            let r = Rules::parse(&text(shockers, action)).unwrap().expand(&names);
            let dials: Vec<_> = r.game_values().map(|(_, v)| v.param.clone()).collect();
            let switches: Vec<_> = r.switches().map(|(p, _)| p.to_string()).collect();
            (
                r.triggers.into_iter().map(|t| t.shockers).collect::<Vec<_>>().join(" "),
                dials.join(" "),
                switches.join(" "),
            )
        };
        assert_eq!(get("all", "shock"), ("L R".into(), "Max/L Max/R".into(), "Random/L Random/R".into()));
        assert_eq!(get("R", "shock"), ("R".into(), "Max/R".into(), "Random/R".into()));
        assert_eq!(get("all", "stop"), ("all".into(), "".into(), "".into()), "a stop still reaches every shocker");
    }

    #[test]
    fn numbers_set_in_game() {
        let text = |scale| {
            format!(
                "[[triggers]]\nparam='a'\naction='shock'\n\
                 intensity={{min=5,max={{param='Max',type='float',scale={scale},default=20}}}}"
            )
        };
        let r = Rules::parse(&text("100")).unwrap();
        assert_eq!(r.game_values().map(|(_, v)| v.scale).collect::<Vec<_>>(), [100.0]);
        assert_eq!(Rules::parse(&toml::to_string(&r).unwrap()).unwrap(), r);
        assert!(Rules::parse(&text("0")).is_err());
        assert!(Rules::parse("typo=1").is_err());
        let old = Rules::parse("triggers=[{param='a',action='shock',grace_ms=250,threshold=0.9}]").unwrap();
        let saved = toml::to_string(&old).unwrap();
        assert!(!saved.contains("grace_ms") && !saved.contains("threshold"));
    }

    #[test]
    fn imports_start_off_and_do_not_repeat_feedback() {
        let touch = Rules::parse(TOUCH).unwrap();
        let mut r = touch.clone();
        r.add(touch.clone(), false);
        assert_eq!(r.triggers.iter().map(|t| t.enabled).collect::<Vec<_>>(), [true, false]);
        assert_eq!(r.outputs, touch.outputs);
    }
}
