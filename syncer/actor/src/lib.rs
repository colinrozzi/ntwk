//! ntwk's default syncer, for a host that wants its node synced without an app doing it.
//!
//! An actor composed of three packages (tools/compose.py): this entry, ntwk-sync (the protocol,
//! sync/package) and ntwk-client (the node, client/). The entry owns the connections and the
//! node's watch, and gives the protocol `ntwk:sync/app`: its key, its index and its policy.
//!
//! It proves itself with its node's own key, and shows peers my vouch for it (docs/NODE-KEYS.md): an
//! event that says this node is mine, which it writes to the node each time it starts (the same one).
//! So the keys its policy is about are people's. Its scopes are state machines, one each, and its
//! policy:
//!
//! - `sync(sm, keys)`: sync this machine with the nodes of these people, and with my own nodes (the
//!   ones I vouch for).
//! - `everything(true)`: sync every machine with my own nodes, and take up any machine they have.
//!
//! The protocol works on hex: it splits ids by prefix and sums them. So events' ids lose their
//! `sha256:` on the way in to it, and get it back on the way out to the node. A scope's name is its
//! ntwk's id, as bare as those, which is what apps' syncers call it too (sync/src/lib.rs). The index
//! and the rules are by that name; the node and the host say an id whole.
//!
//! It doesn't connect to peers itself: each has a dialer (dialer/), an actor it spawns for that, so one that
//! doesn't answer holds up no other.
//!
//! The protocol calls back into this entry while it runs (for ids, events, the policy), so nothing
//! here holds the state while it calls the protocol.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_event::{hex_of_id, hex_of_key, id_from_hex};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "syncer.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;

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

#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;
#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;
#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;
#[import(module = "theater:simple/message-server-host", name = "send")]
fn send_message(actor: String, message: Vec<u8>) -> Result<(), String>;
#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value) -> Value;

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

#[import(module = "ntwk:sync/identity", name = "vouch")]
fn sync_vouch(file: Vec<u8>) -> Result<(), String>;

#[import(module = "ntwk:client/identity", name = "node-key")]
fn own_key() -> Value;
#[import(module = "ntwk:client/identity", name = "vouch")]
fn node_vouch(person: String) -> Result<Vec<u8>, String>;
#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "key")]
fn person_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "admit")]
fn node_admit(file: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "watch")]
fn node_watch(watcher: String, sms: Value, since: Value) -> Result<String, String>;
#[import(module = "ntwk:client/events", name = "notification")]
fn notification(message: Vec<u8>) -> Value;

/// The person's key: one per key folder, so all my nodes are mine by it
const PERSON: &str = "ntwk-me";

/// How long a send may take. The protocol sends a peer only what it says it takes, which the sockets
/// hold, so only one that doesn't say (from before that) and isn't reading gets here: while it does,
/// every other peer waits, so it's soon dropped. Well under the 30 s a caller of this actor waits
const SEND_MS: u64 = 10_000;

/// What a peer's dialer runs with, its {address} to fill in
const DIALER_MANIFEST: &str = include_str!("../../../dialer/manifest.toml");

/// How many ticks a dialer may take to say what came of an ask, before it's taken to have ended: far more
/// than connecting waits
const DIALER_TICKS: u32 = 60;

struct Peer {
    address: String,
    conn: Option<String>,
    /// the actor that connects to it (dialer/), once there's been a need to
    dialer: Option<String>,
    /// while that's trying, the ticks since it was asked
    dialing: Option<u32>,
}

