//! ntwk's default syncer: the sync protocol (ntwk-sync, ../../sync) in an actor of its own, for a
//! host that wants its node synced without an app doing it.
//!
//! Its scopes are state machines, one each. Its policy:
//!
//! - `sync(sm, keys)`: sync this machine with nodes holding these keys, and with my own nodes (the
//!   ones holding this syncer's key: every node of mine shares a key folder).
//! - `everything(true)`: sync every machine with my own nodes, and take up any machine they have.
//!
//! To its node it is one more client: it watches it (every event, from the first) to keep its
//! index, one set of ids per machine, and admits what peers send. It reads an event only to learn
//! its machine. An app that knows what its machines mean (which belong together, who may have
//! them) drives ntwk-sync itself instead.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_sync::{App, Out, Sync};
use packr_guest::{export, import, pack_types, Value, ValueType};
use sha2::{Digest, Sha256};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "syncer.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/tcp", name = "connect")]
fn tcp_connect(address: String) -> Result<String, String>;

#[import(module = "theater:simple/tcp", name = "listen")]
fn tcp_listen(address: String) -> Result<String, String>;

#[import(module = "theater:simple/tcp", name = "activate")]
fn tcp_activate(conn: String) -> Result<(), String>;

#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;

#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Vec<u8>) -> Result<u64, String>;

#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "theater:simple/keys", name = "key-new")]
fn key_new(name: String) -> Result<String, String>;

#[import(module = "theater:simple/keys", name = "public")]
fn key_public(name: String) -> Result<String, String>;

#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;

#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;

#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;

/// The key a syncer proves itself with: one per key folder, so all my nodes share it
const KEY: &str = "ntwk-node";

// ── the app the protocol runs for ───────────────────────────────────────────

struct Node {
    node: String,
    key: String,
    /// every machine's ids
    index: BTreeMap<String, BTreeSet<String>>,
    /// who each named machine syncs with, besides my own nodes
    rules: BTreeMap<String, BTreeSet<String>>,
    everything: bool,
}

impl App for Node {
    fn key(&self) -> String {
        self.key.clone()
    }

    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        let sig = key_sign(KEY.to_string(), data.to_vec())?;
        unhex(&sig).and_then(|b| <[u8; 64]>::try_from(b.as_slice()).ok()).ok_or_else(|| "sign: not 64 bytes".to_string())
    }

    fn nonce(&mut self) -> String {
        format!("{:016x}{:016x}", random_u64(), random_u64())
    }

    fn knows(&self, key: &str) -> bool {
        key == self.key || self.rules.values().any(|ks| ks.contains(key))
    }

    fn offer(&self, key: &str) -> Vec<String> {
        let mut out: BTreeSet<String> = self.rules.iter().filter(|(_, ks)| key == self.key || ks.contains(key)).map(|(sm, _)| sm.clone()).collect();
        if key == self.key && self.everything {
            out.extend(self.index.keys().cloned());
        }
        out.into_iter().collect()
    }

    fn take_up(&mut self, key: &str, scope: &str) -> bool {
        // my own node, syncing everything: its machines are mine to sync too
        if key == self.key && self.everything && is_id(scope) {
            self.index.entry(scope.to_string()).or_default();
            return true;
        }
        false
    }

    fn ids(&self, scope: &str, prefix: &str) -> Vec<String> {
        match self.index.get(scope) {
            Some(ids) => ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).cloned().collect(),
            None => Vec::new(),
        }
    }

    fn scopes_of(&self, text: &[u8]) -> Vec<String> {
        machine_of_text(text).into_iter().collect()
    }

    fn get(&mut self, ids: &[String]) -> Vec<(String, Vec<u8>)> {
        match events(&self.node, ids) {
            Ok(f) => f,
            Err(e) => {
                log(format!("ntwk-syncer: {}", e));
                Vec::new()
            }
        }
    }

    fn admit(&mut self, file: &[u8]) -> Result<String, String> {
        let event = Value::Record {
            type_name: "signed-event".to_string(),
            fields: vec![("sig".to_string(), bytes(&file[..64])), ("text".to_string(), bytes(&file[64..]))],
        };
        let admitted = node(&self.node, "admit", vec![event])?;
        match field(&admitted, "core").and_then(|c| field(c, "id")) {
            Some(Value::String(id)) => Ok(id.clone()),
            _ => Err("admit: no id".to_string()),
        }
    }
}

struct Peer {
    address: String,
    conn: Option<String>,
}

