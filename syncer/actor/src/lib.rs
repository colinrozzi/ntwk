//! ntwk's default syncer (docs/CORE.md 5): keeps a node's events in step with its peers' nodes.
//!
//! To its node it is one more client: it watches it (every event, from the first) to keep its own
//! index of ids, and admits what peers send it. It knows nothing of any state machine.
//!
//! With each peer, over TCP:
//!
//! 1. **hello**: each side says its key and a fresh nonce, then signs the other's nonce, so each
//!    knows the other holds the key it claims. A peer is synced with if its key is this syncer's
//!    own (another of my nodes: they share a key folder) or one it was told to trust.
//! 2. **reconcile**: the side that connected sends the sum and count of every id it holds. The
//!    other compares with its own: equal, and that range is done; different, and it splits the
//!    range by the next hex digit (16 ways) and sends each part's sum and count, or, once its part
//!    holds 32 ids or fewer, the ids themselves. Each side answers a list of ids with the events
//!    the other lacks, and asks for the ones it lacks.
//! 3. **push**: from then on, each event its node stores is sent to every peer at once (not back
//!    to the one it came from).
//!
//! Frames: `<len>\n<payload>`, the payload a word and its arguments:
//!
//! ```text
//! hello <key> <nonce>
//! auth <signature hex>          over "ntwk-sync 1 <the other side's nonce>"
//! range <prefix|-> <sum> <count>
//! have <prefix|-> <id>...
//! want <id>...
//! event <64-byte signature><text>
//! ```
//!
//! Not yet: choosing per state machine what to sync and with whom; encryption (anyone on the path
//! can read what's synced); binding the handshake to the connection (a peer that relays both
//! sides' hellos could pass as either).

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ed25519_dalek::{Signature, VerifyingKey};
use packr_guest::{export, import, pack_types, Value, ValueType};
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
/// A range with this many ids or fewer is answered with the ids themselves
const LIST_AT: usize = 32;
/// The largest frame read: an event's text is at most 1 MiB
const MAX_FRAME: usize = 2 << 20;

// ── state ───────────────────────────────────────────────────────────────────

struct Conn {
    buf: Vec<u8>,
    /// the nonce this side sent
    nonce: String,
    /// the other side's key, once it said hello
    key: Option<String>,
    /// the other side proved its key, and it may sync
    verified: bool,
    /// this side connected (and so starts the reconcile)
    initiator: bool,
}

struct Peer {
    address: String,
    conn: Option<String>,
}

struct Syncer {
    node: String,
    key: String,
    ids: BTreeSet<String>,
    trusted: BTreeSet<String>,
    peers: Vec<Peer>,
    conns: BTreeMap<String, Conn>,
    /// events a peer sent, by the connection they came on: not pushed back to it
    came_from: BTreeMap<String, String>,
}

static SYNCER: StateCell<Syncer> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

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

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && is_hex(s)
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

// ── the node ────────────────────────────────────────────────────────────────

fn node(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let id = SYNCER.with(|s| s.node.clone());
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(id, format!("ntwk:core/ntwk-node.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(format!("node.{}: {:?}", f, e)),
        other => Err(format!("node.{}: {:?}", f, other)),
    }
}

/// The event files (signature, then text) of the ids the node holds
fn events(ids: &[String]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for batch in ids.chunks(64) {
        let list = Value::List { elem_type: ValueType::String, items: batch.iter().map(|i| s(i)).collect() };
        let Value::List { items, .. } = node("get", vec![list])? else { return Err("get: not a list".to_string()) };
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

// ── the index ───────────────────────────────────────────────────────────────

/// The ids under a prefix ("" for all)
fn under(ids: &BTreeSet<String>, prefix: &str) -> Vec<String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).cloned().collect()
}

/// The sum mod 2^256 of the ids under a prefix, as hex, and how many there are
fn fingerprint(ids: &BTreeSet<String>, prefix: &str) -> (String, usize) {
    let mut sum = [0u64; 4];
    let mut count = 0;
    for id in ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)) {
        count += 1;
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = u64::from_str_radix(&id[limb * 16..limb * 16 + 16], 16).unwrap_or(0);
            let t = sum[limb] as u128 + part as u128 + carry;
            sum[limb] = t as u64;
            carry = t >> 64;
        }
    }
    (sum.iter().map(|l| format!("{:016x}", l)).collect(), count)
}

fn wire_prefix(p: &str) -> &str {
    if p.is_empty() {
        "-"
    } else {
        p
    }
}

// ── frames ──────────────────────────────────────────────────────────────────