struct State {
    /// whose node this is, by hex: the person's key
    me: String,
    /// the node's own key: its name, and its hex
    node_name: String,
    node: String,
    /// every machine's ids, by the machine's: all as the protocol has them, bare hex
    index: BTreeMap<String, BTreeSet<String>>,
    /// who each named machine syncs with, besides my own nodes
    rules: BTreeMap<String, BTreeSet<String>>,
    everything: bool,
    peers: Vec<Peer>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn as_bytes(v: &Value) -> Vec<u8> {
    items(v).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()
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

fn unhex(h: &str) -> Option<Vec<u8>> {
    if h.len() % 2 != 0 {
        return None;
    }
    let n = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    h.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

/// A key, or a ntwk's scope, as the protocol has them: bare hex
fn is_hex64(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The sum mod 2^256 of ids, as 64 hex
fn sum(ids: &[&String]) -> String {
    let mut acc = [0u64; 4];
    for id in ids {
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = id.get(limb * 16..limb * 16 + 16).and_then(|p| u64::from_str_radix(p, 16).ok()).unwrap_or(0);
            let t = acc[limb] as u128 + part as u128 + carry;
            acc[limb] = t as u64;
            carry = t >> 64;
        }
    }
    acc.iter().map(|l| format!("{:016x}", l)).collect()
}

// ── the protocol's answers, on TCP ──────────────────────────────────────────

/// Send what the protocol said to send, close what it said to close
fn act(out: Value) {
    let mut failed: Vec<String> = Vec::new();
    for send in items(field(&out, "send").unwrap_or(&Value::Bool(false))) {
        let conn = text(field(send, "conn"));
        let data = field(send, "data").map(as_bytes).unwrap_or_default();
        if let Err(e) = tcp_send(conn.clone(), data) {
            // part of a frame may have gone, so nothing can follow it
            log(format!("ntwk-syncer: dropping {}: send: {}", conn, e));
            failed.push(conn);
        }
    }
    for close in items(field(&out, "close").unwrap_or(&Value::Bool(false))) {
        let conn = text(field(close, "conn"));
        log(format!("ntwk-syncer: dropping {}: {}", conn, text(field(close, "why"))));
        failed.push(conn);
    }
    for conn in failed {
        let _ = tcp_close(conn.clone());
        sync_closed(conn.clone());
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

/// A dialer for this address: an actor of its own, as connecting waits for the peer, and here every other
/// peer would wait too
fn spawn_dialer(address: &str) -> Result<String, String> {
    // it goes in a quoted string there
    if address.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return Err("not an address".to_string());
    }
    let none = |inner_type| Value::Option { inner_type, value: None };
    match rt_spawn(format!("inline:{}", DIALER_MANIFEST.replace("{address}", address)), none(ValueType::U64), none(ValueType::List(Box::new(ValueType::U8)))) {
        Value::Result { value: Ok(id), .. } => Ok(text(Some(&id))),
        other => Err(format!("its dialer didn't start: {:?}", other)),
    }
}

/// Have a peer's dialer connect to it. `dialed` hears what came of it
fn dial(address: &str) {
    let r = (|| {
        let known = STATE.with(|st| st.peers.iter().find(|p| p.address == address).and_then(|p| p.dialer.clone()));
        let dialer = match known {
            Some(d) => d,
            None => spawn_dialer(address)?,
        };
        send_message(dialer.clone(), format!("{} {}", self_id(), address).into_bytes())?;
        Ok::<String, String>(dialer)
    })();
    if let Err(ref e) = r {
        log(format!("ntwk-syncer: {}: {}", address, e));
    }
    STATE.with_mut(|st| {
        if let Some(p) = st.peers.iter_mut().find(|p| p.address == address) {
            p.dialing = r.is_ok().then_some(0);
            // one that can't be asked has ended: the next tick starts another
            p.dialer = r.ok();
        }
    });
}

/// Connect to every peer it isn't connected to, or connecting to
fn connect_all() {
    let todo: Vec<String> = STATE.with_mut(|st| {
        let mut todo = Vec::new();
        for p in st.peers.iter_mut().filter(|p| p.conn.is_none()) {
            match p.dialing {
                Some(n) if n < DIALER_TICKS => p.dialing = Some(n + 1),
                lost => {
                    if lost.is_some() {
                        p.dialer = None;
                    }
                    todo.push(p.address.clone());
                }
            }
        }
        todo
    });
    for address in todo {
        dial(&address);
    }
}

// ── ntwk:sync/app: what the protocol asks of this syncer ────────────────────

#[export(name = "ntwk:sync/app.key")]
fn app_key() -> String {
    STATE.with(|st| st.node.clone())
}

#[export(name = "ntwk:sync/app.sign")]
fn app_sign(data: Vec<u8>) -> Result<Vec<u8>, String> {
    let sig = key_sign(STATE.with(|st| st.node_name.clone()), data)?;
    unhex(&sig).filter(|b| b.len() == 64).ok_or_else(|| "sign: not 64 bytes".to_string())
}

#[export(name = "ntwk:sync/app.nonce")]
fn app_nonce() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

#[export(name = "ntwk:sync/app.knows")]
fn app_knows(key: String) -> bool {
    STATE.with(|st| key == st.me || st.rules.values().any(|ks| ks.contains(&key)))
}

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(key: String) -> Vec<String> {
    STATE.with(|st| {
        let mut out: BTreeSet<String> = st.rules.iter().filter(|(_, ks)| key == st.me || ks.contains(&key)).map(|(sm, _)| sm.clone()).collect();
        if key == st.me && st.everything {
            out.extend(st.index.keys().cloned());
        }
        out.into_iter().collect()
    })
}

#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(key: String, scope: String) -> bool {
    // my own node, syncing everything: its machines are mine to sync too
    STATE.with_mut(|st| {
        if key == st.me && st.everything && is_hex64(&scope) {
            st.index.entry(scope).or_default();
            return true;
        }
        false
    })
}

fn under<'a>(ids: &'a BTreeSet<String>, prefix: &str) -> Vec<&'a String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).collect()
}

#[export(name = "ntwk:sync/app.ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String> {
    STATE.with(|st| st.index.get(&scope).map(|ids| under(ids, &prefix).into_iter().cloned().collect()).unwrap_or_default())
}

