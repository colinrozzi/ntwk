//! ntwk's node: a store of signed events that tells its clients when it grows.
//!
//! It checks what the event alone shows (docs/EVENTS.md) and keeps it: the text is an
//! event's one encoding (event/), its id is the hash of the text, its signature is its author's over
//! `evt-sig <id>`. It doesn't ask for the parents, or the genesis: whether they exist is the
//! reader's to find out. It reads only an event's core (`ntwk`, `author`, `parent`s), never its
//! body. Every stored event gets the next position in the node's local log; `list`, `watch` and
//! `news` resume from a position.
//!
//! On disk, under the filesystem handler's root:
//!   events/<id>   the signature (64 bytes), then the text
//!   log           one line per stored event, in order: `<id> <ntwk|-> <author> <parent,...|->`
//!
//!   key           the name of the node's own key, which the keys handler holds (docs/NODE-KEYS.md)
//!
//! The log is read back into memory at start. Grants aren't here yet:
//! every caller may do everything.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ed25519_dalek::{Signature, VerifyingKey};
use ntwk_event::{hex_of_key, id_of, is_id, key_bytes, key_from_hex, to_sign, Refused};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "node.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;

#[import(module = "theater:simple/keys", name = "key-new")]
fn key_new(name: String) -> Result<String, String>;

#[import(module = "theater:simple/keys", name = "public")]
fn key_public(name: String) -> Result<String, String>;

#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;

#[import(module = "theater:simple/filesystem", name = "write-file")]
fn fs_write(path: String, content: Vec<u8>) -> Value;

#[import(module = "theater:simple/filesystem", name = "append-file")]
fn fs_append(path: String, content: Vec<u8>) -> Value;

#[import(module = "theater:simple/filesystem", name = "create-dir")]
fn fs_create_dir(path: String) -> Value;

#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;

#[import(module = "theater:simple/message-server-host", name = "send")]
fn send(actor_id: String, msg: Vec<u8>) -> Result<(), String>;

/// The largest event text the node keeps
const MAX_TEXT: usize = 1 << 20;
/// The most entries one `list` page holds
const MAX_PAGE: usize = 256;
/// The most entries one `news` page holds
const MAX_NEWS: usize = 64;

// ── the node's state ────────────────────────────────────────────────────────

/// An event's core: what the node reads of it
#[derive(Clone)]
struct Core {
    id: String,
    ntwk: Option<String>,
    author: String,
    parents: Vec<String>,
}

impl Core {
    /// The ntwk it is listed and watched under: the one it names, or, for a genesis, its own id
    fn network(&self) -> &str {
        self.ntwk.as_deref().unwrap_or(&self.id)
    }
}

struct Watch {
    watcher: String,
    ntwks: Option<BTreeSet<String>>,
    /// what it was asked to start after: where its first `news` begins
    since: u64,
    /// it has a message it hasn't answered with `news` yet: it isn't sent another
    told: bool,
}

/// The node's own key: its name in the keys handler, and its public half as events name it
#[derive(Clone)]
struct NodeKey {
    name: String,
    key: String,
}

struct Node {
    /// or why it has none
    key: Result<NodeKey, String>,
    /// the local log: entry i has position i + 1
    log: Vec<Core>,
    by_id: BTreeMap<String, u64>,
    by_ntwk: BTreeMap<String, Vec<u64>>,
    watches: BTreeMap<String, Watch>,
    next_watch: u64,
}

impl Node {
    fn record(&mut self, core: Core) -> u64 {
        let pos = self.log.len() as u64 + 1;
        self.by_id.insert(core.id.clone(), pos);
        self.by_ntwk.entry(core.network().to_string()).or_default().push(pos);
        self.log.push(core);
        pos
    }

    fn core_at(&self, pos: u64) -> &Core {
        &self.log[(pos - 1) as usize]
    }
}

