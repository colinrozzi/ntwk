//! ntwk's node (docs/CORE.md 3.8): a store of signed events that tells its clients when it grows.
//!
//! It checks what it is given (the text parses as an `ntwk 1` event, its id is the sha256 of the
//! text, its signature is its author's over that id) and keeps it. It reads only an event's core
//! (`author`, `sm`, `parent`s), never its body. Every stored event gets the next position in the
//! node's local log; `list` and `watch` resume from a position.
//!
//! On disk, under the filesystem handler's root:
//!   events/<id>   the signature (64 bytes), then the text
//!   log           one line per stored event, in order: `<id> <sm|-> <author> <parent,...|->`
//!
//! The log is read back into memory at start. Grants (docs/CORE.md 7, question 6) aren't here yet:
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
use packr_guest::{export, import, pack_types, Value, ValueType};
use sha2::{Digest, Sha256};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "node.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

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
/// The most events one notification message carries
const MAX_BATCH: usize = 64;

// ── the node's state ────────────────────────────────────────────────────────

/// An event's core: what the node reads of it
#[derive(Clone)]
struct Core {
    id: String,
    author: String,
    sm: Option<String>,
    parents: Vec<String>,
}

impl Core {
    /// The state machine it is listed and watched under: its `sm`, or, for a genesis, its own id
    fn machine(&self) -> &str {
        self.sm.as_deref().unwrap_or(&self.id)
    }
}

struct Watch {
    watcher: String,
    sms: Option<BTreeSet<String>>,
}

struct Node {
    /// the local log: entry i has position i + 1
    log: Vec<Core>,
    by_id: BTreeMap<String, u64>,
    by_machine: BTreeMap<String, Vec<u64>>,
    watches: BTreeMap<String, Watch>,
    next_watch: u64,
}

impl Node {
    fn record(&mut self, core: Core) -> u64 {
        let pos = self.log.len() as u64 + 1;
        self.by_id.insert(core.id.clone(), pos);
        self.by_machine.entry(core.machine().to_string()).or_default().push(pos);
        self.log.push(core);
        pos
    }

    fn core_at(&self, pos: u64) -> &Core {
        &self.log[(pos - 1) as usize]
    }
}

static NODE: StateCell<Node> = StateCell::new();

// ── hex and the event's core ────────────────────────────────────────────────

fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn unhex32(s: &str) -> Option<[u8; 32]> {
    if !is_id(s) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
        let n = |c: u8| if c.is_ascii_digit() { c - b'0' } else { c - b'a' + 10 };
        out[i] = n(chunk[0]) << 4 | n(chunk[1]);
    }
    Some(out)
}

/// Parse an event's core from its text:
///
/// ```text
/// ntwk 1
/// author <64 hex>
/// sm <64 hex>          absent on a genesis
/// parent <64 hex>      zero or more
/// body <len>
/// <len bytes>
/// ```
fn parse(text: &[u8], id: String) -> Result<Core, String> {
    let mut rest = text;
    let mut line_no = 0;
    let mut next = |rest: &mut &[u8]| -> Result<String, String> {
        line_no += 1;
        let end = rest.iter().position(|&b| b == b'\n').ok_or(format!("line {}: no LF", line_no))?;
        let line = core::str::from_utf8(&rest[..end]).map_err(|_| format!("line {}: not UTF-8", line_no))?;
        *rest = &rest[end + 1..];
        Ok(line.to_string())
    };
    if next(&mut rest)? != "ntwk 1" {
        return Err("line 1: wants `ntwk 1`".to_string());
    }
    let author = next(&mut rest)?;
    let author = author.strip_prefix("author ").filter(|a| is_id(a)).ok_or("line 2: wants `author <64 hex>`")?.to_string();
    let mut sm = None;
    let mut parents = Vec::new();
    loop {
        let line = next(&mut rest)?;
        if let Some(v) = line.strip_prefix("sm ") {
            if sm.is_some() || !parents.is_empty() || !is_id(v) {
                return Err(format!("`{}`: one `sm <64 hex>`, before the parents", line));
            }
            sm = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("parent ") {
            if !is_id(v) {
                return Err(format!("`{}`: wants `parent <64 hex>`", line));
            }
            parents.push(v.to_string());
        } else if let Some(v) = line.strip_prefix("body ") {
            let len: usize = v.parse().map_err(|_| format!("`{}`: wants `body <len>`", line))?;
            if v.starts_with('0') && v != "0" || len != rest.len() {
                return Err(format!("body says {} bytes, {} follow", v, rest.len()));
            }
            return Ok(Core { id, author, sm, parents });
        } else {
            return Err(format!("`{}`: wants sm, parent or body", line));
        }
    }
}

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
            ("author".to_string(), s(&c.author)),
            ("sm".to_string(), Value::Option { inner_type: ValueType::String, value: c.sm.as_deref().map(|x| Box::new(s(x))) }),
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
    format!("{} {} {} {}\n", c.id, c.sm.as_deref().unwrap_or("-"), c.author, parents)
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
        if f.len() != 4 || !is_id(f[0]) || !is_id(f[2]) {
            return Err(format!("log line {}: malformed", i + 1));
        }
        out.push(Core {
            id: f[0].to_string(),
            sm: if f[1] == "-" { None } else { Some(f[1].to_string()) },
            author: f[2].to_string(),
            parents: if f[3] == "-" { Vec::new() } else { f[3].split(',').map(|p| p.to_string()).collect() },
        });
    }
    Ok(out)
}