#[export(name = "ntwk:sync/app.fingerprints")]
fn app_fingerprints(scope: String, prefixes: Vec<String>) -> Value {
    let empty = BTreeSet::new();
    let items = STATE.with(|st| {
        let ids = st.index.get(&scope).unwrap_or(&empty);
        prefixes
            .iter()
            .map(|p| {
                let these = under(ids, p);
                rec("fingerprint", vec![("sum", s(&sum(&these))), ("count", Value::U64(these.len() as u64))])
            })
            .collect()
    });
    Value::List { elem_type: ValueType::Record("fingerprint".to_string()), items }
}

#[export(name = "ntwk:sync/app.in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String> {
    STATE.with(|st| ids.into_iter().filter(|i| scopes.iter().any(|sc| st.index.get(sc).map_or(false, |set| set.contains(i)))).collect())
}

#[export(name = "ntwk:sync/app.scopes-of")]
fn app_scopes_of(text: Vec<u8>) -> Vec<String> {
    // none for a text the node would refuse
    ntwk_event::parse(&text).ok().and_then(|e| hex_of_id(e.network()).map(|h| h.to_string())).into_iter().collect()
}

#[export(name = "ntwk:sync/app.get")]
fn app_get(ids: Vec<String>) -> Value {
    match node_files(ids.iter().map(|h| id_from_hex(h)).collect()) {
        Value::Result { value: Ok(mut v), .. } => {
            // in place: the files are too big to copy for this
            if let Value::List { items, .. } = &mut *v {
                for f in items {
                    let Value::Record { fields, .. } = f else { continue };
                    for (name, v) in fields {
                        if let (true, Value::String(id)) = (name == "id", v) {
                            *id = hex_of_id(id).unwrap_or_default().to_string();
                        }
                    }
                }
            }
            *v
        }
        other => {
            log(format!("ntwk-syncer: get: {:?}", other));
            Value::List { elem_type: ValueType::Record("event-file".to_string()), items: Vec::new() }
        }
    }
}

#[export(name = "ntwk:sync/app.admit")]
fn app_admit(file: Vec<u8>) -> Result<String, String> {
    let id = node_admit(file)?;
    hex_of_id(&id).map(|h| h.to_string()).ok_or_else(|| format!("admit: {} isn't an id", id))
}

