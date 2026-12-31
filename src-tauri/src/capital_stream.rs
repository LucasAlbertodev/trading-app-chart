//! Capital.com live prices: one WebSocket for the whole app (at most 40 instruments, Capital.com's
//! limit), fanned out to the pages over server-sent events. Port of `CapitalStreamer`.

use crate::capital::Capital;
use crate::stream::Subscription;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub const CAPITAL_STREAM_URL: &str = "wss://api-streaming-capital.backend-capital.com/connect";
const MAX_EPICS: usize = 40;
const SETTLE: Duration = Duration::from_millis(250);
/// The socket session lasts 10 minutes: a ping every 4 (it keeps the REST session alive too).
const PING_EVERY: Duration = Duration::from_secs(4 * 60);

#[derive(Default)]
struct Shared {
    clients: HashMap<u64, (HashSet<String>, mpsc::UnboundedSender<String>)>,
    next_id: u64,
}

pub struct CapitalStreamer {
    shared: Arc<Mutex<Shared>>,
    cmd: mpsc::UnboundedSender<()>,
}

/// The epics to watch: everything the pages ask for, sorted, at most 40.
fn wanted(shared: &Mutex<Shared>) -> Vec<String> {
    let all: BTreeSet<String> = shared.lock().unwrap().clients.values().flat_map(|(s, _)| s.iter().cloned()).collect();
    all.into_iter().take(MAX_EPICS).collect()
}

impl CapitalStreamer {
    /// Starts the background task (must be inside a Tokio runtime). It connects when someone is
    /// watching and the account is configured, and reconnects when the list or the credentials change.
    pub fn new(capital: Arc<Capital>, url: impl Into<String>) -> Arc<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (cmd, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(capital, url.into(), shared.clone(), rx));
        Arc::new(Self { shared, cmd })
    }

    pub fn attach(self: &Arc<Self>, symbols: HashSet<String>) -> Subscription {
        let (tx, rx) = mpsc::unbounded_channel();
        let id = {
            let mut s = self.shared.lock().unwrap();
            let id = s.next_id;
            s.next_id += 1;
            s.clients.insert(id, (symbols, tx.clone()));
            id
        };
        let _ = self.cmd.send(());
        let me = self.clone();
        Subscription::new(rx, tx, id, Arc::new(move |id| me.detach(id)))
    }

    fn detach(&self, id: u64) {
        self.shared.lock().unwrap().clients.remove(&id);
        let _ = self.cmd.send(());
    }
}

fn fan_out(shared: &Mutex<Shared>, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    if m.get("destination").and_then(Value::as_str) != Some("quote") {
        return;
    }
    let Some(p) = m.get("payload").filter(|p| p.is_object()) else { return };
    let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
    let Some(price) = num("bid").or_else(|| num("ofr")) else { return };
    let Some(epic) = p.get("epic").and_then(Value::as_str) else { return };
    let mut tick = Map::new();
    tick.insert("s".into(), json!(epic));
    tick.insert("p".into(), json!(price));
    for (from, to) in [("bid", "b"), ("ofr", "a")] {
        if let Some(v) = p.get(from) {
            tick.insert(to.into(), v.clone());
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let t = p.get("timestamp").filter(|v| v.as_f64().map_or(false, |x| x != 0.0)).cloned().unwrap_or(json!(now));
    tick.insert("t".into(), t);
    let line = format!("data: {}\n\n", Value::Object(tick));
    for (symbols, tx) in shared.lock().unwrap().clients.values().map(|(s, t)| (s, t)) {
        if symbols.contains(epic) {
            let _ = tx.send(line.clone());
        }
    }
}

/// Waits for any change (a page came or went) and lets the burst settle.
async fn settle(rx: &mut mpsc::UnboundedReceiver<()>) -> bool {
    if rx.recv().await.is_none() {
        return false;
    }
    tokio::time::sleep(SETTLE).await;
    while rx.try_recv().is_ok() {}
    true
}

async fn run(capital: Arc<Capital>, url: String, shared: Arc<Mutex<Shared>>, mut rx: mpsc::UnboundedReceiver<()>) {
    let mut changes = capital.on_change();
    let mut retry: u32 = 0;
    let mut seq: u64 = 0;
    loop {
        let key = wanted(&shared);
        if key.is_empty() || !capital.configured() {
            // Nothing to watch yet: wait for a page or for the credentials.
            tokio::select! {
                more = settle(&mut rx) => if !more { return },
                c = changes.changed() => if c.is_err() { return },
            }
            continue;
        }
        let tokens = match capital.tokens().await {
            Ok(t) => t,
            Err(_) => {
                if backoff(&mut retry, &mut rx, &mut changes).await { continue } else { return }
            }
        };
        let Ok((mut ws, _)) = tokio_tungstenite::connect_async(url.as_str()).await else {
            if backoff(&mut retry, &mut rx, &mut changes).await { continue } else { return }
        };
        retry = 0;
        let mut send = |ws_destination: &str, payload: Option<Value>| {
            seq += 1;
            let mut m = json!({ "destination": ws_destination, "correlationId": seq.to_string(), "cst": tokens.cst, "securityToken": tokens.token });
            if let Some(p) = payload {
                m["payload"] = p;
            }
            Message::text(m.to_string())
        };
        let _ = ws.send(send("marketData.subscribe", Some(json!({ "epics": key })))).await;
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        let mut closed_by_server = false;
        'connected: loop {
            tokio::select! {
                msg = ws.next() => match msg {
                    Some(Ok(Message::Text(t))) => fan_out(&shared, t.as_str()),
                    Some(Ok(Message::Binary(b))) => fan_out(&shared, &String::from_utf8_lossy(&b)),
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    _ => { closed_by_server = true; break 'connected }
                },
                _ = ping.tick() => {
                    if ws.send(send("ping", None)).await.is_err() { closed_by_server = true; break 'connected }
                    capital.touch();
                }
                more = settle(&mut rx) => {
                    if !more { return }
                    if wanted(&shared) != key { break 'connected } // the list changed: reconnect with the new one
                }
                c = changes.changed() => { if c.is_err() { return } break 'connected } // new credentials
            }
        }
        let _ = ws.close(None).await;
        if closed_by_server {
            capital.forget_session(); // in case it expired: the next attempt logs in again
            if backoff(&mut retry, &mut rx, &mut changes).await { continue } else { return }
        }
    }
}

/// Waits before trying again (1 s, 2 s ... 30 s), or less if a page or the credentials change. False
/// when the app is shutting down.
async fn backoff(retry: &mut u32, rx: &mut mpsc::UnboundedReceiver<()>, changes: &mut tokio::sync::watch::Receiver<u64>) -> bool {
    let wait = Duration::from_millis((1000u64 << (*retry).min(5)).min(30_000));
    *retry += 1;
    tokio::select! {
        _ = tokio::time::sleep(wait) => true,
        more = rx.recv() => more.is_some(),
        c = changes.changed() => c.is_ok(),
    }
}
