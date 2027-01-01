//! The connections of an actor that syncs, as a pack: see peers.pact. One actor drives them all, one call
//! at a time, so nothing here waits for a peer: it connects with Theater's `connect-async`, and a send is bounded.
//!
//! The protocol calls into the app (ntwk:sync/app) while it runs, and that may call here: nothing holds state
//! across a call to it.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "peers.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/tcp", name = "connect-async")]
fn tcp_connect_async(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "listen")]
fn tcp_listen(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "activate")]
fn tcp_activate(conn: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-write-timeout")]
fn tcp_set_write_timeout(ms: u64) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Value) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "ntwk:sync/protocol", name = "open")]
fn sync_open(conn: String, initiator: bool, expect: Vec<String>) -> Value;
#[import(module = "ntwk:sync/protocol", name = "allow")]
fn sync_allow(keys: Vec<String>) -> Value;
#[import(module = "ntwk:sync/protocol", name = "seal")]
fn sync_seal(conn: String, data: Value) -> Value;
#[import(module = "ntwk:sync/protocol", name = "closed")]
fn sync_closed(conn: String) -> bool;
#[import(module = "ntwk:sync/protocol", name = "receive")]
fn sync_receive(conn: String, data: Value) -> Value;
#[import(module = "ntwk:sync/protocol", name = "stored")]
fn sync_stored(events: Value) -> Value;
#[import(module = "ntwk:sync/protocol", name = "refresh")]
fn sync_refresh() -> Value;
#[import(module = "ntwk:sync/protocol", name = "peers")]
fn sync_peers() -> Value;

/// How long a send may take. The protocol sends a peer only what it says it takes, which the sockets
/// hold, so only one that doesn't say (from before that) and isn't reading gets here: while it does,
/// every other peer waits, so it's soon dropped. Well under the 30 s a caller of this actor waits
const SEND_MS: u64 = 10_000;

/// A peer, as a person lists one (peers.pact). A key is its 64 hex
#[derive(Clone, PartialEq)]
struct Line {
    address: Option<String>,
    key: Option<String>,
}

fn read(line: &str) -> Result<Line, String> {
    let bad = |why: &str| Err(format!("{:?}: {}", line, why));
    let (mut address, mut key) = (None, None);
    for (i, word) in line.split_whitespace().enumerate() {
        match word.strip_prefix("ed25519:") {
            Some(k) if key.is_none() && k.len() == 64 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => key = Some(k.to_string()),
            Some(_) => return bad("a key is `ed25519:` and 64 lowercase hex, and a peer has one"),
            None if i == 0 && word.rsplit_once(':').is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok()) => address = Some(word.to_string()),
            None if i == 0 => return bad("neither an address, `<host>:<port>`, nor a key, `ed25519:<64 hex>`"),
            None => return bad("after an address comes its node's key, `ed25519:<64 hex>`, or nothing"),
        }
    }
    if address.is_none() && key.is_none() {
        return bad("nothing there");
    }
    Ok(Line { address, key })
}

/// What peers this actor was told of
#[derive(Default)]
struct Told {
    /// one at a time, for good
    added: Vec<Line>,
    /// what the folder had last, as it was read, and the lines it couldn't read, with why
    folder: Vec<String>,
    listed: Vec<Line>,
    bad: Vec<String>,
}

static TOLD: StateCell<Told> = StateCell::new();

fn told<R>(f: impl FnOnce(&mut Told) -> R) -> R {
    if !TOLD.is_set() {
        TOLD.set(Told::default());
    }
    TOLD.with_mut(f)
}

struct Peer {
    address: String,
    /// the keys the node there may have: none, and it's spoken to in plain
    keys: BTreeSet<String>,
    conn: Option<String>,
    /// the connect under way to it, by the id its outcome comes with
    dialing: Option<String>,
    /// whether it was ever heard how connecting to it went
    tried: bool,
}

impl Peer {
    /// The first connect to it, while that's under way
    fn first(&self) -> Option<&String> {
        self.dialing.as_ref().filter(|_| !self.tried)
    }
}

static PEERS: StateCell<Vec<Peer>> = StateCell::new();

