//! Yahoo live prices: one upstream WebSocket, fanned out to the page over server-sent events.
//! Port of `YahooStreamer` and `decodePricing` in `server.mjs`.

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub const YAHOO_STREAM_URL: &str = "wss://streamer.finance.yahoo.com/?version=2";
const IDLE_CLOSE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub s: String,
    pub p: f64,
    pub t: i64,
    /// Session: 0 pre, 1 regular, 2 post, 3 extended.
    pub m: i64,
    pub v: Option<i64>,
}

impl Tick {
    pub fn to_json(&self) -> Value {
        let mut o = json!({ "s": self.s, "p": self.p, "t": self.t, "m": self.m });
        if let Some(v) = self.v {
            o["v"] = json!(v);
        }
        o
    }
}

enum Field {
    Varint(u64),
    Double(f64),
    Text(String),
    Float(f32),
}

fn zigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

/// Decodes the protobuf "PricingData" message Yahoo sends (only the fields we use).
pub fn decode_pricing(buf: &[u8]) -> Tick {
    let mut f: HashMap<u64, Field> = HashMap::new();
    let mut i = 0usize;
    let varint = |i: &mut usize| -> u64 {
        let (mut r, mut shift) = (0u64, 0u32);
        loop {
            let Some(&b) = buf.get(*i) else { break };
            *i += 1;
            if shift < 64 {
                r |= ((b & 0x7f) as u64) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 || *i >= buf.len() {
                break;
            }
        }
        r
    };
    while i < buf.len() {
        let key = varint(&mut i);
        let (field, wire) = (key >> 3, key & 7);
        match wire {
            0 => {
                let v = varint(&mut i);
                f.insert(field, Field::Varint(v));
            }
            1 => {
                let Some(b) = buf.get(i..i + 8) else { break };
                f.insert(field, Field::Double(f64::from_le_bytes(b.try_into().expect("8 bytes"))));
                i += 8;
            }
            2 => {
                let len = varint(&mut i) as usize;
                let end = (i + len).min(buf.len());
                f.insert(field, Field::Text(String::from_utf8_lossy(&buf[i.min(end)..end]).into_owned()));
                i += len;
            }
            5 => {
                let Some(b) = buf.get(i..i + 4) else { break };
                f.insert(field, Field::Float(f32::from_le_bytes(b.try_into().expect("4 bytes"))));
                i += 4;
            }
            _ => break,
        }
    }
    let price = match f.get(&2) {
        // Sent as float32: keep the 7 digits it carries.
        Some(Field::Float(x)) => format!("{:.6e}", *x as f64).parse().unwrap_or(f64::NAN),
        Some(Field::Double(x)) => format!("{x:.6e}").parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    Tick {
        s: match f.get(&1) {
            Some(Field::Text(s)) => s.clone(),
            _ => String::new(),
        },
        p: price,
        t: match f.get(&3) {
            Some(Field::Varint(v)) => zigzag(*v),
            _ => now_ms,
        },
        m: match f.get(&7) {
            Some(Field::Varint(v)) => *v as i64,
            _ => 0,
        },
        v: match f.get(&9) {
            Some(Field::Varint(v)) => Some(zigzag(*v)),
            _ => None,
        },
    }
}

enum Cmd {
    Subscribe(Vec<String>),
    Unsubscribe(Vec<String>),
    Restart,
}

struct Client {
    symbols: HashSet<String>,
    tx: mpsc::UnboundedSender<String>,
}

#[derive(Default)]
struct Shared {
    refs: HashMap<String, usize>, // symbol -> number of subscribed pages
    clients: HashMap<u64, Client>,
    next_id: u64,
}

pub struct Streamer {
    shared: Arc<Mutex<Shared>>,
    cmd: mpsc::UnboundedSender<Cmd>,
}

/// One page listening: lines to send (`data: ...\n\n`) arrive on `rx`; dropping it detaches the page.
pub struct Subscription {
    pub rx: mpsc::UnboundedReceiver<String>,
    pub tx: mpsc::UnboundedSender<String>,
    id: u64,
    detach: Arc<dyn Fn(u64) + Send + Sync>,
}

impl Subscription {
    pub fn new(rx: mpsc::UnboundedReceiver<String>, tx: mpsc::UnboundedSender<String>, id: u64, detach: Arc<dyn Fn(u64) + Send + Sync>) -> Self {
        Self { rx, tx, id, detach }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        (self.detach)(self.id);
    }
}

impl Streamer {
    /// Starts the background task that owns the upstream connection (it connects on the first listener).
    pub fn new(url: impl Into<String>) -> Arc<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (cmd, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(url.into(), shared.clone(), rx));
        Arc::new(Self { shared, cmd })
    }

    pub fn attach(self: &Arc<Self>, symbols: HashSet<String>) -> Subscription {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut s = self.shared.lock().unwrap();
        let mut fresh = Vec::new();
        for sym in &symbols {
            let n = s.refs.entry(sym.clone()).or_insert(0);
            if *n == 0 {
                fresh.push(sym.clone());
            }
            *n += 1;
        }
        let id = s.next_id;
        s.next_id += 1;
        s.clients.insert(id, Client { symbols, tx: tx.clone() });
        drop(s);
        let _ = self.cmd.send(Cmd::Subscribe(fresh));
        let me = self.clone();
        Subscription::new(rx, tx, id, Arc::new(move |id| me.detach(id)))
    }

    fn detach(&self, id: u64) {
        let mut s = self.shared.lock().unwrap();
        let Some(client) = s.clients.remove(&id) else { return };
        let mut gone = Vec::new();
        for sym in client.symbols {
            let n = s.refs.get(&sym).copied().unwrap_or(1).saturating_sub(1);
            if n == 0 {
                s.refs.remove(&sym);
                gone.push(sym);
            } else {
                s.refs.insert(sym, n);
            }
        }
        drop(s);
        let _ = self.cmd.send(Cmd::Unsubscribe(gone));
    }

    /// Opens the stream again (through a newly set proxy); nothing to do if it isn't open.
    pub fn restart(&self) {
        let _ = self.cmd.send(Cmd::Restart);
    }
}

fn watching(shared: &Mutex<Shared>) -> bool {
    !shared.lock().unwrap().refs.is_empty()
}

fn fan_out(shared: &Mutex<Shared>, text: &str) {
    let Ok(msg) = serde_json::from_str::<Value>(text) else { return };
    let Some(b64) = msg.get("message").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) else { return };
    let tick = decode_pricing(&raw);
    if tick.s.is_empty() || !tick.p.is_finite() {
        return;
    }
    let line = format!("data: {}\n\n", tick.to_json());
    for c in shared.lock().unwrap().clients.values() {
        if c.symbols.contains(&tick.s) {
            let _ = c.tx.send(line.clone());
        }
    }
}