// ── the host's interface ────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.setup")]
fn setup(node: String, listen: String) -> Value {
    let r = (|| {
        node_use(node)?;
        let own = match own_key() {
            Value::Result { value: Ok(v), .. } => *v,
            Value::Result { value: Err(e), .. } => return Err(format!("the node's key: {}", text(Some(&e)))),
            other => return Err(format!("the node's key: {:?}", other)),
        };
        let bare = |key: &str| hex_of_key(key).map(|h| h.to_string()).ok_or_else(|| format!("{} isn't an ed25519 key", key));
        let (me, node) = (bare(&person_key(PERSON.to_string())?)?, bare(&text(field(&own, "key")))?);
        sync_vouch(node_vouch(PERSON.to_string())?)?;
        STATE.set(State { me: me.clone(), node_name: text(field(&own, "name")), node: node.clone(), index: BTreeMap::new(), rules: BTreeMap::new(), everything: false, peers: Vec::new() });
        register()?;
        // every event, from the first: the index
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node_watch(self_id(), every, since)?;
        tcp_set_write_timeout(SEND_MS)?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("ntwk-syncer: node {} of {} on {}", &node[..8], &me[..8], listen));
        Ok(Value::String(me))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:sync/syncer.sync")]
fn sync(sm: String, keys: Vec<String>) -> Value {
    let (Some(sm), true) = (hex_of_id(&sm).map(|h| h.to_string()), keys.iter().all(|k| is_hex64(k))) else {
        return unit_answer(Err("sync: wants a machine (sha256:<64 hex>) and 64-hex keys".to_string()));
    };
    STATE.with_mut(|st| {
        st.rules.entry(sm.clone()).or_default().extend(keys);
        st.index.entry(sm).or_default();
    });
    act(sync_refresh());
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.everything")]
fn everything(on: bool) -> Value {
    STATE.with_mut(|st| st.everything = on);
    act(sync_refresh());
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.add-peer")]
fn add_peer(address: String) -> Value {
    let new = STATE.with_mut(|st| {
        if st.peers.iter().any(|p| p.address == address) {
            return false;
        }
        st.peers.push(Peer { address: address.clone(), conn: None, dialer: None, dialing: None });
        true
    });
    if new {
        dial(&address);
    }
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.tick")]
fn tick() -> Value {
    connect_all();
    unit_ok()
}

/// A peer's dialer is done: the connection, which is this actor's now, or why there's none
#[export(name = "ntwk:sync/dialing.dialed")]
fn dialed(address: String, conn: Value) -> Value {
    let conn = match conn {
        Value::Result { value: Ok(id), .. } => Some(text(Some(&id))),
        _ => None,
    };
    let wanted = STATE.with_mut(|st| match st.peers.iter_mut().find(|p| p.address == address) {
        Some(p) => {
            p.dialing = None;
            // not up: the next tick tries again
            let wanted = p.conn.is_none();
            if wanted {
                p.conn = conn.clone();
            }
            wanted
        }
        None => false,
    });
    let Some(conn) = conn else { return unit_ok() };
    if !wanted {
        let _ = tcp_close(conn);
        return unit_ok();
    }
    act(sync_open(conn.clone(), true));
    if let Err(e) = tcp_set_active(conn.clone(), "active".to_string()) {
        log(format!("ntwk-syncer: {}: {}", address, e));
        sync_closed(conn.clone());
        forget(&conn);
    }
    unit_ok()
}

#[export(name = "ntwk:sync/syncer.status")]
fn status() -> Value {
    let peers = sync_peers();
    let describe = |conn: &str| match items(&peers).iter().find(|p| text(field(p, "conn")) == conn) {
        Some(p) => match field(p, "key") {
            Some(Value::Option { value: Some(k), .. }) => {
                let k = text(Some(k));
                format!("{} syncing {} machines", &k[..8.min(k.len())], field(p, "scopes").map(|v| items(v).len()).unwrap_or(0))
            }
            _ => "connecting".to_string(),
        },
        None => "not connected".to_string(),
    };
    let mut out = STATE.with(|st| {
        let mut out = format!("key {}\nnode {}\n", st.me, st.node);
        out.push_str(&format!("everything with my own nodes: {}\n", if st.everything { "yes" } else { "no" }));
        for (sm, ids) in &st.index {
            let with = match st.rules.get(sm) {
                Some(ks) if !ks.is_empty() => format!(", also with {}", ks.iter().map(|k| &k[..8]).collect::<Vec<_>>().join(" ")),
                _ => String::new(),
            };
            out.push_str(&format!("machine {} {} events{}\n", &sm[..16], ids.len(), with));
        }
        for p in &st.peers {
            out.push_str(&format!("peer {} {}\n", p.address, p.conn.as_deref().map(|c| describe(c)).unwrap_or_else(|| "not connected".to_string())));
        }
        out
    });
    for p in items(&peers) {
        if matches!(field(p, "initiator"), Some(Value::Bool(false))) {
            out.push_str(&format!("incoming {}\n", describe(&text(field(p, "conn")))));
        }
    }
    answer(Ok(Value::String(out)), ValueType::String)
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    if let Err(e) = tcp_activate(conn.clone()) {
        return unit_answer(Err(e));
    }
    act(sync_open(conn.clone(), false));
    unit_answer(tcp_set_active(conn, "active".to_string()))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(_conn: String) -> Value {
    // a dialer's: it says whose it is through `dialed`
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    act(sync_receive(conn, data));
    unit_ok()
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    sync_closed(conn.clone());
    forget(&conn);
    unit_ok()
}

/// The node stored events: index them, and hand the new ones to the protocol to push
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    let Value::Option { value: Some(n), .. } = notification(message) else { return unit_ok() };
    let mut fresh = Vec::new();
    STATE.with_mut(|st| {
        for e in items(field(&n, "stored").unwrap_or(&Value::Bool(false))) {
            let (id, sm) = (text(field(e, "id")), text(field(e, "sm")));
            let (Some(id), Some(sm)) = (hex_of_id(&id), hex_of_id(&sm)) else { continue };
            let (id, sm) = (id.to_string(), sm.to_string());
            if st.index.entry(sm.clone()).or_default().insert(id.clone()) {
                fresh.push(rec("stored-event", vec![("id", s(&id)), ("scopes", strings(&[sm]))]));
            }
        }
    });
    if !fresh.is_empty() {
        act(sync_stored(Value::List { elem_type: ValueType::Record("stored-event".to_string()), items: fresh }));
    }
    unit_ok()
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    answer(Ok(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }), ValueType::Option(Box::new(ValueType::List(Box::new(ValueType::U8)))))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let refuse = rec("channel-accept", vec![("accepted", Value::Bool(false)), ("message", Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None })]);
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
