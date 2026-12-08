//! VRChat over OSC, plus just enough OSCQuery and mDNS for VRChat to find us on any free port.
//!
//! Everything listens on 127.0.0.1 and advertises 127.0.0.1. A wider listener would let anyone on the network, or
//! a housemate's VRChat, set off triggers.
use crate::Core;
use crate::rules::Kind;
use rosc::{OscMessage, OscPacket, OscType};
use serde_json::json;
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{io, mem};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{interval, sleep, timeout};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PARAMS: &str = "/avatar/parameters/";
const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);

/// `listen` 0 means any free port, announced over mDNS.
pub async fn receive(core: Arc<Core>, listen: u16) {
    let socket = match UdpSocket::bind((LOCAL, listen)).await {
        Ok(s) => s,
        Err(e) => return core.note(format!("Can't listen on OSC port {listen}: {e}. Is another OSC app using it?")),
    };
    if listen == 0 {
        match (socket.local_addr(), TcpListener::bind((LOCAL, 0)).await) {
            (Ok(addr), Ok(http)) => {
                tokio::spawn(advertise(core.clone(), addr.port(), http));
            }
            (_, Err(e)) | (Err(e), _) => core.note(format!("VRChat can't find this app: {e}")),
        }
    }
    let mut buf = vec![0; 65_536];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, _)) => {
                if let Ok((_, packet)) = rosc::decoder::decode_udp(&buf[..n]) {
                    handle(&core, packet);
                }
            }
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

fn handle(core: &Core, packet: OscPacket) {
    let m = match packet {
        OscPacket::Bundle(b) => return b.content.into_iter().for_each(|p| handle(core, p)),
        OscPacket::Message(m) => m,
    };
    if m.addr == "/avatar/change" {
        return core.with(|e, now| e.avatar_changed(now));
    }
    let value = match m.args.first() {
        Some(OscType::Bool(b)) => (Kind::Bool, f64::from(*b)),
        Some(OscType::Int(i)) => (Kind::Int, f64::from(*i)),
        Some(OscType::Float(f)) => (Kind::Float, f64::from(*f)),
        _ => return,
    };
    if let Some(param) = m.addr.strip_prefix(PARAMS) {
        core.with(|e, now| e.osc(param, value.0, value.1, now));
    }
}

pub async fn send(core: Arc<Core>, port: u16, mut params: UnboundedReceiver<(String, Kind, f64)>) {
    let socket = match UdpSocket::bind((LOCAL, 0)).await {
        Ok(s) => s,
        Err(e) => return core.note(format!("Can't send OSC: {e}")),
    };
    while let Some((param, kind, value)) = params.recv().await {
        let arg = match kind {
            Kind::Bool => OscType::Bool(value >= 0.5),
            Kind::Int => OscType::Int(value as i32),
            Kind::Float => OscType::Float(value as f32),
        };
        let message = OscPacket::Message(OscMessage { addr: format!("{PARAMS}{param}"), args: vec![arg] });
        if let Ok(bytes) = rosc::encoder::encode(&message) {
            let _ = socket.send_to(&bytes, (LOCAL, port)).await; // VRChat not running is normal
        }
    }
}

// ---- letting VRChat find us ----

async fn advertise(core: Arc<Core>, osc_port: u16, http: TcpListener) {
    let Ok(http_addr) = http.local_addr() else { return };
    // A name per run: VRChat remembers the port it first saw for a name
    let name = format!("shocky-osc-{osc_port}");
    tokio::spawn(serve_query(name.clone(), osc_port, http));
    let answers = [answer(&name, "_oscjson", "_tcp", http_addr.port()), answer(&name, "_osc", "_udp", osc_port)];
    if let Err(e) = announce(&answers).await {
        core.note(format!("VRChat can't find this app ({e}). Set the listening port to 9001 under Setup"));
    }
}

