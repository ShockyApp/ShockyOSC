//! Decides what happens. No network, files or clock in here: calls go in, `Effect`s come out.
//!
//! Safety rules live here so no trigger can switch them off: limits, the quiet second after an
//! avatar change, per-shocker cooldowns, and Stop always working.
use crate::config::{Config, MAX_INTENSITY, MAX_MS, MIN_MS};
use crate::rules::{ALL, Action, Amount, Controls, GameValue, Kind, Num, Range, Rules, SLOT, Source, Trigger, When};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// After an avatar change VRChat resends saved toggles. They must not count as presses.
const QUIET: Duration = Duration::from_secs(1);
/// A parameter is on from here, also when it's a float.
const ON: f64 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Set an avatar parameter.
    Osc(String, Kind, f64),
    Command(Command),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub shocker_id: i64,
    pub action: Action,
    pub intensity: u32,
    pub duration_ms: u32,
    pub at: Instant,
}

/// What the server said about this key when we connected.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Hello {
    pub username: String,
    pub listening: bool,
    pub scopes: Vec<String>,
    pub shockers: Vec<Shocker>,
    pub limits: Option<Limits>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Shocker {
    pub id: i64,
    pub name: String,
    pub device_id: i64,
    pub online: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Limits {
    pub types: Vec<String>,
    pub max_intensity: u32,
    pub max_duration_ms: u32,
}

/// How commands get to an ESP32: straight over the local network, or through the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub local: bool,
    /// There and back.
    pub ms: u32,
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} · {} ms", if self.local { "Local" } else { "Cloud" }, self.ms)
    }
}

/// A command someone sent to one of our shockers.
#[derive(Clone, Debug, Deserialize)]
pub struct Seen {
    pub shocker_id: i64,
    pub shocker: String,
    #[serde(rename = "type")]
    pub action: Action,
    pub intensity: u32,
    pub duration_ms: u32,
    pub via: String,
    pub label: Option<String>,
    pub who: Option<String>,
}

#[derive(Debug)]
pub enum HubEvent {
    Up(Hello),
    Down(String),
    Device {
        id: i64,
        online: bool,
    },
    Seen(Seen),
    /// By device ID.
    Routes(HashMap<i64, Route>),
    /// `maybe_ran`: it went out but was never confirmed.
    Failed {
        command: Command,
        why: String,
        maybe_ran: bool,
    },
}

pub struct Param {
    pub kind: Kind,
    pub value: f64,
    pub changed: Instant,
    /// Recent changes, fading over a few seconds. High = tracking noise.
    rate: f64,
}

struct Busy {
    intensity: u32,
    until: Instant,
    /// No trigger may use this shocker before then.
    cool_until: Instant,
    cooldown: Duration,
    ours: bool,
}

/// A trigger whose parameter is on.
#[derive(Clone, Copy)]
struct Touch {
    since: Instant,
    /// Just let go: the next tick ends it.
    off: bool,
    fired: bool,
}

pub struct Engine {
    cfg: Config,
    /// With `{name}` already filled in.
    rules: Rules,
    pub hub: Option<Hello>,
    pub hub_status: String,
    routes: HashMap<i64, Route>,
    pub params: HashMap<String, Param>,
    pub last_osc: Option<Instant>,
    pub log: VecDeque<(Instant, String)>,
    quiet_until: Option<Instant>,
    /// By trigger index.
    touches: HashMap<usize, Touch>,
    /// Running hold triggers and the shockers they started.
    holding: HashMap<usize, Vec<i64>>,
    busy: HashMap<i64, Busy>,
    /// Last output values sent.
    sent: HashMap<String, f64>,
    /// Our own recent commands, to recognise the server's echo of them.
    echoes: VecDeque<(i64, Action, u32, u32)>,
    effects: Vec<Effect>,
}

