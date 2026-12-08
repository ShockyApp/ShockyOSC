//! The Shocky live connection (`/ws/api`): login, reconnecting, and confirming each command.
//! Commands skip it and go straight to the ESP32 when that answers (local.rs). Stops go both ways.
//!
//! A late shock is worse than none, so shocks are never queued or resent. Stops are, until confirmed.
use crate::Core;
use crate::engine::{Command, HubEvent};
use crate::local::{Local, Update};
use crate::rules::Action;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use socket2::SockRef;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{mpsc::UnboundedReceiver, watch};
use tokio::time::{interval, sleep, timeout};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

const CONFIRM: Duration = Duration::from_secs(2);
/// A command still unsent after this is dropped.
const STALE: Duration = Duration::from_millis(500);
/// The longest any command can run, so a stop older than this has nothing left to stop.
const STOP_FOR: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq)]
pub struct Login {
    pub server: String,
    pub key: String,
}

/// "shocks.example.com" -> "https://shocks.example.com". Plain http only when asked for (a LAN server).
pub fn server_url(text: &str) -> String {
    let text = text.trim().trim_end_matches('/');
    if text.contains("://") { text.into() } else { format!("https://{text}") }
}

pub async fn run(core: Arc<Core>, mut login: watch::Receiver<Login>, mut commands: UnboundedReceiver<Command>) {
    let mut local = match Local::new().await {
        Ok(l) => l,
        Err(e) => return core.note(format!("Can't use the network: {e}")),
    };
    let mut stops: HashMap<i64, Command> = HashMap::new();
    let mut wait = Duration::ZERO;
    loop {
        let current = login.borrow_and_update().clone();
        let ready = ![&current.server, &current.key].iter().any(|s| s.trim().is_empty());
        let why = if !ready {
            wait = Duration::MAX;
            "Enter your server and API key under Setup".to_string()
        } else {
            let mut connected = false;
            let session = session(&core, &current, &mut commands, &mut stops, &mut local, &mut connected);
            let why = tokio::select! {
                e = session => e,
                changed = login.changed() => {
                    if changed.is_err() { return }
                    login.mark_changed();
                    "Reconnecting".into()
                }
            };
            let next = (wait * 2).clamp(Duration::from_secs(1), Duration::from_secs(30));
            wait = if connected { Duration::from_secs(1) } else { next };
            why
        };
        for f in local.close() {
            fail(&core, f.command, f.why, f.maybe_ran);
        }
        core.with(|e, now| e.hub_event(HubEvent::Down(why), now));

        let pause = sleep(wait);
        tokio::pin!(pause);
        loop {
            tokio::select! {
                _ = &mut pause => break,
                changed = login.changed() => {
                    if changed.is_err() { return }
                    login.mark_changed();
                    wait = Duration::ZERO;
                    break;
                }
                c = commands.recv() => match c {
                    None => return,
                    Some(c) if c.action == Action::Stop => {
                        local.command(&c); // the ESP32 may still be listening
                        stops.insert(c.shocker_id, c);
                        if ready && wait > Duration::from_secs(1) {
                            wait = Duration::ZERO;
                            break; // a stop is worth reconnecting for right now
                        }
                    }
                    Some(c) => fail(&core, c, "not connected", false),
                }
            }
        }
    }
}

fn fail(core: &Core, command: Command, why: &str, maybe_ran: bool) {
    core.with(|e, now| e.hub_event(HubEvent::Failed { command, why: why.into(), maybe_ran }, now));
}