struct State {
    app: Node,
    sync: Sync,
    peers: Vec<Peer>,
}

static STATE: StateCell<State> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let n = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn bytes(b: &[u8]) -> Value {
    Value::List { elem_type: ValueType::U8, items: b.iter().map(|&x| Value::U8(x)).collect() }
}

fn as_bytes(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::List { items, .. } => items.iter().map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect(),
        _ => None,
    }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit_answer(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("ntwk-syncer: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn unit_ok() -> Value {
    unit_answer(Ok(()))
}

/// An event text's state machine: its `sm` line, or, for a genesis, its own id
fn machine_of_text(text: &[u8]) -> Option<String> {
    let mut rest = text;
    loop {
        let end = rest.iter().position(|&b| b == b'\n')?;
        let line = core::str::from_utf8(&rest[..end]).ok()?;
        rest = &rest[end + 1..];
        if let Some(sm) = line.strip_prefix("sm ") {
            return is_id(sm).then(|| sm.to_string());
        }
        if line.starts_with("body ") {
            return Some(hex(&Sha256::digest(text)));
        }
    }
}

fn node(node_id: &str, f: &str, args: Vec<Value>) -> Result<Value, String> {
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(node_id.to_string(), format!("ntwk:core/ntwk-node.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(format!("node.{}: {:?}", f, e)),
        other => Err(format!("node.{}: {:?}", f, other)),
    }
}

/// The event files (signature, then text) of the ids the node holds
fn events(node_id: &str, ids: &[String]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for batch in ids.chunks(64) {
        let list = Value::List { elem_type: ValueType::String, items: batch.iter().map(|i| s(i)).collect() };
        let Value::List { items, .. } = node(node_id, "get", vec![list])? else { return Err("get: not a list".to_string()) };
        for (id, item) in batch.iter().zip(items.iter()) {
            if let Value::Option { value: Some(ev), .. } = item {
                if let (Some(sig), Some(text)) = (field(ev, "sig").and_then(as_bytes), field(ev, "text").and_then(as_bytes)) {
                    let mut file = sig;
                    file.extend_from_slice(&text);
                    out.push((id.clone(), file));
                }
            }
        }
    }
    Ok(out)
}

// ── the protocol's bytes, on TCP ────────────────────────────────────────────

/// Send what the protocol said to send, and close what it said to close
fn act(out: Out) {
    for (conn, data) in out.send {
        if let Err(e) = tcp_send(conn.clone(), data) {
            log(format!("ntwk-syncer: send on {}: {}", conn, e));
        }
    }
    for (conn, why) in out.close {
        log(format!("ntwk-syncer: dropping {}: {}", conn, why));
        let _ = tcp_close(conn.clone());
        forget(&conn);
    }
}

fn forget(conn: &str) {
    STATE.with_mut(|st| {
        for p in st.peers.iter_mut() {
            if p.conn.as_deref() == Some(conn) {
                p.conn = None;
            }
        }
    });
}

/// Run a protocol call with the app beside it
fn with_sync(f: impl FnOnce(&mut Sync, &mut Node) -> Out) {
    let out = STATE.with_mut(|st| {
        let State { app, sync, .. } = st;
        f(sync, app)
    });
    act(out);
}

/// Connect to every peer it isn't connected to
fn connect_all() {
    let todo: Vec<String> = STATE.with(|st| st.peers.iter().filter(|p| p.conn.is_none()).map(|p| p.address.clone()).collect());
    for address in todo {
        if let Ok(conn) = tcp_connect(address.clone()) {
            STATE.with_mut(|st| {
                if let Some(p) = st.peers.iter_mut().find(|p| p.address == address) {
                    p.conn = Some(conn.clone());
                }
            });
            with_sync(|sync, app| sync.open(app, &conn, true));
            if let Err(e) = tcp_set_active(conn.clone(), "active".to_string()) {
                log(format!("ntwk-syncer: {}: {}", address, e));
                with_sync(|sync, _| {
                    sync.closed(&conn);
                    Out::default()
                });
                forget(&conn);
            }
        }
        // not up: the next tick tries again
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.setup")]
fn setup(node_id: String, listen: String) -> Value {
    let r = (|| {
        let key = match key_public(KEY.to_string()) {
            Ok(k) => k,
            // another node sharing the key folder may make it first
            Err(_) => key_new(KEY.to_string()).or_else(|_| key_public(KEY.to_string()))?,
        };
        STATE.set(State {
            app: Node { node: node_id.clone(), key: key.clone(), index: BTreeMap::new(), rules: BTreeMap::new(), everything: false },
            sync: Sync::new(),
            peers: Vec::new(),
        });
        register()?;
        // every event, from the first: the index
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node(&node_id, "watch", vec![s(&self_id()), every, since])?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("ntwk-syncer: {} on {}", &key[..8], listen));
        Ok(Value::String(key))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:sync/syncer.sync")]
fn sync(sm: String, keys: Vec<String>) -> Value {
    if !is_id(&sm) || !keys.iter().all(|k| is_id(k)) {
        return unit_answer(Err("sync: wants a 64-hex machine and 64-hex keys".to_string()));
    }
    with_sync(|sync, app| {
        app.rules.entry(sm.clone()).or_default().extend(keys);
        app.index.entry(sm).or_default();
        sync.refresh(app)
    });
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.everything")]
fn everything(on: bool) -> Value {
    with_sync(|sync, app| {
        app.everything = on;
        sync.refresh(app)
    });
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.add-peer")]
fn add_peer(address: String) -> Value {
    let new = STATE.with_mut(|st| {
        if st.peers.iter().any(|p| p.address == address) {
            return false;
        }
        st.peers.push(Peer { address, conn: None });
        true
    });
    if new {
        connect_all();
    }
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.tick")]
fn tick() -> Value {
    connect_all();
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.status")]
fn status() -> Value {
    let text = STATE.with(|st| {
        let mut out = format!("key {}\n", st.app.key);
        out.push_str(&format!("everything with my own nodes: {}\n", if st.app.everything { "yes" } else { "no" }));
        for (sm, ids) in &st.app.index {
            let with = match st.app.rules.get(sm) {
                Some(ks) if !ks.is_empty() => format!(", also with {}", ks.iter().map(|k| &k[..8]).collect::<Vec<_>>().join(" ")),
                _ => String::new(),
            };
            out.push_str(&format!("machine {} {} events{}\n", &sm[..16], ids.len(), with));
        }
        let peers = st.sync.peers();
        let describe = |conn: &str| match peers.iter().find(|p| p.conn == conn) {
            Some(p) => match &p.key {
                Some(k) => format!("{} syncing {} machines", &k[..8], p.scopes.len()),
                None => "connecting".to_string(),
            },
            None => "not connected".to_string(),
        };
        for p in &st.peers {
            out.push_str(&format!("peer {} {}\n", p.address, p.conn.as_deref().map(|c| describe(c)).unwrap_or_else(|| "not connected".to_string())));
        }
        for p in peers.iter().filter(|p| !p.initiator) {
            out.push_str(&format!("incoming {}\n", describe(&p.conn)));
        }
        out
    });
    answer(Ok(Value::String(text)), ValueType::String)
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    let r = tcp_activate(conn.clone());
    if r.is_ok() {
        with_sync(|sync, app| sync.open(app, &conn, false));
    }
    unit_answer(r.and_then(|_| tcp_set_active(conn, "active".to_string())))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    let _ = tcp_close(conn);
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    with_sync(|sync, app| sync.receive(app, &conn, &data));
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    with_sync(|sync, _| {
        sync.closed(&conn);
        Out::default()
    });
    forget(&conn);
    unit_ok()
}

/// The node stored events: index them, and hand them to the protocol to push
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    let text = String::from_utf8_lossy(&message);
    // `<pos> <id> <sm|-> <author> <parents>`
    let stored: Vec<(String, Vec<String>)> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            let (id, sm) = (*f.get(1)?, *f.get(2)?);
            is_id(id).then(|| (id.to_string(), vec![if sm == "-" { id.to_string() } else { sm.to_string() }]))
        })
        .collect();
    with_sync(|sync, app| {
        let fresh: Vec<(String, Vec<String>)> = stored.into_iter().filter(|(id, sms)| app.index.entry(sms[0].clone()).or_default().insert(id.clone())).collect();
        if fresh.is_empty() {
            Out::default()
        } else {
            sync.stored(app, &fresh)
        }
    });
    unit_ok()
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    answer(Ok(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }), ValueType::Option(Box::new(ValueType::List(Box::new(ValueType::U8)))))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let refuse = Value::Record {
        type_name: "channel-accept".to_string(),
        fields: vec![
            ("accepted".to_string(), Value::Bool(false)),
            ("message".to_string(), Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }),
        ],
    };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Vec<u8>) -> Value {
    unit_ok()
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit_ok()
}