fn send(conn: &str, payload: &[u8]) {
    let mut frame = format!("{}\n", payload.len()).into_bytes();
    frame.extend_from_slice(payload);
    if let Err(e) = tcp_send(conn.to_string(), frame) {
        log(format!("ntwk-syncer: send on {}: {}", conn, e));
    }
}

fn send_events(conn: &str, files: &[(String, Vec<u8>)]) {
    for (_, file) in files {
        let mut payload = b"event ".to_vec();
        payload.extend_from_slice(file);
        send(conn, &payload);
    }
}

/// The whole frames buffered on a connection, taken off its buffer
fn frames(conn: &str) -> Result<Vec<Vec<u8>>, String> {
    SYNCER.with_mut(|sy| {
        let Some(c) = sy.conns.get_mut(conn) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        loop {
            let Some(nl) = c.buf.iter().take(12).position(|&b| b == b'\n') else {
                if c.buf.len() >= 12 {
                    return Err("a frame without a length".to_string());
                }
                return Ok(out);
            };
            let len: usize = core::str::from_utf8(&c.buf[..nl]).ok().and_then(|n| n.parse().ok()).ok_or("a bad frame length")?;
            if len > MAX_FRAME {
                return Err(format!("a frame of {} bytes", len));
            }
            if c.buf.len() < nl + 1 + len {
                return Ok(out);
            }
            out.push(c.buf[nl + 1..nl + 1 + len].to_vec());
            c.buf.drain(..nl + 1 + len);
        }
    })
}

// ── a peer ──────────────────────────────────────────────────────────────────

fn open(conn: &str, initiator: bool) {
    let nonce = format!("{:016x}{:016x}", random_u64(), random_u64());
    let key = SYNCER.with_mut(|sy| {
        sy.conns.insert(conn.to_string(), Conn { buf: Vec::new(), nonce: nonce.clone(), key: None, verified: false, initiator });
        sy.key.clone()
    });
    send(conn, format!("hello {} {}", key, nonce).as_bytes());
}

fn drop_conn(conn: &str) {
    SYNCER.with_mut(|sy| {
        sy.conns.remove(conn);
        for p in sy.peers.iter_mut() {
            if p.conn.as_deref() == Some(conn) {
                p.conn = None;
            }
        }
        sy.came_from.retain(|_, c| c != conn);
    });
}

fn hang_up(conn: &str, why: &str) {
    log(format!("ntwk-syncer: dropping {}: {}", conn, why));
    let _ = tcp_close(conn.to_string());
    drop_conn(conn);
}