static NODE: StateCell<Node> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(v: &str) -> Value {
    Value::String(v.to_string())
}

fn bytes(b: &[u8]) -> Value {
    Value::List { elem_type: ValueType::U8, items: b.iter().map(|&x| Value::U8(x)).collect() }
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn core_value(c: &Core) -> Value {
    Value::Record {
        type_name: "event-core".to_string(),
        fields: vec![
            ("id".to_string(), s(&c.id)),
            ("ntwk".to_string(), Value::Option { inner_type: ValueType::String, value: c.ntwk.as_deref().map(|x| Box::new(s(x))) }),
            ("author".to_string(), s(&c.author)),
            ("parents".to_string(), strings(&c.parents)),
        ],
    }
}

fn stored_value(pos: u64, c: &Core) -> Value {
    Value::Record {
        type_name: "stored".to_string(),
        fields: vec![("pos".to_string(), Value::U64(pos)), ("core".to_string(), core_value(c))],
    }
}

fn page(entries: Vec<Value>, more: bool) -> Value {
    Value::Record {
        type_name: "page".to_string(),
        fields: vec![
            ("entries".to_string(), Value::List { elem_type: ValueType::Record("stored".to_string()), items: entries }),
            ("more".to_string(), Value::Bool(more)),
        ],
    }
}

fn ok(ok_type: ValueType, err_type: &str, v: Value) -> Value {
    Value::Result { ok_type, err_type: ValueType::Variant(err_type.to_string()), value: Ok(Box::new(v)) }
}

fn err(ok_type: ValueType, err_type: &str, case: &str, tag: usize, payload: Vec<Value>) -> Value {
    Value::Result {
        ok_type,
        err_type: ValueType::Variant(err_type.to_string()),
        value: Err(Box::new(Value::Variant {
            type_name: err_type.to_string(),
            case_name: case.to_string(),
            tag,
            payload,
        })),
    }
}

fn node_failed(ok_type: ValueType, why: String) -> Value {
    err(ok_type, "node-error", "failed", 2, vec![Value::String(why)])
}

fn unit() -> Value {
    Value::Tuple(vec![])
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn as_bytes(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::List { items, .. } => items.iter().map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect(),
        _ => None,
    }
}

fn as_strings(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::List { items, .. } => items.iter().map(|x| if let Value::String(s) = x { Some(s.clone()) } else { None }).collect(),
        _ => None,
    }
}

fn as_opt<'a>(v: &'a Value) -> Option<Option<&'a Value>> {
    match v {
        Value::Option { value, .. } => Some(value.as_deref()),
        _ => None,
    }
}

fn fs_ok(v: &Value) -> Result<Option<&Value>, String> {
    match v {
        Value::Result { value: Ok(x), .. } => Ok(Some(x)),
        Value::Result { value: Err(e), .. } => Err(format!("{:?}", e)),
        _ => Err("filesystem: an answer that isn't a result".to_string()),
    }
}

// ── the log on disk ─────────────────────────────────────────────────────────

fn log_line(c: &Core) -> String {
    let parents = if c.parents.is_empty() { "-".to_string() } else { c.parents.join(",") };
    format!("{} {} {} {}\n", c.id, c.ntwk.as_deref().unwrap_or("-"), c.author, parents)
}