fn peers<R>(f: impl FnOnce(&mut Vec<Peer>) -> R) -> R {
    if !PEERS.is_set() {
        PEERS.set(Vec::new());
    }
    PEERS.with_mut(f)
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

#[derive(Default)]
struct Done {
    sent: u32,
    dropped: Vec<String>,
    frames: Vec<Value>,
}

impl Done {
    fn send(&mut self, conn: &str, data: Value) {
        match tcp_send(conn.to_string(), data) {
            Ok(_) => self.sent += 1,
            // part of a frame may have gone, so nothing can follow it
            Err(e) => self.drop(conn, &format!("send: {}", e)),
        }
    }

    fn drop(&mut self, conn: &str, why: &str) {
        log(format!("ntwk-peers: dropping {}: {}", conn, why));
        let _ = tcp_close(conn.to_string());
        gone(conn);
        self.dropped.push(conn.to_string());
    }

    /// Do what the protocol said to
    fn act(mut self, out: Value) -> Self {
        for m in items(field(&out, "send")) {
            let conn = text(field(m, "conn"));
            if self.dropped.contains(&conn) {
                continue;
            }
            let data = field(m, "data").cloned().unwrap_or(Value::Bytes(Vec::new()));
            self.send(&conn, data);
        }
        self.frames.extend(items(field(&out, "frames")).iter().cloned());
        for c in items(field(&out, "close")) {
            let conn = text(field(c, "conn"));
            if !self.dropped.contains(&conn) {
                self.drop(&conn, &text(field(c, "why")));
            }
        }
        self
    }

    fn value(self) -> Value {
        let dropped = Value::List { elem_type: ValueType::String, items: self.dropped.into_iter().map(Value::String).collect() };
        let frames = Value::List { elem_type: ValueType::Record("frame".to_string()), items: self.frames };
        rec("done", vec![("sent", Value::U32(self.sent)), ("dropped", dropped), ("frames", frames)])
    }
}

fn gone(conn: &str) {
    sync_closed(conn.to_string());
    peers(|ps| ps.iter_mut().filter(|p| p.conn.as_deref() == Some(conn)).for_each(|p| p.conn = None));
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    Value::Result { ok_type, err_type: ValueType::String, value: r.map(Box::new).map_err(|e| Box::new(Value::String(e))) }
}

/// A connection that's up: start on it, then take what comes. `expect` is the keys its node may have, if this side
/// connected
fn open(conn: String, initiator: bool, expect: Vec<String>) -> Result<Value, String> {
    let done = Done::default().act(sync_open(conn.clone(), initiator, expect));
    // dropped already, and said so
    if !done.dropped.contains(&conn) {
        if let Err(e) = tcp_set_active(conn.clone(), "active".to_string()) {
            gone(&conn);
            return Err(e);
        }
    }
    Ok(done.value())
}

fn opened(r: Result<Value, String>) -> Value {
    if let Err(ref e) = r {
        log(format!("ntwk-peers: {}", e));
    }
    answer(r, ValueType::Record("done".to_string()))
}

/// Do as the lines say now: who may connect here, and who to connect to. What's open with one that's gone, or whose
/// keys changed, closes
fn settle(mut done: Done) -> Done {
    let (mut wanted, mut allowed) = (BTreeMap::<String, BTreeSet<String>>::new(), BTreeSet::new());
    told(|t| {
        for Line { address, key } in t.added.iter().chain(&t.listed) {
            allowed.extend(key.clone());
            if let Some(address) = address {
                wanted.entry(address.clone()).or_default().extend(key.clone());
            }
        }
    });
    let close: Vec<String> = peers(|ps| {
        let mut close = Vec::new();
        ps.retain_mut(|p| match wanted.remove(&p.address) {
            Some(keys) => {
                if keys != p.keys {
                    p.keys = keys;
                    close.extend(p.conn.take());
                }
                true
            }
            // one it's connecting to still: `connected` finds no peer, and closes it
            None => {
                close.extend(p.conn.take());
                false
            }
        });
        ps.extend(wanted.into_iter().map(|(address, keys)| Peer { address, keys, conn: None, dialing: None, tried: false }));
        close
    });
    for conn in close {
        done.drop(&conn, "its peer isn't listed as it was");
    }
    done = done.act(sync_allow(allowed.into_iter().collect()));
    connect_all();
    done
}

/// Start connecting to every peer it isn't connected to, or connecting to. `connected` hears what came of each
fn connect_all() {
    let todo: Vec<String> = peers(|ps| ps.iter().filter(|p| p.conn.is_none() && p.dialing.is_none()).map(|p| p.address.clone()).collect());
    for address in todo {
        let id = tcp_connect_async(address.clone());
        peers(|ps| {
            if let Some(p) = ps.iter_mut().find(|p| p.address == address) {
                // refused outright: the next tick tries again
                p.tried |= id.is_err();
                p.dialing = id.ok();
            }
        });
    }
}

#[export(name = "ntwk:peers/connections.setup")]
fn setup(listen: String) -> Value {
    let r = tcp_set_write_timeout(SEND_MS).and_then(|_| tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e)));
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

#[export(name = "ntwk:peers/connections.add-peer")]
fn add_peer(line: String) -> Value {
    let r = read(&line).map(|line| {
        let new = told(|t| {
            let new = !t.added.contains(&line);
            if new {
                t.added.push(line);
            }
            new
        });
        if new { settle(Done::default()) } else { Done::default() }.value()
    });
    answer(r, ValueType::Record("done".to_string()))
}

