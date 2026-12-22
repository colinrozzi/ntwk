//! ntwk's default syncer (docs/CORE.md 5): keeps a node's state machines in step with its peers'.
//!
//! To its node it is one more client: it watches it (every event, from the first) to keep its own
//! index, one set of ids per state machine, and admits what peers send it. It reads an event only
//! to learn its state machine.
//!
//! **What it syncs, and with whom**, is set by whoever owns each state machine:
//!
//! - `sync(sm, keys)`: sync this machine with nodes holding these keys, and with my own nodes (the
//!   ones holding this syncer's key: every node of mine shares a key folder).
//! - `everything(true)`: sync every machine with my own nodes, and take up any machine they have.
//!   Between my own nodes, that's the rule.
//!
//! With each peer, over TCP:
//!
//! 1. **hello**: each side says its key and a fresh nonce, then signs the other's nonce, so each
//!    knows the other holds the key it claims. A peer whose key no rule names is dropped.
//! 2. **subscribe**: each side names the machines it syncs and may serve to the other's key. A
//!    machine both sides named is active on the connection; nothing else is offered, fetched or
//!    accepted on it.
//! 3. **reconcile**, per active machine, started by the side that connected: the sum and count of
//!    the machine's ids under a hex prefix. Equal, and that range is done; different, and it splits
//!    by the next hex digit (16 ways), or, once a part holds 32 ids or fewer, sends the ids
//!    themselves. Each side answers a list with the events the other lacks, and asks for the ones
//!    it lacks.
//! 4. **push**: from then on, each event its node stores goes at once to every peer its machine is
//!    active with (not back to the one it came from).
//!
//! Frames: `<len>\n<payload>`, the payload a word and its arguments:
//!
//! ```text
//! hello <key> <nonce>
//! auth <signature hex>               over "ntwk-sync 1 <the other side's nonce>"
//! subscribe <sm>...
//! range <sm> <prefix|-> <sum> <count>
//! have <sm> <prefix|-> <id>...
//! want <id>...
//! event <64-byte signature><text>
//! ```
//!
//! Not yet: unsubscribing a live connection; encryption (anyone on the path can read what's
//! synced); binding the handshake to the connection (a peer that relays both sides' hellos could
//! pass as either).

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
    /// the other side proved its key, and some rule names it
    verified: bool,
    /// this side connected (and so starts each machine's reconcile)
    initiator: bool,
    /// machines this side subscribed to on it
    ours: BTreeSet<String>,
    /// machines the other side subscribed to
    theirs: BTreeSet<String>,
    /// machines whose reconcile this side started
    started: BTreeSet<String>,
}

impl Conn {
    fn active(&self, sm: &str) -> bool {
        self.ours.contains(sm) && self.theirs.contains(sm)
    }
}

struct Peer {
    address: String,
    conn: Option<String>,
}

/// Who a machine syncs with besides my own nodes
struct Rule {
    keys: BTreeSet<String>,
}

struct Syncer {
    node: String,
    key: String,
    /// every machine's ids, as the node stored them
    index: BTreeMap<String, BTreeSet<String>>,
    /// each id's machine
    machine_of: BTreeMap<String, String>,
    rules: BTreeMap<String, Rule>,
    everything: bool,
    peers: Vec<Peer>,
    conns: BTreeMap<String, Conn>,
    /// events a peer sent, by the connection they came on: not pushed back to it
    came_from: BTreeMap<String, String>,
}

impl Syncer {
    /// May a node holding `key` sync `sm` with this one?
    fn allows(&self, key: &str, sm: &str) -> bool {
        if key == self.key {
            return self.everything || self.rules.contains_key(sm);
        }
        self.rules.get(sm).map_or(false, |r| r.keys.contains(key))
    }

    /// Does any rule name this key?
    fn knows(&self, key: &str) -> bool {
        key == self.key || self.rules.values().any(|r| r.keys.contains(key))
    }

    /// The machines this side would sync with a node holding `key`
    fn offer(&self, key: &str) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = self.rules.keys().filter(|sm| self.allows(key, sm)).cloned().collect();
        if key == self.key && self.everything {
            out.extend(self.index.keys().cloned());
        }
        out
    }
}

static SYNCER: StateCell<Syncer> = StateCell::new();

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

/// An event text's state machine: its `sm` line, or, for a genesis, its own id. Only the core's
/// head is read, up to `body`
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

fn no_ids() -> BTreeSet<String> {
    BTreeSet::new()
}

/// A machine's ids under a prefix ("" for all)
fn under(sy: &Syncer, sm: &str, prefix: &str) -> Vec<String> {
    let empty = no_ids();
    let ids = sy.index.get(sm).unwrap_or(&empty);
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).cloned().collect()
}