/// One connection, until it ends. Returns why.
async fn session(
    core: &Core,
    login: &Login,
    commands: &mut UnboundedReceiver<Command>,
    stops: &mut HashMap<i64, Command>,
    local: &mut Local,
    connected: &mut bool,
) -> String {
    let mut ws = match timeout(Duration::from_secs(10), connect(login)).await {
        Ok(Ok(ws)) => ws,
        Ok(Err(e)) => return e,
        Err(_) => return "The server didn't answer".into(),
    };
    let mut pending: HashMap<u64, (Command, Instant)> = HashMap::new(); // and when it was sent
    let mut id = 0;
    let mut tick = interval(Duration::from_millis(50));
    let mut heard = Instant::now();
    let mut asked = heard;
    let mut server = Duration::ZERO; // round trip
    let mut buf = [0; 64];
    // Every 10 s: new tickets and latencies, and a sign of life. Older servers answer with an error, which is ignored
    let ask = || Message::text(r#"{"local": true}"#);

    let why = loop {
        let command = tokio::select! {
            got = ws.next() => {
                heard = Instant::now();
                let text = match got {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(_))) | None => break "The server closed the connection".into(),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break e.to_string(),
                };
                let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
                match m["event"].as_str() {
                    Some("hello") => match serde_json::from_value(m) {
                        Ok(hello) => {
                            *connected = true;
                            local.update(vec![]); // could be another account's
                            core.with(|e, now| e.hub_event(HubEvent::Up(hello), now));
                            for c in std::mem::take(stops).into_values().filter(|c| c.at.elapsed() < STOP_FOR) {
                                id += 1;
                                let sent = ws.send(message(id, &c)).await;
                                pending.insert(id, (c, Instant::now()));
                                if sent.is_err() { break }
                            }
                            asked = Instant::now();
                            if ws.send(ask()).await.is_err() {
                                break "Connection lost".into();
                            }
                        }
                        Err(e) => break format!("Unexpected reply from the server: {e}"),
                    },
                    Some("error") => break match m["error"].as_str() {
                        Some(why) if !why.starts_with("Log in first") => why.into(),
                        _ => "The server doesn't recognise this API key. Copy it again, or make a new one".into(),
                    },
                    Some("local") => if let Ok(update) = serde_json::from_value::<Update>(m) {
                        server = asked.elapsed();
                        local.update(update.devices);
                    },
                    Some("command") => if let Ok(seen) = serde_json::from_value(m) {
                        core.with(|e, now| e.hub_event(HubEvent::Seen(seen), now));
                    },
                    Some("device") => if let (Some(id), Some(online)) = (m["id"].as_i64(), m["online"].as_bool()) {
                        core.with(|e, now| e.hub_event(HubEvent::Device { id, online }, now));
                    },
                    _ => if let Some((c, _)) = m["id"].as_u64().and_then(|id| pending.remove(&id))
                        && let Some(why) = m["error"].as_str()
                    {
                        // No retry for a refused stop: an ESP32 that's offline stops its shockers by itself
                        fail(core, c, why, false);
                    },
                }
                continue;
            }
            got = local.socket.recv_from(&mut buf) => {
                // An error is just an earlier packet that couldn't be delivered
                if let Ok((len, _)) = got && let Some(f) = local.received(&buf[..len]) {
                    fail(core, f.command, f.why, f.maybe_ran);
                }
                continue;
            }
            c = commands.recv() => match c {
                Some(c) => c,
                None => return "Closing".into(),
            },
            _ = tick.tick() => {
                for f in local.tick() {
                    fail(core, f.command, f.why, f.maybe_ran);
                }
                core.with(|e, now| e.hub_event(HubEvent::Routes(local.routes(server)), now));
                if pending.values().any(|(_, sent)| sent.elapsed() > CONFIRM)
                    || heard.elapsed() > Duration::from_secs(25)
                {
                    break "The server stopped answering".into();
                }
                if *connected && asked.elapsed() > Duration::from_secs(10) {
                    asked = Instant::now();
                    if ws.send(ask()).await.is_err() {
                        break "Connection lost".into();
                    }
                }
                continue;
            }
        };
        if command.action != Action::Stop && (!*connected || command.at.elapsed() > STALE) {
            fail(core, command, "connection too slow", false);
            continue;
        }
        // A shock right after a stop follows it through the server, or the stop could arrive last and end it
        let stopping = pending.values().any(|(p, _)| p.action == Action::Stop && p.shocker_id == command.shocker_id);
        let stop = command.action == Action::Stop;
        if (stop || !stopping) && local.command(&command) && !stop {
            continue;
        }
        if !*connected {
            stops.insert(command.shocker_id, command);
            continue;
        }
        id += 1;
        let text = message(id, &command);
        pending.insert(id, (command, Instant::now()));
        // A stalled network blocks here, so it needs its own time limit
        if !matches!(timeout(CONFIRM, ws.send(text)).await, Ok(Ok(()))) {
            break "Connection lost".into();
        }
    };
    // Dropping the socket resets it (see connect), so nothing still buffered arrives late
    for (c, _) in pending.into_values() {
        if c.action == Action::Stop {
            stops.insert(c.shocker_id, c);
        } else {
            fail(core, c, "not confirmed", true);
        }
    }
    why
}

