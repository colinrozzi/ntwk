//! ntwk-causal as a packr package: causal delivery (../src/lib.rs) behind the pact interface
//! `ntwk:causal/delivery`, for any number of ntwks. See causal.pact.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_causal::{Causal, Event, Place};
use packr_guest::{export, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "causal.pact");

/// By ntwk
static CAUSAL: StateCell<BTreeMap<String, Causal>> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn list(t: &str, items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record(t.to_string()), items }
}

fn strings<'a>(v: impl IntoIterator<Item = &'a str>) -> Value {
    Value::List { elem_type: ValueType::String, items: v.into_iter().map(s).collect() }
}

fn places<'a>(v: impl IntoIterator<Item = &'a Place>) -> Value {
    list("place", v.into_iter().map(|p| rec("place", vec![("depth", Value::U32(p.depth)), ("id", s(&p.id))])).collect())
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(x) => Some(x.clone()),
        _ => None,
    }
}

fn texts(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::List { items, .. } => items.iter().map(text).collect(),
        _ => None,
    }
}

fn some(v: &Value) -> Option<&Value> {
    match v {
        Value::Option { value, .. } => value.as_deref(),
        _ => None,
    }
}

fn event(v: &Value) -> Option<Event> {
    Some(Event {
        id: text(field(v, "id")?)?,
        ntwk: text(field(v, "ntwk")?)?,
        parents: texts(field(v, "parents")?)?,
        waits_for: some(field(v, "waits-for")?).and_then(texts),
    })
}

fn place(v: &Value) -> Option<Place> {
    match field(v, "depth")? {
        Value::U32(depth) => Some(Place { depth: *depth, id: text(field(v, "id")?)? }),
        _ => None,
    }
}

/// What it knows of a ntwk: nothing, of one it was given no events for
fn of(ntwk: &str, f: impl FnOnce(&Causal) -> Value) -> Value {
    if CAUSAL.is_set() {
        CAUSAL.with(|all| match all.get(ntwk) {
            Some(c) => f(c),
            None => f(&Causal::new(ntwk)),
        })
    } else {
        f(&Causal::new(ntwk))
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "ntwk:causal/delivery.take")]
fn take(ntwk: String, events: Value) -> Value {
    let events: Vec<Event> = match &events {
        Value::List { items, .. } => items.iter().filter_map(event).collect(),
        _ => Vec::new(),
    };
    if !CAUSAL.is_set() {
        CAUSAL.set(BTreeMap::new());
    }
    let new = CAUSAL.with_mut(|all| all.entry(ntwk.clone()).or_insert_with(|| Causal::new(&ntwk)).take(events));
    places(&new)
}

#[export(name = "ntwk:causal/delivery.delivered")]
fn delivered(ntwk: String, start: Value) -> Value {
    let start = some(&start).and_then(place);
    of(&ntwk, |c| places(c.delivered(start.as_ref())))
}

#[export(name = "ntwk:causal/delivery.heads")]
fn heads(ntwk: String) -> Value {
    of(&ntwk, |c| strings(c.heads()))
}

#[export(name = "ntwk:causal/delivery.waiting")]
fn waiting(ntwk: String) -> Value {
    of(&ntwk, |c| {
        let items = c.waiting().into_iter().map(|(id, parents)| rec("waiting", vec![("id", s(id)), ("parents", strings(parents))])).collect();
        list("waiting", items)
    })
}

#[export(name = "ntwk:causal/delivery.missing")]
fn missing(ntwk: String) -> Value {
    of(&ntwk, |c| strings(c.missing()))
}
