//! The connections of an actor that syncs, as a pack: see peers.pact. One actor drives them all, one call
//! at a time, so nothing here waits for a peer: it connects with Theater's `connect-async`, and a send is bounded.
//!
//! The protocol calls into the app (ntwk:sync/app) while it runs, and that may call here: nothing holds state
//! across a call to it.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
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
fn tcp_send(conn: String, data: Vec<u8>) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "ntwk:sync/protocol", name = "open")]
fn sync_open(conn: String, initiator: bool) -> Value;
#[import(module = "ntwk:sync/protocol", name = "closed")]
fn sync_closed(conn: String) -> bool;
#[import(module = "ntwk:sync/protocol", name = "receive")]
fn sync_receive(conn: String, data: Vec<u8>) -> Value;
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

struct Peer {
    address: String,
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
}

impl Done {
    fn send(&mut self, conn: &str, data: Vec<u8>) {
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
            let data = items(field(m, "data")).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect();
            self.send(&conn, data);
        }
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
        rec("done", vec![("sent", Value::U32(self.sent)), ("dropped", dropped)])
    }
}

fn gone(conn: &str) {
    sync_closed(conn.to_string());
    peers(|ps| ps.iter_mut().filter(|p| p.conn.as_deref() == Some(conn)).for_each(|p| p.conn = None));
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    Value::Result { ok_type, err_type: ValueType::String, value: r.map(Box::new).map_err(|e| Box::new(Value::String(e))) }
}

/// A connection that's up: say hello, then take what comes on it
fn open(conn: String, initiator: bool) -> Result<Value, String> {
    let done = Done::default().act(sync_open(conn.clone(), initiator));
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
fn add_peer(address: String) -> bool {
    let new = peers(|ps| {
        let new = !ps.iter().any(|p| p.address == address);
        if new {
            ps.push(Peer { address, conn: None, dialing: None, tried: false });
        }
        new
    });
    if new {
        connect_all();
    }
    new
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
        rec("peer", vec![("conn", Value::String(conn)), ("key", key), ("initiator", Value::Bool(true)), ("scopes", scopes)])
    }));
    Value::List { elem_type: ValueType::Record("peer".to_string()), items: all }
}

#[export(name = "ntwk:peers/connections.accepted")]
fn accepted(conn: String) -> Value {
    opened(tcp_activate(conn.clone()).and_then(|_| open(conn, false)))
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
            true
        }
        None => false,
    });
    opened(match (up, ours) {
        // not up: the next tick tries again
        (false, _) => Ok(Done::default().value()),
        (true, false) => Err(format!("{}: not a connect of this actor's", conn)),
        (true, true) => open(conn, true),
    })
}

#[export(name = "ntwk:peers/connections.received")]
fn received(conn: String, data: Vec<u8>) -> Value {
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
fn send(conn: String, data: Vec<u8>) -> Value {
    let mut done = Done::default();
    done.send(&conn, data);
    done.value()
}

#[export(name = "ntwk:peers/connections.drop")]
fn drop_conn(conn: String, why: String) -> Value {
    let mut done = Done::default();
    done.drop(&conn, &why);
    done.value()
}
