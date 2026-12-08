//! Shocky OSC: links a Shocky server to VRChat avatar parameters.
//!
//! osc.rs (VRChat) <-> engine.rs (all decisions) <-> hub.rs (Shocky, and local.rs to the ESP32), set up from ui/.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod config;
mod engine;
mod hub;
mod local;
mod osc;
mod rules;
mod ui;

use engine::{Command, Effect, Engine};
use rules::Kind;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

/// The engine, shared by the connections and the window. Keep `with` calls short: they hold up Stop.
pub struct Core {
    engine: Mutex<Engine>,
    osc: UnboundedSender<(String, Kind, f64)>,
    hub: UnboundedSender<Command>,
}

impl Core {
    fn new(engine: Engine) -> (Self, UnboundedReceiver<(String, Kind, f64)>, UnboundedReceiver<Command>) {
        let (osc, osc_rx) = unbounded_channel();
        let (hub, hub_rx) = unbounded_channel();
        (Core { engine: Mutex::new(engine), osc, hub }, osc_rx, hub_rx)
    }

    /// Use the engine, then send out whatever it decided.
    pub fn with<R>(&self, f: impl FnOnce(&mut Engine, Instant) -> R) -> R {
        // Stop must keep working even if another thread crashed while holding the lock
        let mut engine = self.engine.lock().unwrap_or_else(PoisonError::into_inner);
        let result = f(&mut engine, Instant::now());
        for effect in engine.take_effects() {
            match effect {
                Effect::Osc(param, kind, value) => drop(self.osc.send((param, kind, value))),
                Effect::Command(c) => drop(self.hub.send(c)),
            }
        }
        result
    }

    pub fn note(&self, text: String) {
        self.with(|e, now| e.note(text, now));
    }
}

fn main() {
    if let Err(e) = start() {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Shocky OSC").set_description(e).show();
    }
}

fn start() -> Result<(), String> {
    // Two copies would both answer every touch. Holding this port is the lock.
    let _only = std::net::UdpSocket::bind("127.0.0.1:47831").map_err(|_| "Shocky OSC is already running.")?;
    let store = config::Store::open().map_err(|e| format!("Can't open the settings folder: {e}"))?;
    let (cfg, rules, damaged) = store.load()?;

    let (core, osc_rx, hub_rx) = Core::new(Engine::new(cfg.clone(), rules.clone()));
    let core = Arc::new(core);
    damaged.into_iter().for_each(|n| core.note(n));
    let (login, login_rx) = watch::channel(hub::Login { server: cfg.server.clone(), key: cfg.api_key.clone() });

    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.spawn(osc::receive(core.clone(), cfg.listen_port));
    runtime.spawn(osc::send(core.clone(), cfg.send_port, osc_rx));
    runtime.spawn(hub::run(core.clone(), login_rx, hub_rx));
    let ticking = core.clone();
    runtime.spawn(async move {
        let mut every = tokio::time::interval(Duration::from_millis(20));
        loop {
            every.tick().await;
            ticking.with(|e, now| e.tick(now));
        }
    });

    let result = ui::run(core.clone(), store, cfg, rules, login);
    // Closing the window mid-command: stop it, and give the message a moment to leave
    core.with(|e, now| e.stop_ours(now));
    std::thread::sleep(Duration::from_millis(300));
    result
}
