//! ntwk-quorum as a packr package: reads the members' accepts from a node, through ntwk-client, and writes the
//! consensus ntwk. See quorum.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_accepting::accepting;
use ntwk_event::{id_of, parse, Event};
use ntwk_quorum::{members, quorum_rules, settle, settled, Quorum};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "quorum.pact");

#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/identity", name = "node-key")]
fn node_key() -> Value;
#[import(module = "ntwk:client/store", name = "list")]
fn store_list(ntwk: String, after: u64) -> Value;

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

// ── the quorum ──────────────────────────────────────────────────────────────

/// What the members of a ntwk have accepted by an app's rules, as far as it's been read
struct Agreed {
    quorum: Quorum,
    /// each member's output, and the position it's read up to
    read: Vec<(String, u64)>,
    /// final, and not answered yet
    unsaid: Vec<String>,
    /// once asked to write
    output: Option<Output>,
}

/// This node's consensus ntwk
struct Output {
    id: String,
    /// the node's key: its name, and its public half
    key: (String, String),
    /// the final events it accepts: once each, though more members may accept one later
    written: BTreeSet<String>,
}

/// By the input and the app's rules
static AGREED: StateCell<BTreeMap<(String, String), Agreed>> = StateCell::new();

/// What the members of a ntwk have accepted, as far as it's been read. Its genesis has to be here: it names them
fn with_agreed<T>(input: &str, rules: &str, f: impl FnOnce(&mut Agreed) -> T) -> Result<T, String> {
    if !AGREED.is_set() {
        AGREED.set(BTreeMap::new());
    }
    let of = (input.to_string(), rules.to_string());
    if !AGREED.with(|a| a.contains_key(&of)) {
        let genesis = read(vec![input.to_string()])?.pop().ok_or_else(|| format!("the genesis of {} isn't here", input))?;
        let names = parse(&genesis).and_then(|e| members(e.body)).map_err(|r| r.to_string())?.ok_or_else(|| format!("{} names no members", input))?;
        let quorum = Quorum::new(&names, input, rules).map_err(|r| r.to_string())?;
        let read = quorum.outputs().map(|o| (o.to_string(), 0)).collect();
        AGREED.with_mut(|a| a.insert(of.clone(), Agreed { quorum, read, unsaid: Vec::new(), output: None }));
    }
    Ok(AGREED.with_mut(|a| f(a.get_mut(&of).unwrap())))
}

/// Read what's new in the members' outputs. The position moves only once what's up to it was taken in
fn read_members(input: &str, rules: &str) -> Result<(), String> {
    for n in 0..with_agreed(input, rules, |a| a.read.len())? {
        let mut more = true;
        while more {
            let (output, after) = with_agreed(input, rules, |a| a.read[n].clone())?;
            let (texts, last);
            (texts, last, more) = page(&output, after)?;
            let events = texts.iter().map(|t| parse(t)).collect::<Result<Vec<_>, _>>().map_err(|r| r.to_string())?;
            with_agreed(input, rules, |a| {
                a.unsaid.extend(events.iter().filter_map(|e| a.quorum.take(e)));
                a.read[n].1 = last;
            })?;
        }
    }
    Ok(())
}

/// Write the consensus accepts the node lacks
fn write_agreed(input: &str, rules: &str) -> Result<String, String> {
    read_members(input, rules)?;
    if with_agreed(input, rules, |a| a.output.is_none())? {
        let key = own_key()?;
        let genesis = accepting(&key.1, input, &quorum_rules(rules)).map_err(|r| r.to_string())?;
        let id = id_of(&genesis);
        let written = said(&id, &key.1, settled)?.into_iter().map(|(event, _)| event).collect();
        publish(&key.0, &genesis)?;
        with_agreed(input, rules, |a| a.output = Some(Output { id, key, written }))?;
    }
    let (id, key, new) = with_agreed(input, rules, |a| {
        let o = a.output.as_ref().unwrap();
        let new: Vec<_> = a.quorum.finals().filter(|e| !o.written.contains(*e)).filter_map(|e| Some((e.clone(), a.quorum.proof(e)?))).collect();
        (o.id.clone(), o.key.clone(), new)
    })?;
    for (event, proof) in new {
        let text = settle(&key.1, &id, &event, &proof).map_err(|r| r.to_string())?;
        publish(&key.0, &text)?;
        with_agreed(input, rules, |a| a.output.as_mut().unwrap().written.insert(event))?;
    }
    Ok(id)
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "ntwk:quorum/rule.named")]
fn named(body: Vec<u8>) -> Value {
    let quorum = || ValueType::Record("quorum".to_string());
    let r = members(&body).map(|m| {
        let named = m.map(|m| {
            let keys = Value::List { elem_type: ValueType::String, items: m.nodes.into_iter().map(Value::String).collect() };
            Box::new(Value::Record { type_name: "quorum".to_string(), fields: vec![("threshold".to_string(), Value::U32(m.threshold as u32)), ("members".to_string(), keys)] })
        });
        Value::Option { inner_type: quorum(), value: named }
    });
    answer(r.map_err(|r| format!("quorum: {}", r)), ValueType::Option(Box::new(quorum())))
}

#[export(name = "ntwk:quorum/rule.outputs")]
fn outputs(input: String, rules: String) -> Value {
    list(with_agreed(&input, &rules, |a| a.quorum.outputs().map(|o| o.to_string()).collect()).map_err(|e| format!("quorum: {}", e)))
}

#[export(name = "ntwk:quorum/rule.final")]
fn finals(input: String, rules: String) -> Value {
    list(read_members(&input, &rules).and_then(|_| with_agreed(&input, &rules, |a| core::mem::take(&mut a.unsaid))).map_err(|e| format!("quorum: {}", e)))
}

#[export(name = "ntwk:quorum/rule.write")]
fn write(input: String, rules: String) -> Value {
    string(write_agreed(&input, &rules).map_err(|e| format!("quorum: {}", e)))
}
