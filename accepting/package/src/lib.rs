//! ntwk-accepting as a packr package: writes accepting ntwks to a node, through ntwk-client. See accepting.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_accepting::{accept, accepted, accepting};
use ntwk_event::{id_of, parse, Event};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "accepting.pact");

#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/identity", name = "node-key")]
fn node_key() -> Value;
#[import(module = "ntwk:client/store", name = "list")]
fn store_list(ntwk: String, after: u64) -> Value;
#[import(module = "ntwk:client/store", name = "has")]
fn store_has(ids: Vec<String>) -> Value;

// ── values ──────────────────────────────────────────────────────────────────

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    items(v).iter().map(|x| text(Some(x))).collect()
}

/// The ok of a result value
fn ok(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(text(Some(&e))),
        other => Err(format!("{:?}", other)),
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn list(r: Result<Vec<String>, String>) -> Value {
    answer(r.map(|l| Value::List { elem_type: ValueType::String, items: l.into_iter().map(Value::String).collect() }), ValueType::List(Box::new(ValueType::String)))
}

// ── the node, through ntwk-client ───────────────────────────────────────────

/// The node's own key: its name, and its public half as events name it
fn own_key() -> Result<(String, String), String> {
    let k = ok(node_key())?;
    Ok((text(field(&k, "name")), text(field(&k, "key"))))
}

/// The texts of the events the node holds, of these ids
fn read(ids: Vec<String>) -> Result<Vec<Vec<u8>>, String> {
    let files = ok(node_files(ids))?;
    let bytes = |f: &Value| items(field(f, "file")).iter().skip(64).filter_map(|b| if let Value::U8(b) = b { Some(*b) } else { None }).collect();
    Ok(items(Some(&files)).iter().map(bytes).collect())
}

/// A page of a ntwk's events after a position: their texts, the position of the last, and whether there are more
fn page(ntwk: &str, after: u64) -> Result<(Vec<Vec<u8>>, u64, bool), String> {
    let l = ok(store_list(ntwk.to_string(), after))?;
    let last = if let Some(Value::U64(last)) = field(&l, "last") { *last } else { after };
    Ok((read(texts(field(&l, "ids")))?, last, matches!(field(&l, "more"), Some(Value::Bool(true)))))
}

/// The events that this node's word in an output is about, each with the id of the event that says so. `of` reads
/// one. Anyone can write an event in any ntwk: only what this node signed is its word
fn said(output: &str, key: &str, of: fn(&Event) -> Option<String>) -> Result<Vec<(String, String)>, String> {
    let (mut found, mut after, mut more) = (Vec::new(), 0, true);
    while more {
        let texts;
        (texts, after, more) = page(output, after)?;
        for t in &texts {
            let e = parse(t).map_err(|r| r.to_string())?;
            if e.author == key {
                found.extend(of(&e).map(|event| (event, e.id.clone())));
            }
        }
    }
    Ok(found)
}

/// Have the node store an event with this text, signed with its own key
fn publish(key: &str, text: &[u8]) -> Result<(), String> {
    let e = parse(text).map_err(|r| r.to_string())?;
    let ntwk = Value::Option { inner_type: ValueType::String, value: e.ntwk.map(|n| Box::new(Value::String(n))) };
    node_publish(key.to_string(), ntwk, e.parents, e.body.to_vec()).map(|_| ())
}

// ── accepting ntwks ─────────────────────────────────────────────────────────

/// An accepting ntwk of this node's (../../README.md)
struct Output {
    id: String,
    /// the node's key: its name, and its public half
    key: (String, String),
    /// the events accepted, and their accepts
    accepts: BTreeMap<String, String>,
    /// events the node may lack, in order: their ids and texts
    unwritten: Vec<(String, Vec<u8>)>,
}

/// By the input and the rules
static OUTPUTS: StateCell<BTreeMap<(String, String), Output>> = StateCell::new();

/// This node's accepting ntwk of this input by these rules, which follows from those: so it needn't be
/// written to have an id
fn with_output<T>(input: &str, rules: &str, f: impl FnOnce(&mut Output) -> T) -> Result<T, String> {
    if !OUTPUTS.is_set() {
        OUTPUTS.set(BTreeMap::new());
    }
    let of = (input.to_string(), rules.to_string());
    if !OUTPUTS.with(|o| o.contains_key(&of)) {
        // the node's key is the same as long as it runs, and this asks it once for all of them
        let key = match OUTPUTS.with(|o| o.values().next().map(|o| o.key.clone())) {
            Some(key) => key,
            None => own_key()?,
        };
        let genesis = accepting(&key.1, input, rules).map_err(|r| r.to_string())?;
        let id = id_of(&genesis);
        OUTPUTS.with_mut(|o| o.insert(of.clone(), Output { id: id.clone(), key, accepts: BTreeMap::new(), unwritten: vec![(id, genesis)] }));
    }
    Ok(OUTPUTS.with_mut(|o| f(o.get_mut(&of).unwrap())))
}

impl Output {
    /// Work out the accept of an event, to be written
    fn accept(&mut self, event: &str, follows: &[String]) -> Result<(), String> {
        if self.accepts.contains_key(event) {
            return Ok(());
        }
        let after = follows.iter().map(|f| self.accepts.get(f).cloned().ok_or_else(|| format!("{} follows {}, which wasn't accepted", event, f)));
        let text = accept(&self.key.1, &self.id, event, &after.collect::<Result<Vec<_>, _>>()?).map_err(|r| r.to_string())?;
        let id = id_of(&text);
        self.accepts.insert(event.to_string(), id.clone());
        self.unwritten.push((id, text));
        Ok(())
    }
}

/// Write what the node lacks of an output
fn write_output(input: &str, rules: &str) -> Result<(), String> {
    loop {
        let (key, batch) = with_output(input, rules, |o| (o.key.0.clone(), o.unwritten.iter().take(64).cloned().collect::<Vec<_>>()))?;
        if batch.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = batch.iter().map(|(id, _)| id.clone()).collect();
        let held = ok(store_has(ids))?;
        for ((_, text), held) in batch.iter().zip(items(Some(&held))) {
            if !matches!(held, Value::Bool(true)) {
                publish(&key, text)?;
            }
            with_output(input, rules, |o| o.unwritten.remove(0))?;
        }
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "ntwk:accepting/output.accept")]
fn accept_export(input: String, rules: String, events: Value) -> Value {
    string((|| {
        for e in items(Some(&events)) {
            with_output(&input, &rules, |o| o.accept(&text(field(e, "event")), &texts(field(e, "follows"))))??;
        }
        write_output(&input, &rules)?;
        with_output(&input, &rules, |o| o.id.clone())
    })().map_err(|e| format!("accepting: {}", e)))
}

#[export(name = "ntwk:accepting/output.id")]
fn id(input: String, rules: String) -> Value {
    string(with_output(&input, &rules, |o| o.id.clone()).map_err(|e| format!("accepting: {}", e)))
}

#[export(name = "ntwk:accepting/output.accepted")]
fn accepted_export(input: String, rules: String) -> Value {
    let r = with_output(&input, &rules, |o| (o.id.clone(), o.key.1.clone())).and_then(|(output, key)| said(&output, &key, accepted));
    list(r.map(|s| s.into_iter().map(|(event, _)| event).collect()).map_err(|e| format!("accepting: {}", e)))
}
