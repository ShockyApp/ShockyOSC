//! Commands straight to the ESP32 over the local network: signed UDP packets, format in the Shocky server's main.cpp.
//!
//! The server hands out the tickets. A command is repeated until the ESP32 answers, which is safe: it runs each one
//! once, and only within 2 seconds.
use crate::engine::{Command, Route};
use crate::rules::Action;
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

const PORT: u16 = 47832;
const PING: u8 = 0;
const REPEAT: Duration = Duration::from_millis(100);
/// Stop repeating here, well before the ESP32 would call it too old.
const REPEAT_FOR: Duration = Duration::from_millis(350);
const GIVE_UP: Duration = Duration::from_millis(700);
/// Slower than this, the cloud isn't any worse.
const TOO_SLOW: Duration = Duration::from_millis(250);

/// The server's answer to `{"local": true}`.
#[derive(Deserialize)]
pub struct Update {
    pub devices: Vec<Device>,
}

#[derive(Deserialize)]
pub struct Device {
    pub id: i64,
    /// Between the server and the ESP32, there and back.
    pub latency_ms: Option<u32>,
    ip: Option<Ipv4Addr>,
    tickets: Vec<Ticket>,
    #[serde(skip)]
    link: Link,
}

#[derive(Deserialize, Clone, PartialEq)]
struct Ticket {
    shocker_id: i64,
    ticket: [u8; 14],
    key: [u8; 32],
}

#[derive(Default, Clone, Copy)]
struct Link {
    /// The ESP32's clock, and when it said so.
    clock: Option<(u32, Instant)>,
    /// Round trip, while it's answering.
    rtt: Option<Duration>,
}

struct Pending {
    device: i64,
    /// None for a ping.
    command: Option<Command>,
    key: [u8; 32],
    packet: Vec<u8>,
    to: (Ipv4Addr, u16),
    first: Instant,
    last: Instant,
}

/// A command the ESP32 didn't do, or may not have.
#[derive(Debug, PartialEq)]
pub struct Failed {
    pub command: Command,
    pub why: &'static str,
    pub maybe_ran: bool,
}

pub struct Local {
    pub socket: UdpSocket,
    port: u16,
    devices: Vec<Device>,
    pending: HashMap<u32, Pending>,
    seq: u32,
}