/// OSCQuery: VRChat asks for our OSC port, then which addresses we want.
async fn serve_query(name: String, osc_port: u16, http: TcpListener) {
    let host = json!({
        "NAME": name, "OSC_IP": LOCAL, "OSC_PORT": osc_port, "OSC_TRANSPORT": "UDP",
        "EXTENSIONS": {"ACCESS": true, "VALUE": true, "TYPE": true, "RANGE": false, "CLIPMODE": false}
    });
    let change = json!({"FULL_PATH": "/avatar/change", "ACCESS": 2, "TYPE": "s"});
    let params = json!({"FULL_PATH": "/avatar/parameters", "ACCESS": 0});
    let avatar = json!({"FULL_PATH": "/avatar", "ACCESS": 0, "CONTENTS": {"change": change, "parameters": params}});
    let root = json!({"FULL_PATH": "/", "ACCESS": 0, "CONTENTS": {"avatar": avatar}});
    let (host, root) = (host.to_string(), root.to_string());
    loop {
        let Ok((mut client, _)) = http.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (host, root) = (host.clone(), root.clone());
        tokio::spawn(async move {
            let mut request = [0; 2048];
            let n = timeout(Duration::from_secs(5), client.read(&mut request)).await.ok()?.ok()?;
            let line = String::from_utf8_lossy(&request[..n]);
            let body = if line.lines().next()?.contains("HOST_INFO") { host } else { root };
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            client.write_all(format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.ok()
        });
    }
}

/// Announce regularly, and whenever someone asks for OSC services.
async fn announce(answers: &[Vec<u8>]) -> io::Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?; // Windows and other apps share this port
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS.port()).into())?;
    let socket = UdpSocket::from_std(socket.into())?;

    let mut buf = [0; 9000];
    let mut every = interval(Duration::from_secs(20));
    let mut joined = vec![];
    let mut last: Option<Instant> = None;
    loop {
        tokio::select! {
            _ = every.tick() => {}
            got = socket.recv_from(&mut buf) => match got {
                Ok((n, _)) if is_osc_query(&buf[..n]) && last.is_none_or(|t| t.elapsed().as_millis() > 500) => {}
                Ok(_) => continue,
                Err(_) => { sleep(Duration::from_millis(100)).await; continue }
            }
        }
        last = Some(Instant::now());
        // Looked up each time: Wi-Fi and VPNs come and go
        for ip in if_addrs::get_if_addrs()?
            .into_iter()
            .filter_map(|i| if let IpAddr::V4(ip) = i.ip() { Some(ip) } else { None })
        {
            if !joined.contains(&ip) && socket.join_multicast_v4(*MDNS.ip(), ip).is_ok() {
                joined.push(ip);
            }
            if SockRef::from(&socket).set_multicast_if_v4(&ip).is_ok() {
                for a in answers {
                    let _ = socket.send_to(a, MDNS).await;
                }
            }
        }
    }
}

/// A DNS question (not an answer) that mentions an OSC service.
fn is_osc_query(packet: &[u8]) -> bool {
    let has = |label: &[u8]| packet.windows(label.len()).any(|w| w == label);
    packet.len() > 12 && packet[2] & 0x80 == 0 && (has(b"\x08_oscjson\x04_tcp") || has(b"\x04_osc\x04_udp"))
}

/// mDNS answer "<name> is at 127.0.0.1:<port>". VRChat only accepts it with the PTR record in the answer section.
fn answer(name: &str, service: &str, proto: &str, port: u16) -> Vec<u8> {
    let encode = |labels: &[&str]| {
        let mut out = vec![];
        for l in labels {
            out.push(l.len() as u8);
            out.extend(l.as_bytes());
        }
        out.push(0);
        out
    };
    let kind = encode(&[service, proto, "local"]);
    let full = encode(&[name, service, proto, "local"]);
    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3]; // authoritative answer: 1 answer, 3 additional
    let mut record = |owner: &[u8], code: u8, data: &[u8]| {
        out.extend(owner);
        out.extend([0, code, 0, 1, 0, 0, 0, 120]); // type, class IN, lives 120 s
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
    };
    record(&kind, 12, &full); // PTR
    record(&full, 33, &[&[0, 0, 0, 0], &port.to_be_bytes()[..], &full].concat()); // SRV
    record(&full, 16, b"\x09txtvers=1"); // TXT
    record(&full, 1, &LOCAL.octets()); // A
    mem::take(&mut out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_packets() {
        let a = answer("me", "_oscjson", "_tcp", 0x1234);
        assert!(!is_osc_query(&a), "must not answer our own answers");
        let mut question = a.clone();
        question[2] = 0;
        assert!(is_osc_query(&question));
        assert!(a.ends_with(&[0, 4, 127, 0, 0, 1]));
        assert!(a.windows(6).any(|w| w == [0, 0, 0, 0, 0x12, 0x34]));
    }
}