#[export(name = "ntwk:peers/connections.set-peers")]
fn set_peers(lines: Vec<String>) -> Value {
    let new = told(|t| {
        let new = t.folder != lines;
        if new {
            (t.listed, t.bad) = (Vec::new(), Vec::new());
            for line in &lines {
                match read(line) {
                    Ok(l) => t.listed.push(l),
                    Err(why) => t.bad.push(why),
                }
            }
            t.folder = lines;
        }
        new
    });
    let done = if new { settle(Done::default()) } else { Done::default() };
    let bad = told(|t| t.bad.clone());
    if new {
        bad.iter().for_each(|b| log(format!("ntwk-peers: {}", b)));
    }
    let bad = Value::List { elem_type: ValueType::String, items: bad.into_iter().map(Value::String).collect() };
    rec("listed", vec![("done", done.value()), ("bad", bad)])
}

#[export(name = "ntwk:peers/connections.tick")]
fn tick() -> bool {
    connect_all();
    true
}

#[export(name = "ntwk:peers/connections.addresses")]
fn addresses() -> Value {
    let items = peers(|ps| {
        ps.iter()
            .map(|p| {
                let conn = Value::Option { inner_type: ValueType::String, value: p.conn.as_ref().or(p.first()).map(|c| Box::new(Value::String(c.clone()))) };
                rec("address", vec![("address", Value::String(p.address.clone())), ("conn", conn)])
            })
            .collect()
    });
    Value::List { elem_type: ValueType::Record("address".to_string()), items }
}

#[export(name = "ntwk:peers/connections.peers")]
fn all_peers() -> Value {
    let mut all = match sync_peers() {
        Value::List { items, .. } => items,
        _ => Vec::new(),
    };
    let first: Vec<String> = peers(|ps| ps.iter().filter_map(|p| p.first().cloned()).collect());
    all.extend(first.into_iter().map(|conn| {
        let key = Value::Option { inner_type: ValueType::String, value: None };
        let scopes = Value::List { elem_type: ValueType::String, items: vec![] };
        rec("peer", vec![("conn", Value::String(conn)), ("key", key), ("initiator", Value::Bool(true)), ("scopes", scopes), ("encrypted", Value::Bool(false))])
    }));
    Value::List { elem_type: ValueType::Record("peer".to_string()), items: all }
}

#[export(name = "ntwk:peers/connections.accepted")]
fn accepted(conn: String) -> Value {
    opened(tcp_activate(conn.clone()).and_then(|_| open(conn, false, Vec::new())))
}

#[export(name = "ntwk:peers/connections.connected")]
fn connected(conn: String, outcome: Value) -> Value {
    let up = matches!(outcome, Value::Result { value: Ok(_), .. });
    let ours = peers(|ps| match ps.iter_mut().find(|p| p.dialing.as_deref() == Some(conn.as_str())) {
        Some(p) => {
            (p.dialing, p.tried) = (None, true);
            if up {
                p.conn = Some(conn.clone());
            }
            Some(p.keys.iter().cloned().collect())
        }
        None => None,
    });
    opened(match (up, ours) {
        // not up: the next tick tries again
        (false, _) => Ok(Done::default().value()),
        // or its peer was taken off the list meanwhile
        (true, None) => Err(format!("{}: not a connect of this actor's", conn)),
        (true, Some(keys)) => open(conn, true, keys),
    })
}

#[export(name = "ntwk:peers/connections.received")]
fn received(conn: String, data: Value) -> Value {
    Done::default().act(sync_receive(conn, data)).value()
}

#[export(name = "ntwk:peers/connections.closed")]
fn closed(conn: String) -> bool {
    gone(&conn);
    true
}

#[export(name = "ntwk:peers/connections.stored")]
fn stored(events: Value) -> Value {
    Done::default().act(sync_stored(events)).value()
}

#[export(name = "ntwk:peers/connections.refresh")]
fn refresh() -> Value {
    Done::default().act(sync_refresh()).value()
}

#[export(name = "ntwk:peers/connections.send")]
fn send(conn: String, data: Value) -> Value {
    let mut done = Done::default();
    match sync_seal(conn.clone(), data) {
        Value::Result { value: Ok(sealed), .. } => done.send(&conn, *sealed),
        other => log(format!("ntwk-peers: not sent on {}: {:?}", conn, other)),
    }
    done.value()
}

#[export(name = "ntwk:peers/connections.drop")]
fn drop_conn(conn: String, why: String) -> Value {
    let mut done = Done::default();
    done.drop(&conn, &why);
    done.value()
}