impl Local {
    pub async fn new() -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        Ok(Local { socket, port: PORT, devices: vec![], pending: HashMap::new(), seq: rand::random() })
    }

    /// New tickets. Then check that each ESP32 still answers.
    pub fn update(&mut self, mut new: Vec<Device>) {
        for d in &mut new {
            if let Some(old) = self.devices.iter().find(|o| o.id == d.id && o.ip == d.ip && o.tickets == d.tickets) {
                d.link = old.link;
            }
        }
        self.devices = new;
        let pings: Vec<_> =
            self.devices.iter().filter_map(|d| Some((d.id, d.ip?, d.tickets.first()?.clone()))).collect();
        for (id, ip, ticket) in pings {
            self.send(id, ip, &ticket, None, 0);
        }
    }

    /// How commands reach each ESP32 right now. `server` is the round trip to the server.
    pub fn routes(&self, server: Duration) -> HashMap<i64, Route> {
        let route = |d: &Device| match d.link.rtt {
            Some(rtt) => Some(Route { local: true, ms: ms(rtt) }),
            None => Some(Route { local: false, ms: ms(server) + d.latency_ms? }),
        };
        self.devices.iter().filter_map(|d| Some((d.id, route(d)?))).collect()
    }

    /// True if it went out. A stop also tries an ESP32 that isn't answering, as it goes through the server too.
    pub fn command(&mut self, c: &Command) -> bool {
        let stop = c.action == Action::Stop;
        if stop {
            // Or a repeat of the shock could arrive after the stop
            for p in
                self.pending.values_mut().filter(|p| p.command.as_ref().is_some_and(|x| x.shocker_id == c.shocker_id))
            {
                p.packet.clear();
            }
        }
        let found = self.devices.iter().find_map(|d| {
            let ticket = d.tickets.iter().find(|t| t.shocker_id == c.shocker_id)?;
            let (clock, at) = d.link.clock.filter(|_| stop || d.link.rtt.is_some())?;
            Some((d.id, d.ip?, ticket.clone(), clock.wrapping_add(at.elapsed().as_millis() as u32)))
        });
        let Some((id, ip, ticket, clock)) = found else { return false };
        self.send(id, ip, &ticket, Some(c.clone()), clock);
        true
    }

    fn send(&mut self, device: i64, ip: Ipv4Addr, ticket: &Ticket, command: Option<Command>, clock: u32) {
        self.seq = self.seq.wrapping_add(1);
        let (kind, intensity, duration) = command.as_ref().map_or((PING, 0, 0), |c| {
            let kind = match c.action {
                Action::Shock => 1,
                Action::Vibrate => 2,
                Action::Beep => 3,
                Action::Stop => 4,
            };
            (kind, c.intensity as u8, c.duration_ms as u16) // the engine's limits fit: 99% and 30000 ms
        });
        let mut packet = ticket.ticket.to_vec();
        packet.extend([kind, intensity]);
        packet.extend(duration.to_be_bytes());
        packet.extend(self.seq.to_be_bytes());
        packet.extend(clock.to_be_bytes());
        packet.extend(&sign(&ticket.key, &packet).finalize().into_bytes()[..16]);
        let to = (ip, self.port);
        let _ = self.socket.try_send_to(&packet, to.into()); // a failed send ends like a lost packet: no answer
        let now = Instant::now();
        self.pending.insert(self.seq, Pending { device, command, key: ticket.key, packet, to, first: now, last: now });
    }

    /// A packet came in. Only a signed answer to something we sent counts.
    pub fn received(&mut self, data: &[u8]) -> Option<Failed> {
        let (body, mac) = data.split_at_checked(9).filter(|(_, mac)| mac.len() == 16)?;
        let number = |at: usize| u32::from_be_bytes(body[at..at + 4].try_into().unwrap());
        sign(&self.pending.get(&number(0))?.key, body).verify_truncated_left(mac).ok()?;
        let p = self.pending.remove(&number(0))?;
        let current = |d: &&mut Device| d.id == p.device && d.tickets.iter().any(|t| t.key == p.key);
        if let Some(d) = self.devices.iter_mut().find(current) {
            d.link.clock = Some((number(4), Instant::now())); // also from a refusal, so a wrong clock fixes itself
            if p.command.is_none() {
                // From the last send: an answer to an earlier one only makes this too short, and the next ping fixes it
                let rtt = p.last.elapsed();
                d.link.rtt = (rtt < TOO_SLOW).then_some(rtt);
            }
        }
        let command = p.command.filter(|c| body[8] != 0 && c.action != Action::Stop)?;
        Some(Failed { command, why: "the ESP32 refused it", maybe_ran: false })
    }

    /// Repeat what's unanswered. An ESP32 that stays silent is left to the cloud until a ping gets through.
    pub fn tick(&mut self) -> Vec<Failed> {
        for p in self.pending.values_mut() {
            if p.last.elapsed() >= REPEAT && p.first.elapsed() < REPEAT_FOR && !p.packet.is_empty() {
                p.last = Instant::now();
                let _ = self.socket.try_send_to(&p.packet, p.to.into());
            }
        }
        let gone: Vec<_> = self.pending.extract_if(|_, p| p.first.elapsed() > GIVE_UP).map(|(_, p)| p).collect();
        for p in &gone {
            // Not for old tickets: those fail whenever the server renews them
            let current = |d: &&mut Device| d.id == p.device && d.tickets.iter().any(|t| t.key == p.key);
            if let Some(d) = self.devices.iter_mut().find(current) {
                d.link.rtt = None;
            }
        }
        failed(gone)
    }

    /// The connection is over: everything unanswered.
    pub fn close(&mut self) -> Vec<Failed> {
        failed(self.pending.drain().map(|(_, p)| p))
    }
}

fn failed(pending: impl IntoIterator<Item = Pending>) -> Vec<Failed> {
    let shocks = pending.into_iter().filter_map(|p| p.command.filter(|c| c.action != Action::Stop));
    shocks.map(|command| Failed { command, why: "the ESP32 didn't answer", maybe_ran: true }).collect()
}