fn read_log() -> Result<Vec<Core>, String> {
    let answer = fs_read("log".to_string());
    let content = match answer {
        Value::Result { value: Ok(ref x), .. } => as_bytes(x).ok_or("log: not bytes")?,
        // no log yet: a new node
        Value::Result { value: Err(_), .. } => return Ok(Vec::new()),
        _ => return Err("log: an answer that isn't a result".to_string()),
    };
    let text = core::str::from_utf8(&content).map_err(|_| "log: not UTF-8")?;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let f: Vec<&str> = line.split(' ').collect();
        // 64 hex and no algorithm: an id as it was before `evt 1`. Those events can't be moved to
        // it: their authors signed the old ones
        if f[0].len() == 64 && !f[0].contains(':') {
            return Err(format!("log line {}: an older node wrote this store, and its events aren't `evt 1`: give this node a new folder", i + 1));
        }
        if f.len() != 4 || !is_id(f[0]) || hex_of_key(f[2]).is_none() {
            return Err(format!("log line {}: malformed", i + 1));
        }
        out.push(Core {
            id: f[0].to_string(),
            ntwk: if f[1] == "-" { None } else { Some(f[1].to_string()) },
            author: f[2].to_string(),
            parents: if f[3] == "-" { Vec::new() } else { f[3].split(',').map(|p| p.to_string()).collect() },
        });
    }
    Ok(out)
}

// ── its key ─────────────────────────────────────────────────────────────────

/// This node's key: the one its folder names, or on its first start a new one. The folder has only
/// the name, and the keys handler has the key, as what an actor reads is on its chain.
///
/// A key that's gone is an error, not a new key: the node would be another producer without a word.
fn own_key() -> Result<NodeKey, String> {
    let named = match fs_read("key".to_string()) {
        Value::Result { value: Ok(v), .. } => {
            let name = as_bytes(&v).and_then(|b| String::from_utf8(b).ok()).ok_or("the file `key` isn't text")?;
            Some(name.trim().to_string())
        }
        Value::Result { value: Err(e), .. } => match *e {
            Value::Variant { ref case_name, .. } if case_name == "not-found" => None,
            e => return Err(format!("reading the file `key`: {:?}", e)),
        },
        _ => return Err("reading the file `key`: an answer that isn't a result".to_string()),
    };
    let (name, hex) = match named {
        Some(name) => {
            let hex = key_public(name.clone()).map_err(|e| {
                format!("{}: this node's key is the one its file `key` names: put it back, or delete that file for the node to be a new producer, with a new key", e)
            })?;
            (name, hex)
        }
        None => {
            // this actor's id is random, so no other node's key has the name; key-new refuses one
            // that's taken. The key first, then the file: a crash between leaves a key nobody uses
            let name = format!("ntwk-node-{}", self_id());
            let hex = key_new(name.clone())?;
            fs_ok(&fs_write("key".to_string(), format!("{}\n", name).into_bytes())).map_err(|e| format!("writing the file `key`: {}", e))?;
            (name, hex)
        }
    };
    Ok(NodeKey { name, key: key_from_hex(&hex) })
}

// ── notifications ───────────────────────────────────────────────────────────

/// Tell a watcher its watch has news: `ntwk-stored <watch-id>`. What it is, the watcher asks for
/// (`news`), and until it has, it isn't told again. So however many events come while it's busy,
/// a watch has one message in its watcher's mailbox: a message per event would fill the mailbox, and
/// then this would wait on a watcher that waits on the node.
///
/// A watcher that's gone loses its watch. The actor that takes its place has another id, and watches
/// for itself.
fn tell(watch_id: &str) {
    let watcher = NODE.with_mut(|n| n.watches.get_mut(watch_id).filter(|w| !w.told).map(|w| {
        w.told = true;
        w.watcher.clone()
    }));
    let Some(watcher) = watcher else { return };
    let Err(e) = send(watcher.clone(), format!("ntwk-stored {}\n", watch_id).into_bytes()) else { return };
    // Theater's word for an actor with no mailbox: it ended, and nothing runs under its id again
    let gone = e.contains("Actor not found");
    log(format!("ntwk-node: watch {}: send to {} failed{}: {}", watch_id, watcher, if gone { ", so it's dropped" } else { "" }, e));
    NODE.with_mut(|n| {
        if gone {
            n.watches.remove(watch_id);
        } else if let Some(w) = n.watches.get_mut(watch_id) {
            // it has no message to answer: the next event tries again
            w.told = false;
        }
    });
}