async fn run(url: String, shared: Arc<Mutex<Shared>>, mut rx: mpsc::UnboundedReceiver<Cmd>) {
    let mut retry: u32 = 0;
    loop {
        // Nothing to do until someone is watching.
        while !watching(&shared) {
            if rx.recv().await.is_none() {
                return;
            }
        }
        let mut restarted = false;
        if let Ok((mut ws, _)) = tokio_tungstenite::connect_async(url.as_str()).await {
            retry = 0;
            // What the upstream socket knows about, so a listener that attached while we were
            // connecting doesn't subscribe twice.
            let mut subscribed: HashSet<String> = shared.lock().unwrap().refs.keys().cloned().collect();
            if !subscribed.is_empty() {
                let all: Vec<&String> = subscribed.iter().collect();
                let _ = ws.send(Message::text(json!({ "subscribe": all }).to_string())).await;
            }
            loop {
                let idle = !watching(&shared);
                tokio::select! {
                    cmd = rx.recv() => match cmd {
                        None => return,
                        Some(Cmd::Subscribe(v)) => {
                            let new: Vec<String> = v.into_iter().filter(|s| subscribed.insert(s.clone())).collect();
                            if !new.is_empty() { let _ = ws.send(Message::text(json!({ "subscribe": new }).to_string())).await; }
                        }
                        Some(Cmd::Unsubscribe(v)) => {
                            let old: Vec<String> = v.into_iter().filter(|s| subscribed.remove(s)).collect();
                            if !old.is_empty() { let _ = ws.send(Message::text(json!({ "unsubscribe": old }).to_string())).await; }
                        }
                        Some(Cmd::Restart) => { restarted = true; let _ = ws.close(None).await; break; }
                    },
                    msg = ws.next() => match msg {
                        Some(Ok(Message::Text(t))) => fan_out(&shared, t.as_str()),
                        Some(Ok(Message::Binary(b))) => fan_out(&shared, &String::from_utf8_lossy(&b)),
                        Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                        _ => break, // closed or failed
                    },
                    _ = tokio::time::sleep(IDLE_CLOSE), if idle => { let _ = ws.close(None).await; break; }
                }
            }
        }
        if !watching(&shared) {
            continue;
        }
        if restarted {
            retry = 0;
            continue;
        }
        tokio::time::sleep(Duration::from_millis((1000u64 << retry.min(5)).min(30_000))).await;
        retry += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// Builds a PricingData message: symbol (1), float price (2), time (3), session (7), volume (9).
    fn pricing(symbol: &str, price: f32, time_ms: i64, session: u64, volume: i64) -> Vec<u8> {
        fn varint(mut v: u64, out: &mut Vec<u8>) {
            loop {
                let b = (v & 0x7f) as u8;
                v >>= 7;
                if v == 0 { out.push(b); break } else { out.push(b | 0x80) }
            }
        }
        let zig = |n: i64| ((n << 1) ^ (n >> 63)) as u64;
        let mut out = vec![(1 << 3) | 2];
        varint(symbol.len() as u64, &mut out);
        out.extend(symbol.as_bytes());
        out.push((2 << 3) | 5);
        out.extend(price.to_le_bytes());
        out.push(3 << 3);
        varint(zig(time_ms), &mut out);
        out.push(7 << 3);
        varint(session, &mut out);
        out.push(9 << 3);
        varint(zig(volume), &mut out);
        out
    }

    #[test]
    fn decodes_a_pricing_message() {
        let t = decode_pricing(&pricing("AAPL", 187.34, 1_765_000_000_123, 1, 4_500_000));
        assert_eq!(t, Tick { s: "AAPL".into(), p: 187.34, t: 1_765_000_000_123, m: 1, v: Some(4_500_000) });
        assert_eq!(t.to_json().to_string(), r#"{"s":"AAPL","p":187.34,"t":1765000000123,"m":1,"v":4500000}"#);
        // Garbage and truncated input never panic.
        for len in 0..pricing("X", 1.0, 5, 0, 1).len() {
            let _ = decode_pricing(&pricing("X", 1.0, 5, 0, 1)[..len]);
        }
        assert!(decode_pricing(&[0xff, 0xff]).p.is_nan());
        assert_eq!(zigzag(0), 0);
        assert_eq!(zigzag(1), -1);
        assert_eq!(zigzag(2), 1);
    }

    #[tokio::test]
    async fn ticks_reach_only_the_pages_watching_that_symbol() {
        // A stand-in for Yahoo's socket: waits for the subscribe message, then sends two ticks.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg {
                    let _ = seen_tx.send(t.to_string());
                    for (sym, price) in [("MSFT", 421.5f32), ("AAPL", 187.25f32)] {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(pricing(sym, price, 1_765_000_000_000, 1, 10));
                        let _ = ws.send(Message::text(json!({ "type": "pricing", "message": b64 }).to_string())).await;
                    }
                }
            }
        });
        let streamer = Streamer::new(url);
        let mut page = streamer.attach(HashSet::from(["AAPL".to_string()]));
        let line = tokio::time::timeout(Duration::from_secs(5), page.rx.recv()).await.expect("a tick arrives").unwrap();
        assert_eq!(line, "data: {\"s\":\"AAPL\",\"p\":187.25,\"t\":1765000000000,\"m\":1,\"v\":10}\n\n");
        let subscribe: Value = serde_json::from_str(&seen_rx.recv().await.unwrap()).unwrap();
        assert_eq!(subscribe, json!({ "subscribe": ["AAPL"] }));
        // The MSFT tick was dropped for this page.
        assert!(tokio::time::timeout(Duration::from_millis(200), page.rx.recv()).await.is_err());
        drop(page);
        assert!(streamer.shared.lock().unwrap().refs.is_empty());
    }
}