fn sign(key: &[u8], data: &[u8]) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(key).expect("any key length works").chain_update(data)
}

fn ms(d: Duration) -> u32 {
    (d.as_secs_f64() * 1000.0).round().max(1.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::time::{sleep, timeout};

    const KEY: [u8; 32] = [7; 32];

    async fn setup() -> (Local, UdpSocket) {
        let esp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut local = Local::new().await.unwrap();
        local.port = esp.local_addr().unwrap().port();
        local.socket.writable().await.unwrap();
        local.update(devices());
        (local, esp)
    }

    fn devices() -> Vec<Device> {
        let tickets = json!([{"shocker_id": 3, "ticket": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14], "key": KEY}]);
        let update = json!({"devices": [{"id": 1, "latency_ms": 40, "ip": "127.0.0.1", "tickets": tickets}]});
        serde_json::from_value::<Update>(update).unwrap().devices
    }

    fn command(action: Action) -> Command {
        Command { shocker_id: 3, action, intensity: 25, duration_ms: 1000, at: Instant::now() }
    }

    async fn packet(esp: &UdpSocket) -> Option<Vec<u8>> {
        let mut buf = [0; 100];
        let len = timeout(Duration::from_millis(50), esp.recv(&mut buf)).await.ok()?.unwrap();
        Some(buf[..len].to_vec())
    }

    fn reply(packet: &[u8], clock: u32, refused: u8) -> Vec<u8> {
        let mut r = packet[18..22].to_vec();
        r.extend(clock.to_be_bytes());
        r.push(refused);
        r.extend(&sign(&KEY, &r).finalize().into_bytes()[..16]);
        r
    }

    #[tokio::test]
    async fn local_once_the_esp32_answers_and_cloud_when_it_stops() {
        let (mut local, esp) = setup().await;
        let server = Duration::from_millis(50);
        assert!(!local.command(&command(Action::Shock)), "not before it answered");
        assert_eq!(local.routes(server)[&1], Route { local: false, ms: 90 });

        let ping = packet(&esp).await.unwrap();
        let mut forged = reply(&ping, 5000, 0);
        forged[5] ^= 1;
        local.received(&forged);
        assert!(!local.routes(server)[&1].local);
        local.received(&reply(&ping, 5000, 0));
        assert!(local.routes(server)[&1].local);

        assert!(local.command(&command(Action::Shock)));
        let shock = packet(&esp).await.unwrap();
        assert_eq!((shock.len(), &shock[14..18]), (42, &[1, 25, 3, 232][..]));
        let at = u32::from_be_bytes(shock[22..26].try_into().unwrap());
        assert!((5000..5100).contains(&at), "in the ESP32's own time");
        assert_eq!(shock[26..], sign(&KEY, &shock[..26]).finalize().into_bytes()[..16]);
        let refused = local.received(&reply(&shock, 90_000, 1)).unwrap();
        assert!(!refused.maybe_ran);

        local.command(&command(Action::Shock));
        let first = packet(&esp).await.unwrap();
        let at = u32::from_be_bytes(first[22..26].try_into().unwrap());
        assert!((90_000..90_100).contains(&at), "the refusal corrected the clock");
        sleep(REPEAT).await;
        assert!(local.tick().is_empty());
        assert_eq!(packet(&esp).await.unwrap(), first, "a repeat is the same packet, so it can't run twice");
        sleep(GIVE_UP).await;
        assert!(local.tick()[0].maybe_ran);
        assert!(!local.command(&command(Action::Shock)) && local.command(&command(Action::Stop)));
    }

    #[tokio::test]
    async fn a_stop_ends_the_repeats_of_a_shock() {
        let (mut local, esp) = setup().await;
        let ping = packet(&esp).await.unwrap();
        local.received(&reply(&ping, 0, 0));
        local.command(&command(Action::Shock));
        local.command(&command(Action::Stop));
        assert_eq!((packet(&esp).await.unwrap()[14], packet(&esp).await.unwrap()[14]), (1, 4));
        sleep(REPEAT).await;
        local.tick();
        assert_eq!(packet(&esp).await.unwrap()[14], 4);
        assert_eq!(packet(&esp).await, None);
    }
}