fn handle(conn: &str, frame: &[u8]) -> Result<(), String> {
    let word_end = frame.iter().position(|&b| b == b' ').unwrap_or(frame.len());
    let word = core::str::from_utf8(&frame[..word_end]).map_err(|_| "a frame that isn't text")?;
    let rest = if word_end < frame.len() { &frame[word_end + 1..] } else { &[][..] };
    let verified = SYNCER.with(|sy| sy.conns.get(conn).map_or(false, |c| c.verified));

    match word {
        "hello" => {
            let text = core::str::from_utf8(rest).map_err(|_| "hello: not text")?;
            let (key, nonce) = text.split_once(' ').ok_or("hello: wants a key and a nonce")?;
            if !is_id(key) || nonce.is_empty() || nonce.len() > 64 || !is_hex(nonce) {
                return Err("hello: a bad key or nonce".to_string());
            }
            SYNCER.with_mut(|sy| {
                if let Some(c) = sy.conns.get_mut(conn) {
                    c.key = Some(key.to_string());
                }
            });
            let sig = key_sign(KEY.to_string(), format!("ntwk-sync 1 {}", nonce).into_bytes())?;
            send(conn, format!("auth {}", sig).as_bytes());
            Ok(())
        }
        "auth" => {
            let sig = core::str::from_utf8(rest).ok().and_then(unhex).filter(|b| b.len() == 64).ok_or("auth: not a signature")?;
            let (key, nonce, initiator) = SYNCER.with(|sy| {
                let c = sy.conns.get(conn);
                (c.and_then(|c| c.key.clone()), c.map(|c| c.nonce.clone()).unwrap_or_default(), c.map_or(false, |c| c.initiator))
            });
            let key = key.ok_or("auth before hello")?;
            let ok = unhex(&key)
                .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok())
                .and_then(|k| VerifyingKey::from_bytes(&k).ok())
                .map_or(false, |k| {
                    k.verify_strict(format!("ntwk-sync 1 {}", nonce).as_bytes(), &Signature::from_bytes(&<[u8; 64]>::try_from(sig.as_slice()).unwrap()))
                        .is_ok()
                });
            if !ok {
                return Err("auth: a signature that doesn't verify".to_string());
            }
            let trusted = SYNCER.with(|sy| key == sy.key || sy.trusted.contains(&key));
            if !trusted {
                return Err(format!("{}: not a key this node syncs with", &key[..8]));
            }
            SYNCER.with_mut(|sy| {
                if let Some(c) = sy.conns.get_mut(conn) {
                    c.verified = true;
                }
            });
            log(format!("ntwk-syncer: syncing with {} ({})", &key[..8], conn));
            if initiator {
                let (sum, count) = SYNCER.with(|sy| fingerprint(&sy.ids, ""));
                send(conn, format!("range - {} {}", sum, count).as_bytes());
            }
            Ok(())
        }
        _ if !verified => Err(format!("{} before the handshake", word)),
        "range" => {
            let text = core::str::from_utf8(rest).map_err(|_| "range: not text")?;
            let f: Vec<&str> = text.split(' ').collect();
            let [prefix, sum, count] = f.as_slice() else { return Err("range: wants a prefix, a sum and a count".to_string()) };
            let prefix = if *prefix == "-" { "" } else { prefix };
            if prefix.len() > 64 || !is_hex(prefix) {
                return Err("range: a bad prefix".to_string());
            }
            let (mine, mine_count) = SYNCER.with(|sy| fingerprint(&sy.ids, prefix));
            if mine == *sum && mine_count.to_string() == *count {
                return Ok(());
            }
            if mine_count <= LIST_AT || prefix.len() == 64 {
                let ids = SYNCER.with(|sy| under(&sy.ids, prefix));
                send(conn, format!("have {} {}", wire_prefix(prefix), ids.join(" ")).trim_end().as_bytes());
            } else {
                for d in "0123456789abcdef".chars() {
                    let sub = format!("{}{}", prefix, d);
                    let (sum, count) = SYNCER.with(|sy| fingerprint(&sy.ids, &sub));
                    send(conn, format!("range {} {} {}", sub, sum, count).as_bytes());
                }
            }
            Ok(())
        }
        "have" => {
            let text = core::str::from_utf8(rest).map_err(|_| "have: not text")?;
            let mut f = text.split(' ');
            let prefix = f.next().unwrap_or("-");
            let prefix = if prefix == "-" { "" } else { prefix };
            let theirs: BTreeSet<String> = f.filter(|i| is_id(i) && i.starts_with(prefix)).map(|i| i.to_string()).collect();
            let mine: BTreeSet<String> = SYNCER.with(|sy| under(&sy.ids, prefix).into_iter().collect());
            let they_lack: Vec<String> = mine.difference(&theirs).cloned().collect();
            let i_lack: Vec<String> = theirs.difference(&mine).cloned().collect();
            send_events(conn, &events(&they_lack)?);
            if !i_lack.is_empty() {
                send(conn, format!("want {}", i_lack.join(" ")).as_bytes());
            }
            Ok(())
        }
        "want" => {
            let text = core::str::from_utf8(rest).map_err(|_| "want: not text")?;
            let ids: Vec<String> = text.split(' ').filter(|i| is_id(i)).take(1024).map(|i| i.to_string()).collect();
            send_events(conn, &events(&ids)?);
            Ok(())
        }
        "event" => {
            if rest.len() < 64 {
                return Err("event: too short".to_string());
            }
            let event = Value::Record {
                type_name: "signed-event".to_string(),
                fields: vec![("sig".to_string(), bytes(&rest[..64])), ("text".to_string(), bytes(&rest[64..]))],
            };
            match node("admit", vec![event]) {
                Ok(admitted) => {
                    if let Some(Value::String(id)) = field(&admitted, "core").and_then(|c| field(c, "id")) {
                        SYNCER.with_mut(|sy| sy.came_from.insert(id.clone(), conn.to_string()));
                    }
                }
                // a peer may send what this node won't keep: that's the node's call, not a reason to hang up
                Err(e) => log(format!("ntwk-syncer: the node refused an event from {}: {}", conn, e)),
            }
            Ok(())
        }
        other => Err(format!("{}: not a frame this syncer knows", other)),
    }
}