fn message(id: u64, c: &Command) -> Message {
    let body = json!({"id": id, "shocker_id": c.shocker_id, "type": c.action,
                      "intensity": c.intensity, "duration_ms": c.duration_ms});
    Message::text(body.to_string())
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

async fn connect(login: &Login) -> Result<Ws, String> {
    let url = server_url(&login.server);
    let Some(rest) = url.strip_prefix("http") else { return Err("The server address isn't valid".into()) };
    let mut request = format!("ws{rest}/ws/api").into_client_request().map_err(|_| "The server address isn't valid")?;
    let bearer =
        HeaderValue::from_str(&format!("Bearer {}", login.key.trim())).map_err(|_| "The API key isn't valid")?;
    request.headers_mut().insert("Authorization", bearer);
    let host = request.uri().host().unwrap_or_default().to_string();
    let port = request.uri().port_u16().unwrap_or(if url.starts_with("https") { 443 } else { 80 });
    let tcp = TcpStream::connect((host.trim_matches(['[', ']']), port))
        .await
        .map_err(|e| format!("Can't reach {host}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let _ = SockRef::from(&tcp).set_linger(Some(Duration::ZERO));
    let (ws, _) = tokio_tungstenite::client_async_tls(request, tcp).await.map_err(|e| format!("Can't connect: {e}"))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::engine::Engine;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn stops_survive_a_reconnect_and_shocks_do_not() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let (core, _osc, _hub) = Core::new(Engine::new(Config::default(), Default::default()));
        let (_login, rx) = watch::channel(Login { server: url, key: "ss_x".into() });
        let (tx, commands) = mpsc::unbounded_channel();
        tokio::spawn(run(Arc::new(core), rx, commands));
        let hello = || Message::text(r#"{"event": "hello", "scopes": ["control"], "username": "t"}"#);
        let send = |action| {
            tx.send(Command { shocker_id: 1, action, intensity: 5, duration_ms: 300, at: Instant::now() }).unwrap()
        };

        let mut ws = tokio_tungstenite::accept_async(server.accept().await.unwrap().0).await.unwrap();
        ws.send(hello()).await.unwrap();
        sleep(Duration::from_millis(50)).await;
        send(Action::Shock);
        send(Action::Stop);
        for kind in ["local", "shock", "stop"] {
            assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains(kind));
        }
        drop(ws); // neither was confirmed

        let mut ws = tokio_tungstenite::accept_async(server.accept().await.unwrap().0).await.unwrap();
        send(Action::Shock); // before hello: must be dropped, not queued
        sleep(Duration::from_millis(50)).await;
        ws.send(hello()).await.unwrap();
        let got = ws.next().await.unwrap().unwrap();
        assert!(got.to_text().unwrap().contains("stop"));
        assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains("local"));
        assert!(timeout(Duration::from_millis(300), ws.next()).await.is_err(), "nothing else is resent");
    }

    #[test]
    fn server_addresses() {
        assert_eq!(server_url(" shocks.example.com/ "), "https://shocks.example.com");
        assert_eq!(server_url("http://192.168.1.5:8000"), "http://192.168.1.5:8000");
    }
}