fn wants(w: &Watch, c: &Core) -> bool {
    w.ntwks.as_ref().map_or(true, |ntwks| ntwks.contains(c.network()))
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    let fail = |why: String| Value::Result {
        ok_type: ValueType::Tuple(vec![]),
        err_type: ValueType::String,
        value: Err(Box::new(Value::String(why))),
    };
    if let Err(e) = fs_ok(&fs_create_dir("events".to_string())) {
        return fail(format!("ntwk-node: events/: {}", e));
    }
    let cores = match read_log() {
        Ok(c) => c,
        Err(e) => return fail(format!("ntwk-node: {}", e)),
    };
    // a store needs no key: without one it still keeps events, and `key` says why it has none
    let key = own_key();
    match &key {
        Ok(k) => log(format!("ntwk-node: its key is {} ({})", k.key, k.name)),
        Err(e) => log(format!("ntwk-node: no key: {}", e)),
    }
    let mut node = Node { key, log: Vec::new(), by_id: BTreeMap::new(), by_ntwk: BTreeMap::new(), watches: BTreeMap::new(), next_watch: 1 };
    for c in cores {
        node.record(c);
    }
    log(format!("ntwk-node: started, {} events", node.log.len()));
    NODE.set(node);
    if let Err(e) = register() {
        log(format!("ntwk-node: message-server register failed: {}", e));
    }
    Value::Result { ok_type: ValueType::Tuple(vec![]), err_type: ValueType::String, value: Ok(Box::new(unit())) }
}

/// Check an event alone and store it: its text is an event's one encoding, and its signature is its
/// author's over `evt-sig <id>` (strict), the id being the hash of the text. Its parents needn't be
/// held, nor its genesis.
#[export(name = "ntwk:core/ntwk-node.admit")]
fn admit(event: Value) -> Value {
    let ok_t = ValueType::Record("admitted".to_string());
    let bad = |why: String| err(ValueType::Record("admitted".to_string()), "admit-error", "malformed", 0, vec![Value::String(why)]);
    let (Some(sig), Some(text)) = (field(&event, "sig").and_then(as_bytes), field(&event, "text").and_then(as_bytes)) else {
        return bad("wants a signed-event { sig, text }".to_string());
    };
    if text.len() > MAX_TEXT {
        return err(ok_t, "admit-error", "too-large", 3, vec![Value::U64(MAX_TEXT as u64)]);
    }
    let id = id_of(&text);

    // a repeat is a no-op that succeeds
    if let Some(pos) = NODE.with(|n| n.by_id.get(&id).copied()) {
        let core = NODE.with(|n| n.core_at(pos).clone());
        return ok(ok_t, "admit-error", admitted(&core, false, pos));
    }

    let core = match ntwk_event::parse(&text) {
        Ok(e) => Core { id: e.id, ntwk: e.ntwk, author: e.author, parents: e.parents },
        Err(Refused::Malformed(why)) => return bad(why),
        Err(Refused::Unknown(what)) => return err(ok_t, "admit-error", "unknown", 4, vec![Value::String(what)]),
    };
    let Ok(sig) = <[u8; 64]>::try_from(sig.as_slice()) else {
        return err(ok_t, "admit-error", "bad-signature", 1, vec![]);
    };
    let verified = key_bytes(&core.author)
        .and_then(|k| VerifyingKey::from_bytes(&k).ok())
        .map_or(false, |k| k.verify_strict(to_sign(&id).as_bytes(), &Signature::from_bytes(&sig)).is_ok());
    if !verified {
        return err(ok_t, "admit-error", "bad-signature", 1, vec![]);
    }

    // the event file first, then its log line: a crash between leaves an event that is admitted
    // again, never a log line with no event
    let mut file = sig.to_vec();
    file.extend_from_slice(&text);
    if let Err(e) = fs_ok(&fs_write(format!("events/{}", id), file)) {
        return bad(format!("storing it failed: {}", e));
    }
    if let Err(e) = fs_ok(&fs_append("log".to_string(), log_line(&core).into_bytes())) {
        return bad(format!("logging it failed: {}", e));
    }
    let pos = NODE.with_mut(|n| n.record(core.clone()));

    let targets: Vec<String> = NODE.with(|n| n.watches.iter().filter(|(_, w)| wants(w, &core)).map(|(id, _)| id.clone()).collect());
    for watch_id in targets {
        tell(&watch_id);
    }
    ok(ok_t, "admit-error", admitted(&core, true, pos))
}