/// Connect to every peer it isn't connected to
fn connect_all() {
    let todo: Vec<String> = SYNCER.with(|sy| sy.peers.iter().filter(|p| p.conn.is_none()).map(|p| p.address.clone()).collect());
    for address in todo {
        match tcp_connect(address.clone()) {
            Ok(conn) => {
                SYNCER.with_mut(|sy| {
                    if let Some(p) = sy.peers.iter_mut().find(|p| p.address == address) {
                        p.conn = Some(conn.clone());
                    }
                });
                open(&conn, true);
                if let Err(e) = tcp_set_active(conn.clone(), "active".to_string()) {
                    hang_up(&conn, &e);
                }
            }
            // not up: the next tick tries again
            Err(_) => {}
        }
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
        SYNCER.set(Syncer {
            node: node_id,
            key: key.clone(),
            ids: BTreeSet::new(),
            trusted: BTreeSet::new(),
            peers: Vec::new(),
            conns: BTreeMap::new(),
            came_from: BTreeMap::new(),
        });
        register()?;
        // every event, from the first: the index
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node("watch", vec![s(&self_id()), every, since])?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("ntwk-syncer: {} on {}", &key[..8], listen));
        Ok(Value::String(key))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:sync/syncer.add-peer")]
fn add_peer(address: String) -> Value {
    let new = SYNCER.with_mut(|sy| {
        if sy.peers.iter().any(|p| p.address == address) {
            return false;
        }
        sy.peers.push(Peer { address, conn: None });
        true
    });
    if new {
        connect_all();
    }
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.trust")]
fn trust(key: String) -> Value {
    if !is_id(&key) {
        return unit_answer(Err("trust: wants a 64-hex key".to_string()));
    }
    SYNCER.with_mut(|sy| sy.trusted.insert(key));
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.tick")]
fn tick() -> Value {
    connect_all();
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.status")]
fn status() -> Value {
    let text = SYNCER.with(|sy| {
        let mut out = format!("key {}\nevents {}\n", sy.key, sy.ids.len());
        for p in &sy.peers {
            let state = match p.conn.as_ref().and_then(|c| sy.conns.get(c)) {
                Some(c) if c.verified => format!("syncing with {}", c.key.as_deref().map(|k| &k[..8]).unwrap_or("?")),
                Some(_) => "connecting".to_string(),
                None => "not connected".to_string(),
            };
            out.push_str(&format!("peer {} {}\n", p.address, state));
        }
        let incoming = sy.conns.iter().filter(|(id, c)| !c.initiator && !sy.peers.iter().any(|p| p.conn.as_ref() == Some(id))).count();
        out.push_str(&format!("incoming {}\n", incoming));
        out
    });
    answer(Ok(Value::String(text)), ValueType::String)
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    unit_answer((|| {
        tcp_activate(conn.clone())?;
        open(&conn, false);
        tcp_set_active(conn.clone(), "active".to_string())
    })())
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    let _ = tcp_close(conn);
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    let known = SYNCER.with_mut(|sy| match sy.conns.get_mut(&conn) {
        Some(c) => {
            c.buf.extend_from_slice(&data);
            true
        }
        None => false,
    });
    if !known {
        return unit_ok();
    }
    match frames(&conn) {
        Ok(list) => {
            for f in list {
                if let Err(e) = handle(&conn, &f) {
                    hang_up(&conn, &e);
                    break;
                }
            }
        }
        Err(e) => hang_up(&conn, &e),
    }
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    drop_conn(&conn);
    unit_ok()
}

/// The node stored events: index them, and push them to every peer but the one each came from
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    let text = String::from_utf8_lossy(&message);
    let ids: Vec<String> = text.lines().skip(1).filter_map(|l| l.split(' ').nth(1)).filter(|i| is_id(i)).map(|i| i.to_string()).collect();
    let fresh: Vec<String> = SYNCER.with_mut(|sy| ids.into_iter().filter(|i| sy.ids.insert(i.clone())).collect());
    let targets: Vec<String> = SYNCER.with(|sy| sy.conns.iter().filter(|(_, c)| c.verified).map(|(id, _)| id.clone()).collect());
    if fresh.is_empty() || targets.is_empty() {
        return unit_ok();
    }
    let files = match events(&fresh) {
        Ok(f) => f,
        Err(e) => return unit_answer(Err(e)),
    };
    for conn in targets {
        let to_send: Vec<(String, Vec<u8>)> =
            SYNCER.with(|sy| files.iter().filter(|(id, _)| sy.came_from.get(id) != Some(&conn)).cloned().collect());
        send_events(&conn, &to_send);
    }
    SYNCER.with_mut(|sy| {
        for id in &fresh {
            sy.came_from.remove(id);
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