// ── notifications ───────────────────────────────────────────────────────────

/// One message to a watcher: `ntwk-stored <watch-id>`, then a line per event:
/// `<pos> <id> <sm|-> <author> <parent,...|->`
fn notify(watch_id: &str, watcher: &str, entries: &[(u64, Core)]) {
    for batch in entries.chunks(MAX_BATCH) {
        let mut msg = format!("ntwk-stored {}\n", watch_id);
        for (pos, c) in batch {
            msg.push_str(&format!("{} {}", pos, log_line(c)));
        }
        if let Err(e) = send(watcher.to_string(), msg.into_bytes()) {
            log(format!("ntwk-node: watch {}: send to {} failed: {}", watch_id, watcher, e));
        }
    }
}

fn wants(w: &Watch, c: &Core) -> bool {
    w.sms.as_ref().map_or(true, |sms| sms.contains(c.machine()))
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
    let mut node = Node { log: Vec::new(), by_id: BTreeMap::new(), by_machine: BTreeMap::new(), watches: BTreeMap::new(), next_watch: 1 };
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

/// Check an event and store it: its text parses, its id is the sha256 of the text, its signature
/// is its author's over that id (64 ASCII hex bytes, strict). Its parents needn't be held.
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
    let id = hex(&Sha256::digest(&text));

    // a repeat is a no-op that succeeds
    if let Some(pos) = NODE.with(|n| n.by_id.get(&id).copied()) {
        let core = NODE.with(|n| n.core_at(pos).clone());
        return ok(ok_t, "admit-error", admitted(&core, false, pos));
    }

    let core = match parse(&text, id.clone()) {
        Ok(c) => c,
        Err(e) => return bad(e),
    };
    let Ok(sig) = <[u8; 64]>::try_from(sig.as_slice()) else {
        return err(ok_t, "admit-error", "bad-signature", 1, vec![]);
    };
    let verified = unhex32(&core.author)
        .and_then(|k| VerifyingKey::from_bytes(&k).ok())
        .map_or(false, |k| k.verify_strict(id.as_bytes(), &Signature::from_bytes(&sig)).is_ok());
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

    let targets: Vec<(String, String)> =
        NODE.with(|n| n.watches.iter().filter(|(_, w)| wants(w, &core)).map(|(id, w)| (id.clone(), w.watcher.clone())).collect());
    for (watch_id, watcher) in targets {
        notify(&watch_id, &watcher, &[(pos, core.clone())]);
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

/// The events held in a state machine, in the order stored, after a position, at most `limit`
#[export(name = "ntwk:core/ntwk-node.list")]
fn list(sm: String, after: Value, limit: u32) -> Value {
    let ok_t = ValueType::Record("page".to_string());
    let after = match as_opt(&after) {
        Some(Some(Value::U64(p))) => *p,
        Some(None) => 0,
        _ => return node_failed(ok_t, "after: wants option<u64>".to_string()),
    };
    let limit = (limit as usize).clamp(1, MAX_PAGE);
    let (entries, more) = NODE.with(|n| {
        let positions = n.by_machine.get(&sm).map(|v| v.as_slice()).unwrap_or(&[]);
        let start = positions.partition_point(|&p| p <= after);
        let take = &positions[start..(start + limit).min(positions.len())];
        let entries: Vec<Value> = take.iter().map(|&p| stored_value(p, n.core_at(p))).collect();
        (entries, start + take.len() < positions.len())
    });
    ok(
        ok_t,
        "node-error",
        Value::Record {
            type_name: "page".to_string(),
            fields: vec![
                ("entries".to_string(), Value::List { elem_type: ValueType::Record("stored".to_string()), items: entries }),
                ("more".to_string(), Value::Bool(more)),
            ],
        },
    )
}

/// From now on, send `watcher` a message for each event stored in these state machines (none:
/// every one); with `since`, first every one stored after that position. Answers the watch's id.
#[export(name = "ntwk:core/ntwk-node.watch")]
fn watch(watcher: String, sms: Value, since: Value) -> Value {
    let ok_t = ValueType::String;
    let sms = match as_opt(&sms) {
        Some(None) => None,
        Some(Some(v)) => match as_strings(v) {
            Some(list) => Some(list.into_iter().collect::<BTreeSet<String>>()),
            None => return node_failed(ok_t, "sms: wants option<list<string>>".to_string()),
        },
        None => return node_failed(ok_t, "sms: wants option<list<string>>".to_string()),
    };
    let since = match as_opt(&since) {
        Some(Some(Value::U64(p))) => Some(*p),
        Some(None) => None,
        _ => return node_failed(ok_t, "since: wants option<u64>".to_string()),
    };
    let w = Watch { watcher: watcher.clone(), sms };
    let (watch_id, backlog) = NODE.with_mut(|n| {
        let watch_id = format!("w{}", n.next_watch);
        n.next_watch += 1;
        let backlog: Vec<(u64, Core)> = match since {
            Some(p) => n.log.iter().enumerate().skip(p as usize).filter(|(_, c)| wants(&w, c)).map(|(i, c)| (i as u64 + 1, c.clone())).collect(),
            None => Vec::new(),
        };
        n.watches.insert(watch_id.clone(), w);
        (watch_id, backlog)
    });
    if !backlog.is_empty() {
        notify(&watch_id, &watcher, &backlog);
    }
    ok(ok_t, "node-error", Value::String(watch_id))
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