fn admitted(c: &Core, new: bool, pos: u64) -> Value {
    Value::Record {
        type_name: "admitted".to_string(),
        fields: vec![("core".to_string(), core_value(c)), ("new".to_string(), Value::Bool(new)), ("pos".to_string(), Value::U64(pos))],
    }
}

/// The events by id, in the order asked; none for one the node doesn't hold
#[export(name = "ntwk:core/ntwk-node.get")]
fn get(ids: Vec<String>) -> Value {
    let sig_t = ValueType::Record("signed-event".to_string());
    let ok_t = ValueType::List(Box::new(ValueType::Option(Box::new(sig_t.clone()))));
    let mut out = Vec::new();
    for id in ids {
        let held = is_id(&id) && NODE.with(|n| n.by_id.contains_key(&id));
        let ev = if held {
            match fs_ok(&fs_read(format!("events/{}", id))) {
                Ok(Some(v)) => as_bytes(v).filter(|b| b.len() >= 64).map(|b| {
                    Box::new(Value::Record {
                        type_name: "signed-event".to_string(),
                        fields: vec![("sig".to_string(), bytes(&b[..64])), ("text".to_string(), bytes(&b[64..]))],
                    })
                }),
                Ok(None) => None,
                Err(e) => return node_failed(ok_t, format!("reading {}: {}", id, e)),
            }
        } else {
            None
        };
        out.push(Value::Option { inner_type: sig_t.clone(), value: ev });
    }
    ok(ok_t.clone(), "node-error", Value::List { elem_type: ValueType::Option(Box::new(sig_t)), items: out })
}

/// Which of these ids the node holds, in the order asked
#[export(name = "ntwk:core/ntwk-node.has")]
fn has(ids: Vec<String>) -> Value {
    let items = NODE.with(|n| ids.iter().map(|id| Value::Bool(n.by_id.contains_key(id))).collect());
    ok(ValueType::List(Box::new(ValueType::Bool)), "node-error", Value::List { elem_type: ValueType::Bool, items })
}

/// The events held in a ntwk, in the order stored, after a position, at most `limit`
#[export(name = "ntwk:core/ntwk-node.list")]
fn list(ntwk: String, after: Value, limit: u32) -> Value {
    let ok_t = ValueType::Record("page".to_string());
    let after = match as_opt(&after) {
        Some(Some(Value::U64(p))) => *p,
        Some(None) => 0,
        _ => return node_failed(ok_t, "after: wants option<u64>".to_string()),
    };
    let limit = (limit as usize).clamp(1, MAX_PAGE);
    let (entries, more) = NODE.with(|n| {
        let positions = n.by_ntwk.get(&ntwk).map(|v| v.as_slice()).unwrap_or(&[]);
        let start = positions.partition_point(|&p| p <= after);
        let take = &positions[start..(start + limit).min(positions.len())];
        let entries: Vec<Value> = take.iter().map(|&p| stored_value(p, n.core_at(p))).collect();
        (entries, start + take.len() < positions.len())
    });
    ok(ok_t, "node-error", page(entries, more))
}

