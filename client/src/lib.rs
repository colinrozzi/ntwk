//! ntwk-client: an app's client of its node, as a packr package. See client.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use sha2::{Digest, Sha256};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "client.pact");

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/keys", name = "key-new")]
fn key_new(name: String) -> Result<String, String>;
#[import(module = "theater:simple/keys", name = "public")]
fn key_public(name: String) -> Result<String, String>;
#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;

static NODE: StateCell<String> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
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

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(b.len() * 2);
    for x in b {
        out.push(D[(x >> 4) as usize] as char);
        out.push(D[(x & 15) as usize] as char);
    }
    out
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

fn is_id(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ── the node ────────────────────────────────────────────────────────────────

/// A variant error arrives over rpc as its debug text: this makes it `case: detail` again
fn readable(m: &str) -> String {
    let m = m.replace('\\', "");
    let Some(at) = m.find("case_name: \"") else { return m };
    let rest = &m[at + 12..];
    let case = &rest[..rest.find('"').unwrap_or(rest.len())];
    match rest.find("String(\"") {
        Some(p) => {
            let d = &rest[p + 8..];
            format!("{}: {}", case, &d[..d.find("\")").unwrap_or(d.len())])
        }
        None => case.to_string(),
    }
}

fn node(f: &str, args: Vec<Value>) -> Result<Value, String> {
    if !NODE.is_set() {
        return Err("ntwk-client: no node yet (call node.use)".to_string());
    }
    let id = NODE.with(|n| n.clone());
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(id, format!("ntwk:core/ntwk-node.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(format!(
            "{}: {}",
            f,
            match *e {
                Value::String(m) => readable(&m),
                other => readable(&format!("{:?}", other)),
            }
        )),
        other => Err(format!("{}: {:?}", f, other)),
    }
}

fn admit_file(file: &[u8]) -> Result<String, String> {
    if file.len() < 64 {
        return Err("admit: too short to be an event file".to_string());
    }
    let ev = rec("signed-event", vec![("sig", bytes(&file[..64])), ("text", bytes(&file[64..]))]);
    let admitted = node("admit", vec![ev])?;
    match field(&admitted, "core").and_then(|c| field(c, "id")) {
        Some(Value::String(id)) => Ok(id.clone()),
        _ => Err("admit: no id".to_string()),
    }
}

/// The ids' files, for the ones the node holds
fn files(ids: &[String]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for batch in ids.chunks(64) {
        let Value::List { items, .. } = node("get", vec![strings(batch)])? else { return Err("get: not a list".to_string()) };
        for (id, item) in batch.iter().zip(items.iter()) {
            if let Value::Option { value: Some(ev), .. } = item {
                if let (Some(mut sig), Some(text)) = (field(ev, "sig").and_then(as_bytes), field(ev, "text").and_then(as_bytes)) {
                    sig.extend_from_slice(&text);
                    out.push((id.clone(), sig));
                }
            }
        }
    }
    Ok(out)
}

// ── events ──────────────────────────────────────────────────────────────────

struct Event {
    id: String,
    author: String,
    sm: String,
    genesis: bool,
    parents: Vec<String>,
    body: Vec<u8>,
}

fn read(text: &[u8]) -> Result<Event, String> {
    let id = hex(&Sha256::digest(text));
    let (mut author, mut sm, mut parents) = (None, None, Vec::new());
    let mut rest = text;
    let mut first = true;
    loop {
        let end = rest.iter().position(|&b| b == b'\n').ok_or("an event without a body")?;
        let line = core::str::from_utf8(&rest[..end]).map_err(|_| "a core line that isn't text")?;
        rest = &rest[end + 1..];
        if first {
            if line != "ntwk 1" {
                return Err("not an ntwk 1 event".to_string());
            }
            first = false;
        } else if let Some(a) = line.strip_prefix("author ") {
            author = Some(a.to_string());
        } else if let Some(m) = line.strip_prefix("sm ") {
            sm = Some(m.to_string());
        } else if let Some(p) = line.strip_prefix("parent ") {
            parents.push(p.to_string());
        } else if let Some(n) = line.strip_prefix("body ") {
            let n: usize = n.parse().map_err(|_| "a bad body length")?;
            if rest.len() != n {
                return Err("a body of the wrong length".to_string());
            }
            let genesis = sm.is_none();
            return Ok(Event { sm: sm.unwrap_or_else(|| id.clone()), id, author: author.ok_or("no author")?, genesis, parents, body: rest.to_vec() });
        } else {
            return Err(format!("an unknown core line: {}", line));
        }
    }
}

fn event_value(e: Event) -> Value {
    rec(
        "event",
        vec![
            ("id", s(&e.id)),
            ("author", s(&e.author)),
            ("sm", s(&e.sm)),
            ("genesis", Value::Bool(e.genesis)),
            ("parents", strings(&e.parents)),
            ("body", bytes(&e.body)),
        ],
    )
}