/// The sum mod 2^256 of a machine's ids under a prefix, as hex, and how many there are
fn fingerprint(sy: &Syncer, sm: &str, prefix: &str) -> (String, usize) {
    let mut sum = [0u64; 4];
    let mut count = 0;
    for id in under(sy, sm, prefix) {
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

// ── machines on a connection ────────────────────────────────────────────────

/// Subscribe a verified connection to every machine this side would sync with its key and hasn't
/// yet; then, as the side that connected, start the reconcile of each machine newly active
fn refresh(conn: &str) {
    let new: Vec<String> = SYNCER.with_mut(|sy| {
        let Some(key) = sy.conns.get(conn).filter(|c| c.verified).and_then(|c| c.key.clone()) else { return Vec::new() };
        let offer = sy.offer(&key);
        let c = sy.conns.get_mut(conn).unwrap();
        let new: Vec<String> = offer.into_iter().filter(|sm| !c.ours.contains(sm)).collect();
        c.ours.extend(new.iter().cloned());
        new
    });
    for batch in new.chunks(64) {
        send(conn, format!("subscribe {}", batch.join(" ")).as_bytes());
    }
    start_reconciles(conn);
}

fn start_reconciles(conn: &str) {
    let ready: Vec<(String, String, usize)> = SYNCER.with_mut(|sy| {
        let Some(c) = sy.conns.get(conn) else { return Vec::new() };
        if !c.initiator {
            return Vec::new();
        }
        let todo: Vec<String> = c.ours.iter().filter(|sm| c.theirs.contains(*sm) && !c.started.contains(*sm)).cloned().collect();
        let out = todo.iter().map(|sm| {
            let (sum, count) = fingerprint(sy, sm, "");
            (sm.clone(), sum, count)
        });
        let out: Vec<_> = out.collect();
        sy.conns.get_mut(conn).unwrap().started.extend(todo);
        out
    });
    for (sm, sum, count) in ready {
        send(conn, format!("range {} - {} {}", sm, sum, count).as_bytes());
    }
}

/// Every connection: subscribe it to what it should now sync
fn refresh_all() {
    let conns: Vec<String> = SYNCER.with(|sy| sy.conns.keys().cloned().collect());
    for c in conns {
        refresh(&c);
    }
}

// ── a peer ──────────────────────────────────────────────────────────────────

fn open(conn: &str, initiator: bool) {
    let nonce = format!("{:016x}{:016x}", random_u64(), random_u64());
    let key = SYNCER.with_mut(|sy| {
        sy.conns.insert(
            conn.to_string(),
            Conn {
                buf: Vec::new(),
                nonce: nonce.clone(),
                key: None,
                verified: false,
                initiator,
                ours: BTreeSet::new(),
                theirs: BTreeSet::new(),
                started: BTreeSet::new(),
            },
        );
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

fn text_of(rest: &[u8], what: &str) -> Result<String, String> {
    String::from_utf8(rest.to_vec()).map_err(|_| format!("{}: not text", what))
}

fn handle(conn: &str, frame: &[u8]) -> Result<(), String> {
    let word_end = frame.iter().position(|&b| b == b' ').unwrap_or(frame.len());
    let word = core::str::from_utf8(&frame[..word_end]).map_err(|_| "a frame that isn't text")?;
    let rest = if word_end < frame.len() { &frame[word_end + 1..] } else { &[][..] };
    let verified = SYNCER.with(|sy| sy.conns.get(conn).map_or(false, |c| c.verified));

    match word {
        "hello" => {
            let text = text_of(rest, "hello")?;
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
            let (key, nonce) = SYNCER.with(|sy| {
                let c = sy.conns.get(conn);
                (c.and_then(|c| c.key.clone()), c.map(|c| c.nonce.clone()).unwrap_or_default())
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
            if !SYNCER.with(|sy| sy.knows(&key)) {
                return Err(format!("{}: no machine syncs with this key", &key[..8]));
            }
            SYNCER.with_mut(|sy| {
                if let Some(c) = sy.conns.get_mut(conn) {
                    c.verified = true;
                }
            });
            log(format!("ntwk-syncer: connected to {} ({})", &key[..8], conn));
            refresh(conn);
            Ok(())
        }
        _ if !verified => Err(format!("{} before the handshake", word)),
        "subscribe" => {
            let text = text_of(rest, "subscribe")?;
            let sms: Vec<String> = text.split(' ').filter(|sm| is_id(sm)).take(4096).map(|sm| sm.to_string()).collect();
            let take_up = SYNCER.with_mut(|sy| {
                let key = sy.conns.get(conn).and_then(|c| c.key.clone()).unwrap_or_default();
                // my own node, syncing everything: its machines are mine to sync too
                let take_up = key == sy.key && sy.everything;
                if take_up {
                    for sm in &sms {
                        sy.index.entry(sm.clone()).or_default();
                    }
                }
                if let Some(c) = sy.conns.get_mut(conn) {
                    c.theirs.extend(sms.iter().cloned());
                }
                take_up
            });
            if take_up {
                // a machine new to this side is now on offer to every node of mine
                refresh_all();
            } else {
                refresh(conn);
            }
            Ok(())
        }
        "range" => {
            let text = text_of(rest, "range")?;
            let f: Vec<&str> = text.split(' ').collect();
            let [sm, prefix, sum, count] = f.as_slice() else { return Err("range: wants a machine, a prefix, a sum and a count".to_string()) };
            let prefix = if *prefix == "-" { "" } else { prefix };
            if prefix.len() > 64 || !is_hex(prefix) {
                return Err("range: a bad prefix".to_string());
            }
            if !SYNCER.with(|sy| sy.conns.get(conn).map_or(false, |c| c.active(sm))) {
                return Err(format!("range: {} isn't synced here", &sm[..8.min(sm.len())]));
            }
            let (mine, mine_count) = SYNCER.with(|sy| fingerprint(sy, sm, prefix));
            if mine == *sum && mine_count.to_string() == *count {
                return Ok(());
            }
            if mine_count <= LIST_AT || prefix.len() == 64 {
                let ids = SYNCER.with(|sy| under(sy, sm, prefix));
                send(conn, format!("have {} {} {}", sm, wire_prefix(prefix), ids.join(" ")).trim_end().as_bytes());
            } else {
                for d in "0123456789abcdef".chars() {
                    let sub = format!("{}{}", prefix, d);
                    let (sum, count) = SYNCER.with(|sy| fingerprint(sy, sm, &sub));
                    send(conn, format!("range {} {} {} {}", sm, sub, sum, count).as_bytes());
                }
            }
            Ok(())
        }
        "have" => {
            let text = text_of(rest, "have")?;
            let mut f = text.split(' ');
            let sm = f.next().unwrap_or("").to_string();
            let prefix = f.next().unwrap_or("-");
            let prefix = if prefix == "-" { "" } else { prefix };
            if !SYNCER.with(|sy| sy.conns.get(conn).map_or(false, |c| c.active(&sm))) {
                return Err("have: a machine that isn't synced here".to_string());
            }
            let theirs: BTreeSet<String> = f.filter(|i| is_id(i) && i.starts_with(prefix)).map(|i| i.to_string()).collect();
            let mine: BTreeSet<String> = SYNCER.with(|sy| under(sy, &sm, prefix).into_iter().collect());
            let they_lack: Vec<String> = mine.difference(&theirs).cloned().collect();
            let i_lack: Vec<String> = theirs.difference(&mine).cloned().collect();
            send_events(conn, &events(&they_lack)?);
            if !i_lack.is_empty() {
                send(conn, format!("want {}", i_lack.join(" ")).as_bytes());
            }
            Ok(())
        }
        "want" => {
            let text = text_of(rest, "want")?;
            // only events of a machine synced on this connection
            let ids: Vec<String> = SYNCER.with(|sy| {
                let c = sy.conns.get(conn);
                text.split(' ')
                    .filter(|i| is_id(i))
                    .filter(|i| sy.machine_of.get(*i).map_or(false, |sm| c.map_or(false, |c| c.active(sm))))
                    .take(1024)
                    .map(|i| i.to_string())
                    .collect()
            });
            send_events(conn, &events(&ids)?);
            Ok(())
        }
        "event" => {
            if rest.len() < 64 {
                return Err("event: too short".to_string());
            }
            let Some(sm) = machine_of_text(&rest[64..]) else { return Err("event: no state machine in it".to_string()) };
            if !SYNCER.with(|sy| sy.conns.get(conn).map_or(false, |c| c.active(&sm))) {
                log(format!("ntwk-syncer: {} sent an event of {}, which isn't synced with it", conn, &sm[..8]));
                return Ok(());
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
        if let Ok(conn) = tcp_connect(address.clone()) {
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
            index: BTreeMap::new(),
            machine_of: BTreeMap::new(),
            rules: BTreeMap::new(),
            everything: false,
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

#[export(name = "ntwk:sync/syncer.sync")]
fn sync(sm: String, keys: Vec<String>) -> Value {
    if !is_id(&sm) || !keys.iter().all(|k| is_id(k)) {
        return unit_answer(Err("sync: wants a 64-hex machine and 64-hex keys".to_string()));
    }
    SYNCER.with_mut(|sy| {
        sy.rules.entry(sm.clone()).or_insert_with(|| Rule { keys: BTreeSet::new() }).keys.extend(keys);
        sy.index.entry(sm).or_default();
    });
    refresh_all();
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.everything")]
fn everything(on: bool) -> Value {
    SYNCER.with_mut(|sy| sy.everything = on);
    refresh_all();
    unit_ok()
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

#[export(name = "ntwk:sync/syncer.tick")]
fn tick() -> Value {
    connect_all();
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.status")]
fn status() -> Value {
    let text = SYNCER.with(|sy| {
        let mut out = format!("key {}\n", sy.key);
        out.push_str(&format!("everything with my own nodes: {}\n", if sy.everything { "yes" } else { "no" }));
        for (sm, ids) in &sy.index {
            let with = match sy.rules.get(sm) {
                Some(r) if !r.keys.is_empty() => format!(", also with {}", r.keys.iter().map(|k| &k[..8]).collect::<Vec<_>>().join(" ")),
                _ => String::new(),
            };
            out.push_str(&format!("machine {} {} events{}\n", &sm[..16], ids.len(), with));
        }
        for p in &sy.peers {
            let state = match p.conn.as_ref().and_then(|c| sy.conns.get(c)) {
                Some(c) if c.verified => {
                    let active = c.ours.iter().filter(|sm| c.theirs.contains(*sm)).count();
                    format!("{} syncing {} machines", c.key.as_deref().map(|k| &k[..8]).unwrap_or("?"), active)
                }
                Some(_) => "connecting".to_string(),
                None => "not connected".to_string(),
            };
            out.push_str(&format!("peer {} {}\n", p.address, state));
        }
        let incoming: Vec<String> = sy
            .conns
            .iter()
            .filter(|(id, c)| c.verified && !sy.peers.iter().any(|p| p.conn.as_ref() == Some(id)))
            .map(|(_, c)| format!("{} syncing {} machines", c.key.as_deref().map(|k| &k[..8]).unwrap_or("?"), c.ours.iter().filter(|sm| c.theirs.contains(*sm)).count()))
            .collect();
        for i in incoming {
            out.push_str(&format!("incoming {}\n", i));
        }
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

/// The node stored events: index them, and push each to every peer its machine is active with,
/// but the one it came from
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    let text = String::from_utf8_lossy(&message);
    // `<pos> <id> <sm|-> <author> <parents>`
    let stored: Vec<(String, String)> = text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            let (id, sm) = (*f.get(1)?, *f.get(2)?);
            is_id(id).then(|| (id.to_string(), if sm == "-" { id.to_string() } else { sm.to_string() }))
        })
        .collect();
    let (fresh, new_machine) = SYNCER.with_mut(|sy| {
        let mut new_machine = false;
        let mut fresh = Vec::new();
        for (id, sm) in stored {
            if !sy.index.contains_key(&sm) {
                new_machine = true;
            }
            if sy.index.entry(sm.clone()).or_default().insert(id.clone()) {
                sy.machine_of.insert(id.clone(), sm.clone());
                fresh.push((id, sm));
            }
        }
        (fresh, new_machine)
    });
    if new_machine {
        refresh_all();
    }
    let targets: Vec<(String, BTreeSet<String>)> = SYNCER.with(|sy| {
        sy.conns
            .iter()
            .filter(|(_, c)| c.verified)
            .map(|(id, c)| (id.clone(), c.ours.iter().filter(|sm| c.theirs.contains(*sm)).cloned().collect()))
            .collect()
    });
    if fresh.is_empty() || targets.iter().all(|(_, active)| active.is_empty()) {
        return unit_ok();
    }
    let ids: Vec<String> = fresh.iter().map(|(id, _)| id.clone()).collect();
    let files = match events(&ids) {
        Ok(f) => f,
        Err(e) => return unit_answer(Err(e)),
    };
    let machine: BTreeMap<String, String> = fresh.into_iter().collect();
    for (conn, active) in targets {
        let to_send: Vec<(String, Vec<u8>)> = SYNCER.with(|sy| {
            files
                .iter()
                .filter(|(id, _)| machine.get(id).map_or(false, |sm| active.contains(sm)) && sy.came_from.get(id) != Some(&conn))
                .cloned()
                .collect()
        });
        send_events(&conn, &to_send);
    }
    SYNCER.with_mut(|sy| {
        for id in machine.keys() {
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