/// From now on, tell `watcher` by message when events are stored in these ntwks (none: in any);
/// with `since`, of those stored after that position too. Answers the watch's id, to ask `news` of.
#[export(name = "ntwk:core/ntwk-node.watch")]
fn watch(watcher: String, ntwks: Value, since: Value) -> Value {
    let ok_t = ValueType::String;
    let ntwks = match as_opt(&ntwks) {
        Some(None) => None,
        Some(Some(v)) => match as_strings(v) {
            Some(list) => Some(list.into_iter().collect::<BTreeSet<String>>()),
            None => return node_failed(ok_t, "ntwks: wants option<list<string>>".to_string()),
        },
        None => return node_failed(ok_t, "ntwks: wants option<list<string>>".to_string()),
    };
    let since = match as_opt(&since) {
        Some(Some(Value::U64(p))) => Some(*p),
        Some(None) => None,
        _ => return node_failed(ok_t, "since: wants option<u64>".to_string()),
    };
    let (watch_id, behind) = NODE.with_mut(|n| {
        let watch_id = format!("w{}", n.next_watch);
        n.next_watch += 1;
        let w = Watch { watcher, ntwks, since: since.unwrap_or(n.log.len() as u64), told: false };
        let behind = n.log.iter().skip(w.since as usize).any(|c| wants(&w, c));
        n.watches.insert(watch_id.clone(), w);
        (watch_id, behind)
    });
    if behind {
        tell(&watch_id);
    }
    ok(ok_t, "node-error", Value::String(watch_id))
}

/// What a watch has after a position (none: from where it started), oldest first, at most
/// `MAX_NEWS`. This answers the message that told its watcher: the next event sends another, or, if
/// there's more already, this does.
#[export(name = "ntwk:core/ntwk-node.news")]
fn news(watch_id: String, after: Value) -> Value {
    let ok_t = ValueType::Record("page".to_string());
    let after = match as_opt(&after) {
        Some(Some(Value::U64(p))) => Some(*p),
        Some(None) => None,
        _ => return node_failed(ok_t, "after: wants option<u64>".to_string()),
    };
    let found = NODE.with_mut(|n| {
        let w = n.watches.get_mut(&watch_id)?;
        w.told = false;
        let after = after.unwrap_or(w.since) as usize;
        let mut unread = n.log.iter().enumerate().skip(after).filter(|(_, c)| wants(w, c));
        let entries: Vec<Value> = unread.by_ref().take(MAX_NEWS).map(|(i, c)| stored_value(i as u64 + 1, c)).collect();
        Some((entries, unread.next().is_some()))
    });
    let Some((entries, more)) = found else {
        return err(ok_t, "node-error", "no-such-watch", 1, vec![Value::String(watch_id)]);
    };
    if more {
        tell(&watch_id);
    }
    ok(ok_t, "node-error", page(entries, more))
}

#[export(name = "ntwk:core/ntwk-node.unwatch")]
fn unwatch(watch_id: String) -> Value {
    let gone = NODE.with_mut(|n| n.watches.remove(&watch_id).is_some());
    if gone {
        ok(ValueType::Tuple(vec![]), "node-error", unit())
    } else {
        err(ValueType::Tuple(vec![]), "node-error", "no-such-watch", 1, vec![Value::String(watch_id)])
    }
}

/// The newest position (0: nothing stored yet)
#[export(name = "ntwk:core/ntwk-node.head")]
fn head() -> Value {
    Value::U64(NODE.with(|n| n.log.len() as u64))
}

/// The node's own key: what its producers sign with, and what proves it to peers. The node never
/// signs: a caller does, through the keys handler, if it's granted this name
#[export(name = "ntwk:core/ntwk-node.key")]
fn key() -> Value {
    let ok_t = ValueType::Record("node-key".to_string());
    match NODE.with(|n| n.key.clone()) {
        Ok(k) => ok(
            ok_t,
            "node-error",
            Value::Record { type_name: "node-key".to_string(), fields: vec![("name".to_string(), s(&k.name)), ("key".to_string(), s(&k.key))] },
        ),
        Err(why) => node_failed(ok_t, why),
    }
}
