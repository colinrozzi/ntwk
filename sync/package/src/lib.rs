//! ntwk-sync as a pack: the protocol (../src/lib.rs) behind the pact interface
//! `ntwk:sync/protocol`, its App the imported interface `ntwk:sync/app`. See sync.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_sync::{App, Out, Sync};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "sync.pact");

#[import(module = "ntwk:sync/app", name = "key")]
fn app_key() -> String;
#[import(module = "ntwk:sync/app", name = "sign")]
fn app_sign(data: Vec<u8>) -> Result<Vec<u8>, String>;
#[import(module = "ntwk:sync/app", name = "nonce")]
fn app_nonce() -> String;
#[import(module = "ntwk:sync/app", name = "random")]
fn app_random() -> Result<Vec<u8>, String>;
#[import(module = "ntwk:sync/app", name = "knows")]
fn app_knows(key: String) -> bool;
#[import(module = "ntwk:sync/app", name = "offer")]
fn app_offer(key: String) -> Vec<String>;
#[import(module = "ntwk:sync/app", name = "take-up")]
fn app_take_up(key: String, scope: String) -> bool;
#[import(module = "ntwk:sync/app", name = "ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String>;
#[import(module = "ntwk:sync/app", name = "fingerprints")]
fn app_fingerprints(scope: String, prefixes: Vec<String>) -> Value;
#[import(module = "ntwk:sync/app", name = "in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String>;
#[import(module = "ntwk:sync/app", name = "scopes-of")]
fn app_scopes_of(text: Value) -> Vec<String>;
#[import(module = "ntwk:sync/app", name = "get")]
fn app_get(ids: Vec<String>) -> Value;
#[import(module = "ntwk:sync/app", name = "admit")]
fn app_admit(file: Value) -> Result<String, String>;

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn as_bytes(v: &Value) -> Option<Vec<u8>> {
    v.as_bytes().map(|b| b.into_owned())
}

fn items(v: Value) -> Vec<Value> {
    match v {
        Value::List { items, .. } => items,
        _ => Vec::new(),
    }
}

/// The app this package was linked into, through its imports
struct Linked;

