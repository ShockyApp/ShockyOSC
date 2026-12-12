//! Clicks through the window without opening it.
use super::*;
use crate::engine::{Engine, HubEvent, Route};
use crate::rules::{Amount, Kind, Num, TOUCH};
use egui_kittest::{Harness, kittest::NodeT, kittest::Queryable};

fn window(name: &str) -> Harness<'static, App> {
    let dir = std::env::temp_dir().join(format!("shocky-osc-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = Config { api_key: "ss_x".into(), names: [(1, "leftleg".into())].into(), ..Default::default() };
    let rules = Rules::parse(TOUCH).unwrap();
    let core = Arc::new(Core::new(Engine::new(cfg.clone(), rules.clone())).0);
    let hello = r#"{"username": "sam", "listening": true, "scopes": ["read", "control"],
        "shockers": [{"id": 1, "name": "Left collar", "device_id": 1, "online": true}],
        "limits": {"types": ["shock", "vibrate", "beep"], "max_intensity": 60, "max_duration_ms": 10000}}"#;
    core.with(|e, now| e.hub_event(HubEvent::Up(serde_json::from_str(hello).unwrap()), now));
    let login = watch::channel(Login { server: String::new(), key: String::new() }).0;
    let app = App::new(core, Store { dir }, cfg, rules, login);
    let mut h = Harness::builder().with_size([640.0, 1400.0]).build_ui_state(|ui, app: &mut App| app.draw(ui), app);
    theme(&h.ctx);
    h.run();
    h
}

fn click(h: &mut Harness<App>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

#[test]
fn stop_button() {
    let mut h = window("stop");
    click(&mut h, "Stop");
    assert_eq!(h.state().core.with(|e, _| e.log[0].1.clone()), "Stop");
}

#[test]
fn latency_shows_while_connected() {
    let mut h = window("latency");
    let event = |h: &mut Harness<App>, e| {
        h.state().core.with(|engine, now| engine.hub_event(e, now));
        h.run();
    };
    event(&mut h, HubEvent::Routes([(1, Route { local: true, ms: 6 })].into()));
    h.get_by_label("Local · 6 ms");
    event(&mut h, HubEvent::Routes([(1, Route { local: false, ms: 85 })].into()));
    h.get_by_label("Cloud · 85 ms");
    h.set_size(egui::vec2(600.0, 1400.0)); // the smallest window, and a slow connection
    event(&mut h, HubEvent::Routes([(1, Route { local: false, ms: 12345 })].into()));
    assert!(h.get_by_label("VRChat").rect().right() < h.get_by_label("Stop").rect().left(), "the bar fits");
    click(&mut h, "Setup");
    assert!(h.get_by_label("Left collar on your avatar").rect().width() >= 240.0);
    assert!(h.get_all_by_label("Cloud · 12345 ms").all(|l| l.rect().right() < 600.0));
    event(&mut h, HubEvent::Device { id: 1, online: false });
    assert!(h.query_by_label("Cloud · 12345 ms").is_none());
}

#[test]
fn touch_is_open_and_its_details_unfold() {
    let mut h = window("touch");
    h.get_by_label("Cooldown time");
    assert!(h.query_by_label("Trigger name").is_none());
    click(&mut h, "What it does");
    h.get_by_label("Trigger name");
    click(&mut h, "What it does");
    assert!(h.query_by_label("Trigger name").is_none());
    click(&mut h, "Feedback to your avatar");
    h.get_by_label("Add feedback");
    click(&mut h, "Test with vibrate");
    assert!(h.state().core.with(|e, _| e.log[0].1.starts_with("Touch leftleg: vibrate")));
}

#[test]
fn new_trigger_with_detect_and_an_in_game_max() {
    let mut h = window("trigger");
    click(&mut h, "Add trigger");
    click(&mut h, "Detect");
    h.state().core.with(|e, now| {
        e.osc("VelocityX", Kind::Float, 1.0, now);
        e.osc("Tail_IsGrabbed", Kind::Bool, 1.0, now);
    });
    h.run();
    assert!(h.query_by_label("VelocityX").is_none(), "VRChat's own parameters are hidden");
    click(&mut h, "Tail_IsGrabbed");
    assert_eq!(h.state().rules.triggers[1].param, "Tail_IsGrabbed");

    h.get_all_by_label("Random").next().unwrap().click();
    h.run();
    h.get_all_by_label("Set in game").nth(1).unwrap().click();
    h.run();
    let Amount::Range(r) = &h.state().rules.triggers[1].intensity else { panic!("not random") };
    assert_eq!(r.min, Num::Fixed(10));
    assert!(matches!(&r.max, Num::Game(v) if v.scale == 100.0 && v.default == 10.0));

    h.get_all_by_label("Fixed").next().unwrap().click();
    h.run();
    click(&mut h, "Switch length in game");
    let t = &h.state().rules.triggers[1];
    assert!(matches!(&t.intensity, Amount::Range(r) if !r.random && r.min == Num::Fixed(10)), "min is kept");
    assert!(matches!(&t.duration_ms, Amount::Range(r) if !r.random && r.random_param.is_some()));
}

#[test]
fn naming_a_shocker_and_no_connect_without_a_server() {
    let mut h = window("setup");
    h.state_mut().cfg.names.clear();
    click(&mut h, "Setup");
    click(&mut h, "Left collar on your avatar");
    h.get_by_label("Left collar on your avatar").type_text("tail");
    h.run();
    assert_eq!(h.state().cfg.names[&1], "tail");

    h.state_mut().draft.server.clear();
    h.run();
    assert!(h.get_by_label("Reconnect").accesskit_node().is_disabled());
    h.state_mut().draft.server = "shocks.example.com".into();
    h.state_mut().draft.key = " ss_new
"
    .into();
    h.run();
    click(&mut h, "Reconnect");
    std::thread::sleep(Duration::from_millis(450));
    h.run();
    let saved = h.state().store.load().unwrap().0;
    assert_eq!((saved.server.as_str(), saved.api_key.as_str()), ("https://shocks.example.com", "ss_new"));
}

#[test]
fn imported_triggers_start_off() {
    let mut h = window("import");
    let path = h.state().store.dir.join("theirs.toml");
    std::fs::write(&path, "[[triggers]]\nname = 'Theirs'\nparam = 'x'\naction = 'shock'").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(Some(path)).unwrap();
    h.state_mut().picking = Some((rx, None));
    h.run();
    let t = &h.state().rules.triggers;
    assert_eq!((t.len(), t[0].enabled, t[1].enabled), (2, true, false));
}

#[test]
fn deleting_a_trigger_requires_confirmation() {
    let mut h = window("confirm");
    click(&mut h, "Delete…");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label("Remove").is_none());
    assert_eq!(h.state().rules.triggers.len(), 1);
    click(&mut h, "Delete…");
    click(&mut h, "Remove");
    assert!(h.state().rules.triggers.is_empty());
}