impl Engine {
    pub fn new(cfg: Config, rules: Rules) -> Self {
        Engine {
            rules: rules.expand(&cfg.all_names()),
            cfg,
            hub: None,
            hub_status: "Not connected".into(),
            routes: HashMap::new(),
            params: HashMap::new(),
            last_osc: None,
            log: VecDeque::new(),
            quiet_until: None,
            touches: HashMap::new(),
            holding: HashMap::new(),
            busy: HashMap::new(),
            sent: HashMap::new(),
            echoes: VecDeque::new(),
            effects: vec![],
        }
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn note(&mut self, text: impl Into<String>, now: Instant) {
        self.log.push_front((now, text.into()));
        self.log.truncate(10);
    }

    // ---- settings ----

    /// New settings from the window. Numbers set in game keep the values this engine already has.
    pub fn configure(&mut self, cfg: Config, rules: Rules, now: Instant) {
        self.release_all(now);
        let values = std::mem::take(&mut self.cfg.values);
        self.cfg = Config { values, ..cfg };
        self.rules = rules.expand(&self.cfg.all_names());
        self.push(now);
    }

    /// Numbers and switches set in game, for saving.
    pub fn values(&self) -> &BTreeMap<String, f64> {
        &self.cfg.values
    }

    /// (%, ms): the stricter of the app's and the API key's limits.
    pub fn limits(&self) -> (u32, u32) {
        let key = self.hub.as_ref().and_then(|h| h.limits.as_ref());
        let (pct, ms) = key.map_or((MAX_INTENSITY, MAX_MS), |l| (l.max_intensity, l.max_duration_ms));
        let ms = self.cfg.max_duration_ms.min(ms).clamp(MIN_MS, MAX_MS);
        (self.cfg.max_intensity.min(pct).min(MAX_INTENSITY), ms)
    }

    fn clamp(&self, controls: Controls, real: f64) -> f64 {
        let (pct, ms) = self.limits();
        match controls {
            Controls::Intensity => real.clamp(0.0, pct.into()),
            Controls::Length => real.clamp(MIN_MS.into(), ms.into()),
        }
    }

    /// What a number set in game is now, in real units and within the limits.
    pub fn value(&self, controls: Controls, v: &GameValue) -> f64 {
        self.clamp(controls, self.cfg.values.get(&v.param).map_or(v.default, |raw| raw * v.scale))
    }

    /// The same for a parameter with `{name}`: each shocker name and its value.
    pub fn value_per_name(&self, controls: Controls, v: &GameValue) -> Vec<(String, f64)> {
        let one = |n: &String| GameValue { param: v.param.replace(SLOT, n), ..v.clone() };
        self.cfg.all_names().into_iter().map(|n| (n.clone(), self.value(controls, &one(&n)))).collect()
    }

    /// Change a number from the window, and tell the game.
    pub fn set_value(&mut self, v: &GameValue, real: f64, now: Instant) {
        self.store(&v.param, to_raw(v, real), now);
    }

    /// With `{name}`, for every shocker name.
    fn store(&mut self, param: &str, raw: f64, now: Instant) {
        if param.contains(SLOT) {
            let params = self.cfg.all_names().into_iter().map(|n| (param.replace(SLOT, &n), raw));
            self.cfg.values.extend(params);
        } else if !param.is_empty() {
            self.cfg.values.insert(param.into(), raw);
        }
        self.push(now);
    }

    pub fn is_random(&self, r: &Range) -> bool {
        r.switch().and_then(|p| self.cfg.values.get(p)).map_or(r.random, |v| *v >= ON)
    }

    /// Switch a range between fixed and random from the window, and tell the game.
    pub fn set_random(&mut self, r: &Range, on: bool, now: Instant) {
        if let Some(p) = r.switch() {
            self.store(p, on.into(), now);
        }
    }

    /// Only used as the min of ranges that are fixed now: its dial is held at 0.
    fn is_unused_min(&self, param: &str) -> bool {
        self.rules.amounts().all(|(_, a)| match a {
            Amount::One(n) => !n.is_set_by(param),
            Amount::Range(r) => !r.max.is_set_by(param) && !(r.min.is_set_by(param) && self.is_random(r)),
        })
    }

    /// Send every switch, number and output to the avatar.
    fn push(&mut self, now: Instant) {
        self.sent.clear();
        if self.quiet_until.is_some() {
            return; // the avatar is still loading: tick() pushes when the quiet time ends
        }
        for (param, r) in self.rules.switches() {
            self.effects.push(Effect::Osc(param.into(), Kind::Bool, self.is_random(r).into()));
        }
        self.send_numbers();
        self.send_outputs(now);
    }

    fn send_numbers(&mut self) {
        for (controls, v) in self.rules.game_values() {
            let raw = if self.is_unused_min(&v.param) { 0.0 } else { to_raw(v, self.value(controls, v)) };
            self.effects.push(Effect::Osc(v.param.clone(), v.kind, raw));
        }
    }

    // ---- from VRChat ----

    pub fn avatar_changed(&mut self, now: Instant) {
        self.last_osc = Some(now);
        self.release_all(now);
        self.params.clear();
        self.quiet_until = Some(now + QUIET);
        self.note("Avatar loaded", now);
    }

    pub fn osc(&mut self, param: &str, kind: Kind, value: f64, now: Instant) {
        if !value.is_finite() {
            return;
        }
        if self.last_osc.replace(now).is_none() {
            self.quiet_until = Some(now + QUIET); // first contact: the avatar may be mid-load
        }
        let before = self.params.get(param).map_or(0.0, |p| p.value);
        let p = self.params.entry(param.into()).or_insert(Param { kind, value, changed: now, rate: 0.0 });
        p.rate = p.fading(now) + 1.0;
        (p.kind, p.value, p.changed) = (kind, value, now);
        let quiet = self.quiet_until.is_some();

        if !quiet {
            self.game_value(param, value);
        }
        for (key, t) in self.rules.triggers.iter().enumerate() {
            let (was, is) = (before >= ON, value >= ON);
            if t.param != param || !t.enabled || was == is || (quiet && t.action != Action::Stop) {
                continue;
            }
            if is {
                self.touches.entry(key).or_insert(Touch { since: now, off: false, fired: false });
            } else if let Some(touch) = self.touches.get_mut(&key) {
                touch.off = true;
            }
        }
        self.tick(now);
    }

    fn game_value(&mut self, param: &str, raw: f64) {
        if self.rules.switches().any(|(p, _)| p == param) {
            let on = f64::from(raw >= ON);
            if self.cfg.values.insert(param.into(), on) != Some(on) {
                self.send_numbers(); // min goes to 0, or back to what it was
            }
            return;
        }
        let Some((controls, v)) = self.rules.game_values().find(|(_, v)| v.param == param) else { return };
        if self.is_unused_min(param) {
            if raw.abs() > 0.011 {
                self.effects.push(Effect::Osc(v.param.clone(), v.kind, 0.0));
            }
            return;
        }
        // Past a limit: put the menu back. The margin ignores rounding in VRChat's synced floats.
        let allowed = to_raw(v, self.clamp(controls, raw * v.scale));
        let over = (allowed - raw).abs() > 0.011;
        if over {
            self.effects.push(Effect::Osc(v.param.clone(), v.kind, allowed));
        }
        self.cfg.values.insert(param.into(), if over { allowed } else { raw });
    }

    /// Call often: starts triggers whose `after_ms` is up, ends the quiet time and updates outputs.
    pub fn tick(&mut self, now: Instant) {
        if self.quiet_until.is_some_and(|t| now >= t) {
            self.quiet_until = None;
            self.push(now);
        }
        for (key, touch) in self.touches.clone() {
            let t = &self.rules.triggers[key];
            let (release, after) = (t.when == When::Release, Duration::from_millis(t.after_ms.into()));
            if touch.off {
                self.touches.remove(&key);
                self.release(key, now);
                if release && now - touch.since >= after {
                    self.fire(key, now);
                }
            } else if !release && !touch.fired && now - touch.since >= after {
                self.touches.insert(key, Touch { fired: true, ..touch });
                self.fire(key, now);
            }
        }
        if self.quiet_until.is_none() {
            self.send_outputs(now);
        }
    }

    // ---- triggers ----

    fn fire(&mut self, key: usize, now: Instant) {
        // configure() drops every key before the triggers change, so this always exists
        let t = self.rules.triggers[key].clone();
        if t.action == Action::Stop {
            self.note(format!("{}: stop", t.name), now);
            let ids = self.shockers(&t.shockers);
            return self.stop(&ids, now);
        }
        match self.start(&t, t.action, now) {
            Err(why) => self.note(format!("{}: skipped, {why}", t.name), now),
            Ok(started) if t.when == When::Hold => {
                self.holding.insert(key, started);
            }
            Ok(_) => {}
        }
    }

    /// The window's test button: the trigger's real shockers and length, but never a shock.
    pub fn test(&mut self, t: &Trigger, now: Instant) {
        if let Err(why) = self.start(t, Action::Vibrate, now) {
            self.note(format!("Test of {}: skipped, {why}", t.name), now);
        }
    }

    /// Send the trigger's command to each of its free shockers. Returns the ones started, or why none were.
    fn start(&mut self, t: &Trigger, action: Action, now: Instant) -> Result<Vec<i64>, String> {
        let hub = self.hub.as_ref().ok_or("not connected to Shocky")?;
        if hub.limits.as_ref().is_none_or(|l| !l.types.iter().any(|x| x == action.as_str())) {
            return Err(format!("this API key can't {}", action.as_str()));
        }
        let mut ids = self.shockers(&t.shockers);
        if ids.is_empty() {
            return Err(format!("no shocker is named \"{}\"", t.shockers));
        }
        ids.retain(|id| hub.shockers.iter().any(|s| s.id == *id && s.online));
        if ids.is_empty() {
            return Err("shocker offline".into());
        }
        ids.retain(|id| self.busy.get(id).is_none_or(|b| now >= b.cool_until));
        if ids.is_empty() {
            return Err("on cooldown".into());
        }
        // One roll per trigger, so all its shockers get the same
        let intensity = self.roll(&t.intensity, Controls::Intensity);
        let duration_ms = self.roll(&t.duration_ms, Controls::Length);
        let until = now + Duration::from_millis(duration_ms.into());
        let cooldown = Duration::from_millis(t.cooldown_ms.into());
        for &shocker_id in &ids {
            self.busy.insert(shocker_id, Busy { intensity, until, cool_until: until + cooldown, cooldown, ours: true });
            self.send(Command { shocker_id, action, intensity, duration_ms, at: now });
        }
        self.note(format!("{}: {}", t.name, describe(action, intensity, duration_ms)), now);
        Ok(ids)
    }

    fn roll(&self, amount: &Amount, controls: Controls) -> u32 {
        let num = |n: &Num| {
            let real = match n {
                Num::Fixed(x) => self.clamp(controls, f64::from(*x)),
                Num::Game(v) => self.value(controls, v),
            };
            real.round() as u32
        };
        match amount {
            Amount::One(n) => num(n),
            Amount::Range(r) if !self.is_random(r) => num(&r.max),
            Amount::Range(r) => {
                let (a, b) = (num(&r.min), num(&r.max));
                rand::random_range(a.min(b)..=a.max(b))
            }
        }
    }

    fn shockers(&self, name: &str) -> Vec<i64> {
        let known = self.hub.iter().flat_map(|h| h.shockers.iter().map(|s| s.id));
        known.filter(|id| name == ALL || self.cfg.names_of(*id).any(|n| n == name)).collect()
    }

    fn send(&mut self, c: Command) {
        self.echoes.push_back((c.shocker_id, c.action, c.intensity, c.duration_ms));
        if self.echoes.len() > 64 {
            self.echoes.pop_front();
        }
        self.effects.push(Effect::Command(c));
    }

    // ---- stopping ----

    /// The Stop button: every shocker, whatever started it.
    pub fn stop_all(&mut self, now: Instant) {
        self.note("Stop", now);
        self.touches.clear();
        self.holding.clear();
        let mut ids = self.shockers(ALL);
        ids.extend(self.busy.keys()); // ones we knew before the connection dropped
        ids.sort();
        ids.dedup();
        self.stop(&ids, now);
    }

    /// Stop what this app started.
    pub fn stop_ours(&mut self, now: Instant) {
        self.touches.clear();
        self.holding.clear();
        let ids: Vec<i64> = self.busy.iter().filter(|(_, b)| b.ours && b.until > now).map(|(id, _)| *id).collect();
        self.stop(&ids, now);
    }

    fn stop(&mut self, ids: &[i64], now: Instant) {
        for &shocker_id in ids {
            self.ended(shocker_id, now);
            self.send(Command { shocker_id, action: Action::Stop, intensity: 0, duration_ms: MIN_MS, at: now });
        }
    }

    fn ended(&mut self, id: i64, now: Instant) {
        if let Some(b) = self.busy.get_mut(&id) {
            b.until = b.until.min(now);
            b.cool_until = b.cool_until.min(now + b.cooldown);
        }
    }

    fn release(&mut self, key: usize, now: Instant) {
        if let Some(ids) = self.holding.remove(&key) {
            self.stop(&ids, now);
        }
    }

    fn release_all(&mut self, now: Instant) {
        self.touches.clear();
        for key in self.holding.keys().copied().collect::<Vec<_>>() {
            self.release(key, now);
        }
    }

    // ---- from Shocky ----

    pub fn hub_event(&mut self, event: HubEvent, now: Instant) {
        match event {
            HubEvent::Up(hello) => {
                self.hub_status = if hello.scopes.iter().all(|s| s != "control") {
                    "This API key needs the control permission".into()
                } else if hello.limits.is_none() {
                    "This server is too old for the app. Update Shocky".into()
                } else {
                    format!("Connected as {}", hello.username)
                };
                self.note(self.hub_status.clone(), now);
                self.hub = Some(hello);
                self.push(now);
            }
            HubEvent::Down(why) => {
                if self.hub_status != why {
                    self.note(format!("Shocky: {why}"), now);
                }
                self.hub = None;
                self.hub_status = why;
                self.routes.clear();
            }
            HubEvent::Routes(routes) => self.routes = routes,
            HubEvent::Device { id, online } => {
                for s in self.hub.iter_mut().flat_map(|h| &mut h.shockers).filter(|s| s.device_id == id) {
                    s.online = online;
                }
                self.note(if online { "Device online" } else { "Device offline" }, now);
            }
            HubEvent::Failed { command: c, why, maybe_ran } => {
                self.note(format!("{} failed: {why}", c.action.as_str()), now);
                if !maybe_ran {
                    self.echo(&(c.shocker_id, c.action, c.intensity, c.duration_ms));
                    if c.action != Action::Stop {
                        self.ended(c.shocker_id, now);
                    }
                }
            }
            HubEvent::Seen(s) => {
                if s.via == "api" && self.echo(&(s.shocker_id, s.action, s.intensity, s.duration_ms)) {
                    return;
                }
                let from = s.who.or(s.label).unwrap_or(s.via);
                let what = describe(s.action, s.intensity, s.duration_ms);
                self.note(format!("{from} on {}: {what}", s.shocker), now);
                if s.action == Action::Stop {
                    return self.ended(s.shocker_id, now);
                }
                let until = now + Duration::from_millis(s.duration_ms.min(MAX_MS).into());
                let b = self.busy.entry(s.shocker_id).or_insert(Busy {
                    intensity: 0,
                    until,
                    cool_until: until,
                    cooldown: Duration::ZERO,
                    ours: false,
                });
                (b.intensity, b.until, b.ours) = (s.intensity, until, false);
                b.cool_until = b.cool_until.max(until); // a trigger doesn't cut off someone else's command
            }
        }
    }

    /// How commands reach this shocker, if it's online and that's known yet.
    pub fn route(&self, s: &Shocker) -> Option<Route> {
        self.routes.get(&s.device_id).copied().filter(|_| s.online)
    }

    /// The slowest one, for the top bar.
    pub fn slowest_route(&self) -> Option<Route> {
        let all = self.hub.iter().flat_map(|h| &h.shockers).filter_map(|s| self.route(s));
        all.max_by_key(|r| (!r.local, r.ms))
    }

    /// True if this is one of our own commands coming back, which is then forgotten.
    fn echo(&mut self, what: &(i64, Action, u32, u32)) -> bool {
        let found = self.echoes.iter().position(|e| e == what);
        found.and_then(|i| self.echoes.remove(i)).is_some()
    }

    // ---- to VRChat ----

    fn send_outputs(&mut self, now: Instant) {
        for o in self.rules.outputs.iter().filter(|o| !o.param.is_empty()) {
            let ids = self.shockers(&o.shockers);
            let running = || ids.iter().filter_map(|id| self.busy.get(id)).filter(|b| b.until > now);
            let real = match o.source {
                Source::Active => f64::from(running().next().is_some()),
                Source::Cooldown => {
                    let cooling = |id| self.busy.get(id).is_some_and(|b| b.cool_until > now);
                    f64::from(!ids.is_empty() && ids.iter().all(cooling))
                }
                Source::Intensity => {
                    let pct = f64::from(running().map(|b| b.intensity).max().unwrap_or(0));
                    if o.kind == Kind::Int { pct } else { pct / 100.0 }
                }
                Source::Online => {
                    let mut all = self.hub.iter().flat_map(|h| &h.shockers);
                    f64::from(all.any(|s| s.online && ids.contains(&s.id)))
                }
            };
            if self.sent.get(&o.param) != Some(&real) {
                self.sent.insert(o.param.clone(), real);
                self.effects.push(Effect::Osc(o.param.clone(), o.kind, real));
            }
        }
    }

    /// Parameters that are always moving (tracking, hue shifts), for Detect to hide.
    pub fn noisy(&self, now: Instant) -> HashSet<String> {
        self.params.iter().filter(|(_, p)| p.fading(now) > 4.0).map(|(n, _)| n.clone()).collect()
    }
}

impl Param {
    fn fading(&self, now: Instant) -> f64 {
        self.rate * (-(now - self.changed).as_secs_f64() / 3.0).exp()
    }
}

fn describe(action: Action, intensity: u32, ms: u32) -> String {
    let secs = f64::from(ms) / 1000.0;
    match action {
        Action::Stop => "stop".into(),
        Action::Beep => format!("beep for {secs:.1} s"),
        _ => format!("{} {intensity}% for {secs:.1} s", action.as_str()),
    }
}

fn to_raw(v: &GameValue, real: f64) -> f64 {
    let raw = real / v.scale;
    match v.kind {
        Kind::Bool => f64::from(raw >= 0.5),
        Kind::Int => raw.round().clamp(0.0, 255.0),
        Kind::Float => raw.clamp(-1.0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::TOUCH;

    const RULES: &str = r#"
        [[triggers]]
        param = "Press"
        action = "shock"
        shockers = "leg"
        intensity.min = { param = "Min", type = "float", scale = 100, default = 5 }
        intensity.max = { param = "Max", type = "float", scale = 100, default = 15 }
        duration_ms = { param = "Time", type = "int", scale = 500, default = 1000 }
        cooldown_ms = 5000
        [[triggers]]
        param = "Hold"
        when = "hold"
        after_ms = 500
        action = "shock"
        intensity = 99
        duration_ms = 30000
        [[triggers]]
        param = "Stop"
        action = "stop"
        [[triggers]]
        param = "Let"
        when = "release"
        action = "beep"
        duration_ms = { min = 400, max = 600 }
        [[outputs]]
        param = "Active"
        source = "active"
        shockers = "leg"
    "#;

    struct T {
        e: Engine,
        now: Instant,
    }

    impl T {
        /// Connected, avatar settled. Limits: app 40%/5 s, key 30%/10 s. Shocker 1 is online, 2 isn't.
        fn new() -> T {
            let mut cfg = Config { max_intensity: 40, max_duration_ms: 5000, ..Default::default() };
            cfg.names = [(1, "leg".into()), (2, "tail, leg".into())].into();
            let mut t = T { e: Engine::new(cfg, Rules::parse(RULES).unwrap()), now: Instant::now() };
            let hello = r#"{"event": "hello", "username": "sam", "listening": true, "scopes": ["read", "control"],
                "shockers": [{"id": 1, "name": "a", "device_id": 1, "online": true},
                             {"id": 2, "name": "b", "device_id": 2, "online": false}],
                "limits": {"types": ["shock", "vibrate", "beep"], "max_intensity": 30, "max_duration_ms": 10000}}"#;
            t.e.hub_event(HubEvent::Up(serde_json::from_str(hello).unwrap()), t.now);
            t.e.avatar_changed(t.now);
            t.wait(1000);
            t.e.take_effects();
            t
        }
        fn wait(&mut self, ms: u64) -> Vec<Command> {
            self.now += Duration::from_millis(ms);
            self.e.tick(self.now);
            self.commands()
        }
        fn set(&mut self, param: &str, v: f64) -> Vec<Command> {
            self.e.osc(param, Kind::Float, v, self.now);
            self.commands()
        }
        fn tap(&mut self, param: &str) -> Vec<Command> {
            [self.set(param, 1.0), self.set(param, 0.0)].concat()
        }
        fn commands(&mut self) -> Vec<Command> {
            let all = self.e.take_effects().into_iter();
            all.filter_map(|e| if let Effect::Command(c) = e { Some(c) } else { None }).collect()
        }
    }

    #[test]
    fn rolls_between_values_set_in_game() {
        let mut t = T::new();
        t.set("Min", 0.10);
        t.set("Max", 0.20);
        t.set("Time", 3.0);
        let mut seen = HashSet::new();
        for _ in 0..300 {
            let c = t.tap("Press");
            assert_eq!(c.len(), 1, "only the online shocker");
            assert_eq!((c[0].shocker_id, c[0].duration_ms), (1, 1500));
            seen.insert(c[0].intensity);
            t.wait(7000);
        }
        assert_eq!((seen.iter().min(), seen.iter().max()), (Some(&10), Some(&20)));

        // min above max still works
        t.set("Min", 0.25);
        assert!((20..=25).contains(&t.tap("Press")[0].intensity));
    }

    #[test]
    fn switching_to_fixed_in_game_uses_max_and_keeps_min() {
        let mut t = T::new();
        let mut rules = t.e.rules.clone();
        let Amount::Range(r) = &mut rules.triggers[0].intensity else { panic!() };
        r.random_param = Some("Random".into());
        t.e.configure(t.e.cfg.clone(), rules.clone(), t.now);
        assert!(t.e.take_effects().contains(&Effect::Osc("Random".into(), Kind::Bool, 1.0)));
        t.set("Min", 0.10);
        t.set("Max", 0.20);

        let min = |raw| Effect::Osc("Min".into(), Kind::Float, raw);
        t.e.osc("Random", Kind::Bool, 0.0, t.now);
        assert!(t.e.take_effects().contains(&min(0.0)));
        t.e.osc("Min", Kind::Float, 0.0, t.now); // VRChat repeating our write
        assert_eq!(t.e.take_effects(), []);
        t.e.osc("Min", Kind::Float, 0.25, t.now);
        assert_eq!(t.e.take_effects(), [min(0.0)], "the dial is held at 0");
        for _ in 0..20 {
            assert_eq!(t.tap("Press")[0].intensity, 20);
            t.wait(7000);
        }
        t.e.osc("Random", Kind::Bool, 1.0, t.now);
        assert!(t.e.take_effects().contains(&min(0.10)), "back to what it was");

        // Another trigger still uses the same dial, so it isn't held
        rules.triggers[1].intensity = rules.triggers[0].intensity.clone();
        let Amount::Range(r) = &mut rules.triggers[1].intensity else { panic!() };
        r.random_param = None;
        t.e.configure(t.e.cfg.clone(), rules, t.now);
        t.e.take_effects();
        t.e.osc("Random", Kind::Bool, 0.0, t.now);
        assert!(t.e.take_effects().contains(&min(0.10)));
    }

    #[test]
    fn a_dial_for_each_shocker() {
        let mut t = T::new();
        let rules = "[[triggers]]\nparam='Shock/{name}'\naction='shock'\n\
                     intensity={param='Power/{name}',type='float',scale=100,default=5}";
        let rules = Rules::parse(rules).unwrap();
        let Amount::One(Num::Game(dial)) = rules.triggers[0].intensity.clone() else { panic!() };
        t.e.configure(t.e.cfg.clone(), rules, t.now);
        t.set("Power/leg", 0.20);
        let now = t.e.value_per_name(Controls::Intensity, &dial);
        assert_eq!(now, [("leg".into(), 20.0), ("tail".into(), 5.0)]);
        assert_eq!(t.tap("Shock/leg")[0].intensity, 20);

        t.e.set_value(&dial, 10.0, t.now); // the window's slider moves them all
        let sent = t.e.take_effects();
        for p in ["Power/leg", "Power/tail"] {
            assert!(sent.contains(&Effect::Osc(p.into(), Kind::Float, 0.1)));
        }
        assert!(t.e.values().keys().all(|p| !p.contains(SLOT)));
    }

    #[test]
    fn limits_win_and_the_menu_snaps_back() {
        let mut t = T::new();
        t.e.osc("Max", Kind::Float, 0.9, t.now);
        assert_eq!(t.e.take_effects(), [Effect::Osc("Max".into(), Kind::Float, 0.3)]);
        t.e.osc("Max", Kind::Float, 0.302, t.now); // VRChat's rounding of our own write: no ping-pong
        assert_eq!(t.e.take_effects(), []);
        t.set("Hold", 1.0);
        let c = t.wait(500);
        assert_eq!((c[0].intensity, c[0].duration_ms), (30, 5000), "the key's %, the app's length");

        // lowering a limit applies to values already stored
        let cfg = Config { max_intensity: 3, ..t.e.cfg.clone() };
        t.e.configure(cfg, t.e.rules.clone(), t.now);
        t.wait(60_000);
        assert_eq!(t.tap("Press")[0].intensity, 3);
        t.set("Min", f64::NAN);
        assert!(t.e.values().values().all(|v| v.is_finite()));
    }

    #[test]
    fn cooldown_is_per_shocker_and_counts_from_the_end() {
        let mut t = T::new();
        assert_eq!(t.tap("Press").len(), 1); // 1 s long, 5 s cooldown
        t.wait(5900);
        assert_eq!(t.tap("Press"), []);
        assert_eq!(t.tap("Let"), [], "another trigger can't stack on it either");
        t.wait(200);
        assert_eq!(t.tap("Press").len(), 1);
    }

    #[test]
    fn hold_needs_time_and_stops_on_release() {
        let mut t = T::new();
        t.set("Hold", 1.0);
        assert_eq!(t.wait(400), []);
        assert_eq!(t.set("Hold", 0.0), [], "let go too early");
        assert_eq!(t.wait(400), []);

        t.set("Hold", 1.0);
        assert_eq!(t.wait(500)[0].action, Action::Shock);
        assert_eq!(t.wait(500), [], "sent once");
        assert_eq!(t.set("Hold", 0.0)[0].action, Action::Stop);

        t.set("Hold", 1.0);
        assert_eq!(t.wait(500)[0].action, Action::Shock);
        t.e.avatar_changed(t.now);
        assert_eq!(t.commands()[0].action, Action::Stop, "the new avatar can't release it");
    }

    #[test]
    fn letting_go_restarts_the_count() {
        let mut t = T::new();
        t.e.configure(t.e.cfg.clone(), Rules::parse(TOUCH).unwrap(), t.now);
        let leg = "Shocky/Shock/leg";
        t.set(leg, 1.0);
        t.wait(400);
        t.set(leg, 0.0);
        t.wait(10);
        t.set(leg, 1.0);
        assert_eq!(t.wait(400), [], "a dodge, however short");
        assert_eq!(t.wait(100).len(), 1);
    }

    #[test]
    fn release_trigger() {
        let mut t = T::new();
        assert_eq!(t.set("Let", 1.0), []);
        assert_eq!(t.wait(100), []);
        let c = t.set("Let", 0.0);
        assert!(c[0].action == Action::Beep && (400..=600).contains(&c[0].duration_ms));
    }

    #[test]
    fn quiet_time_blocks_everything_but_stop() {
        let mut t = T::new();
        // a new avatar resends saved toggles: they can't change settings or shock
        t.e.avatar_changed(t.now);
        t.set("Min", 0.29);
        assert!(t.e.values().is_empty());
        assert_eq!(t.set("Press", 1.0), []);
        assert_eq!(t.tap("Stop").len(), 2);
        assert_eq!(t.wait(2000), [], "still on from before: not a press");
        t.set("Press", 0.0);
        assert_eq!(t.set("Press", 1.0).len(), 1);
    }

    #[test]
    fn closing_stops_a_running_command() {
        let mut t = T::new();
        t.tap("Press");
        t.e.stop_ours(t.now);
        assert_eq!(t.commands()[0].action, Action::Stop);
    }

    #[test]
    fn stop_all_works_while_disconnected() {
        let mut t = T::new();
        t.tap("Press");
        t.e.hub_event(HubEvent::Down("lost".into()), t.now);
        t.wait(60_000);
        assert_eq!(t.tap("Press"), []);
        t.e.stop_all(t.now);
        assert_eq!(t.commands()[0].action, Action::Stop);
    }

    #[test]
    fn commands_from_elsewhere_light_the_output_and_our_echo_is_ignored() {
        let mut t = T::new();
        let seen = |via: &str, intensity| {
            HubEvent::Seen(Seen {
                shocker_id: 1,
                shocker: "a".into(),
                action: Action::Shock,
                intensity,
                duration_ms: 1000,
                via: via.into(),
                label: None,
                who: None,
            })
        };
        t.e.hub_event(seen("share", 10), t.now);
        t.e.tick(t.now);
        assert!(t.e.take_effects().contains(&Effect::Osc("Active".into(), Kind::Bool, 1.0)));
        t.wait(1000);

        let sent = t.tap("Press").remove(0);
        let lines = t.e.log.len();
        t.e.hub_event(seen("api", sent.intensity), t.now);
        assert_eq!(t.e.log.len(), lines);
    }

    #[test]
    fn test_button_never_shocks() {
        let mut t = T::new();
        let trigger = t.e.rules.triggers[0].clone();
        t.e.test(&trigger, t.now);
        assert_eq!(t.commands()[0].action, Action::Vibrate);
    }
}