impl App for Linked {
    fn key(&self) -> String {
        app_key()
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        let sig = app_sign(data.to_vec())?;
        <[u8; 64]>::try_from(sig.as_slice()).map_err(|_| "sign: not 64 bytes".to_string())
    }
    fn nonce(&mut self) -> String {
        app_nonce()
    }
    fn random(&mut self) -> Result<[u8; 32], String> {
        <[u8; 32]>::try_from(app_random()?.as_slice()).map_err(|_| "random: not 32 bytes".to_string())
    }
    fn knows(&self, key: &str) -> bool {
        app_knows(key.to_string())
    }
    fn offer(&self, key: &str) -> Vec<String> {
        app_offer(key.to_string())
    }
    fn take_up(&mut self, key: &str, scope: &str) -> bool {
        app_take_up(key.to_string(), scope.to_string())
    }
    fn ids(&self, scope: &str, prefix: &str) -> Vec<String> {
        app_ids(scope.to_string(), prefix.to_string())
    }
    fn fingerprints(&self, scope: &str, prefixes: &[String]) -> Vec<(String, usize)> {
        items(app_fingerprints(scope.to_string(), prefixes.to_vec()))
            .iter()
            .map(|f| {
                let sum = match field(f, "sum") {
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let count = match field(f, "count") {
                    Some(Value::U64(n)) => *n as usize,
                    _ => 0,
                };
                (sum, count)
            })
            .collect()
    }
    fn in_scopes(&self, scopes: &[String], ids: &[String]) -> Vec<String> {
        app_in_scopes(scopes.to_vec(), ids.to_vec())
    }
    fn scopes_of(&self, text: &[u8]) -> Vec<String> {
        app_scopes_of(Value::Bytes(text.to_vec()))
    }
    fn get(&mut self, ids: &[String]) -> Vec<(String, Vec<u8>)> {
        items(app_get(ids.to_vec()))
            .iter()
            .filter_map(|e| match (field(e, "id"), field(e, "file").and_then(as_bytes)) {
                (Some(Value::String(id)), Some(file)) => Some((id.clone(), file)),
                _ => None,
            })
            .collect()
    }
    fn admit(&mut self, file: &[u8]) -> Result<String, String> {
        app_admit(Value::Bytes(file.to_vec()))
    }
}

static SYNC: StateCell<Sync> = StateCell::new();

fn sync<R>(f: impl FnOnce(&mut Sync) -> R) -> R {
    if !SYNC.is_set() {
        SYNC.set(Sync::new());
    }
    SYNC.with_mut(f)
}

fn with(f: impl FnOnce(&mut Sync, &mut Linked) -> Out) -> Value {
    out(sync(|s| f(s, &mut Linked)))
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn list(t: &str, items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record(t.to_string()), items }
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn out(o: Out) -> Value {
    let send = o.send.into_iter().map(|(c, d)| rec("send", vec![("conn", s(&c)), ("data", Value::Bytes(d))])).collect();
    let close = o.close.into_iter().map(|(c, w)| rec("close", vec![("conn", s(&c)), ("why", s(&w))])).collect();
    let frames = o.frames.into_iter().map(|f| rec("frame", vec![("conn", s(&f.conn)), ("proved", Value::Bool(f.proved)), ("data", Value::Bytes(f.data))])).collect();
    rec("out", vec![("send", list("send", send)), ("close", list("close", close)), ("frames", list("frame", frames))])
}

#[export(name = "ntwk:sync/protocol.open")]
fn open(conn: String, initiator: bool, expect: Vec<String>) -> Value {
    with(|s, app| s.open(app, &conn, initiator, &expect))
}

#[export(name = "ntwk:sync/protocol.allow")]
fn allow(keys: Vec<String>) -> Value {
    out(sync(|s| s.allow(keys)))
}

#[export(name = "ntwk:sync/protocol.seal")]
fn seal(conn: String, data: Vec<u8>) -> Value {
    Value::Result {
        ok_type: ValueType::List(Box::new(ValueType::U8)),
        err_type: ValueType::String,
        value: sync(|s| s.seal(&conn, &data)).map(|b| Box::new(Value::Bytes(b))).map_err(|e| Box::new(Value::String(e))),
    }
}

#[export(name = "ntwk:sync/protocol.closed")]
fn closed(conn: String) -> bool {
    if SYNC.is_set() {
        SYNC.with_mut(|s| s.closed(&conn));
    }
    true
}

#[export(name = "ntwk:sync/protocol.receive")]
fn receive(conn: String, data: Vec<u8>) -> Value {
    with(|s, app| s.receive(app, &conn, &data))
}

#[export(name = "ntwk:sync/protocol.stored")]
fn stored(events: Value) -> Value {
    let events: Vec<(String, Vec<String>)> = items(events)
        .iter()
        .filter_map(|e| {
            let Some(Value::String(id)) = field(e, "id") else { return None };
            let scopes = match field(e, "scopes") {
                Some(Value::List { items, .. }) => items.iter().filter_map(|x| if let Value::String(s) = x { Some(s.clone()) } else { None }).collect(),
                _ => Vec::new(),
            };
            Some((id.clone(), scopes))
        })
        .collect();
    with(|s, app| s.stored(app, &events))
}

#[export(name = "ntwk:sync/protocol.refresh")]
fn refresh() -> Value {
    with(|s, app| s.refresh(app))
}

#[export(name = "ntwk:sync/protocol.peers")]
fn peers() -> Value {
    let ps = if SYNC.is_set() { SYNC.with(|s| s.peers()) } else { Vec::new() };
    let items = ps
        .into_iter()
        .map(|p| {
            rec(
                "peer",
                vec![
                    ("conn", s(&p.conn)),
                    ("key", Value::Option { inner_type: ValueType::String, value: p.key.map(|k| Box::new(s(&k))) }),
                    ("initiator", Value::Bool(p.initiator)),
                    ("scopes", strings(&p.scopes)),
                    ("encrypted", Value::Bool(p.encrypted)),
                ],
            )
        })
        .collect();
    list("peer", items)
}

#[export(name = "ntwk:sync/identity.vouch")]
fn vouch(file: Vec<u8>) -> Value {
    let r = sync(|s| s.vouch(file));
    Value::Result {
        ok_type: ValueType::Tuple(vec![]),
        err_type: ValueType::String,
        value: r.map(|_| Box::new(Value::Tuple(vec![]))).map_err(|e| Box::new(Value::String(e))),
    }
}