fn files_value(f: Vec<(String, Vec<u8>)>) -> Value {
    Value::List { elem_type: ValueType::Record("event-file".to_string()), items: f.into_iter().map(|(id, file)| rec("event-file", vec![("id", s(&id)), ("file", bytes(&file))])).collect() }
}

fn key_of(name: &str) -> Result<String, String> {
    match key_public(name.to_string()) {
        Ok(k) => Ok(k),
        // another actor sharing the key folder may make it first
        Err(_) => key_new(name.to_string()).or_else(|_| key_public(name.to_string())).map_err(|e| format!("making key {}: {}", name, e)),
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "ntwk:client/node.use")]
fn use_node(id: String) -> Value {
    NODE.set(id);
    unit(Ok(()))
}

#[export(name = "ntwk:client/node.key")]
fn key(name: String) -> Value {
    string(key_of(&name))
}

#[export(name = "ntwk:client/node.publish")]
fn publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Value {
    let sm = match sm {
        Value::Option { value: Some(v), .. } => match *v {
            Value::String(x) => Some(x),
            _ => None,
        },
        _ => None,
    };
    string((|| {
        let mut text = format!("ntwk 1\nauthor {}\n", key_of(&key)?).into_bytes();
        if let Some(sm) = &sm {
            if !is_id(sm) {
                return Err("publish: sm isn't an id".to_string());
            }
            text.extend_from_slice(format!("sm {}\n", sm).as_bytes());
        }
        for p in &parents {
            if !is_id(p) {
                return Err("publish: a parent isn't an id".to_string());
            }
            text.extend_from_slice(format!("parent {}\n", p).as_bytes());
        }
        text.extend_from_slice(format!("body {}\n", body.len()).as_bytes());
        text.extend_from_slice(&body);
        let id = hex(&Sha256::digest(&text));
        let sig = key_sign(key.clone(), id.as_bytes().to_vec()).map_err(|e| format!("signing: {}", e))?;
        let mut file = unhex(&sig).filter(|b| b.len() == 64).ok_or("signing: not a 64-byte signature")?;
        file.extend_from_slice(&text);
        admit_file(&file)
    })())
}

#[export(name = "ntwk:client/node.admit")]
fn admit(file: Vec<u8>) -> Value {
    string(admit_file(&file))
}

#[export(name = "ntwk:client/node.files")]
fn files_export(ids: Vec<String>) -> Value {
    answer(files(&ids).map(files_value), ValueType::List(Box::new(ValueType::Record("event-file".to_string()))))
}

#[export(name = "ntwk:client/node.events")]
fn events(ids: Vec<String>) -> Value {
    let r = files(&ids).map(|fs| {
        let items = fs.into_iter().filter_map(|(_, f)| read(&f[64..]).ok()).map(event_value).collect();
        Value::List { elem_type: ValueType::Record("event".to_string()), items }
    });
    answer(r, ValueType::List(Box::new(ValueType::Record("event".to_string()))))
}

#[export(name = "ntwk:client/node.watch")]
fn watch(watcher: String, sms: Value, since: Value) -> Value {
    // passed through to the node as they came
    string(node("watch", vec![s(&watcher), sms, since]).and_then(|v| match v {
        Value::String(w) => Ok(w),
        other => Err(format!("watch: {:?}", other)),
    }))
}

#[export(name = "ntwk:client/node.unwatch")]
fn unwatch(watch: String) -> Value {
    unit(node("unwatch", vec![s(&watch)]).map(|_| ()))
}

#[export(name = "ntwk:client/events.read")]
fn read_export(text: Vec<u8>) -> Value {
    answer(read(&text).map(event_value), ValueType::Record("event".to_string()))
}

#[export(name = "ntwk:client/events.notification")]
fn notification(message: Vec<u8>) -> Value {
    let none = Value::Option { inner_type: ValueType::Record("notification".to_string()), value: None };
    let Ok(text) = core::str::from_utf8(&message) else { return none };
    let mut lines = text.lines();
    let Some(watch) = lines.next().and_then(|l| l.strip_prefix("ntwk-stored ")) else { return none };
    // `<pos> <id> <sm|-> <author> <parent,...|->`
    let stored: Vec<Value> = lines
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            let [pos, id, sm, author, parents] = f.as_slice() else { return None };
            let parents: Vec<String> = if *parents == "-" { Vec::new() } else { parents.split(',').map(|p| p.to_string()).collect() };
            Some(rec(
                "stored",
                vec![
                    ("pos", Value::U64(pos.parse().ok()?)),
                    ("id", s(id)),
                    ("sm", s(if *sm == "-" { id } else { sm })),
                    ("author", s(author)),
                    ("parents", strings(&parents)),
                ],
            ))
        })
        .collect();
    let n = rec("notification", vec![("watch", s(watch)), ("stored", Value::List { elem_type: ValueType::Record("stored".to_string()), items: stored })]);
    Value::Option { inner_type: ValueType::Record("notification".to_string()), value: Some(Box::new(n)) }
}
