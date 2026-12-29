//! Passes calls on to the packages this is composed with: see actor.pact.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value};

packr_guest::setup_guest!();

pack_types!(file = "actor.pact");

#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Value;
#[import(module = "ntwk:client/node", name = "admit")]
fn node_admit(file: Vec<u8>) -> Value;
#[import(module = "ntwk:client/identity", name = "node-key")]
fn node_key() -> Value;
#[import(module = "ntwk:accepting/output", name = "accept")]
fn accept(input: String, rules: String, events: Value) -> Value;
#[import(module = "ntwk:accepting/output", name = "id")]
fn id(input: String, rules: String) -> Value;
#[import(module = "ntwk:accepting/output", name = "accepted")]
fn accepted(input: String, rules: String) -> Value;
#[import(module = "ntwk:quorum/rule", name = "named")]
fn named(body: Vec<u8>) -> Value;
#[import(module = "ntwk:quorum/rule", name = "outputs")]
fn outputs(input: String, rules: String) -> Value;
#[import(module = "ntwk:quorum/rule", name = "final")]
fn finals(input: String, rules: String) -> Value;
#[import(module = "ntwk:quorum/rule", name = "write")]
fn write(input: String, rules: String) -> Value;

fn bytes(v: Value) -> Vec<u8> {
    match v {
        Value::List { items, .. } => items.into_iter().filter_map(|b| if let Value::U8(b) = b { Some(b) } else { None }).collect(),
        _ => Vec::new(),
    }
}

#[export(name = "test:actor/all.call")]
fn call(function: String, args: Value) -> Value {
    let Value::Tuple(args) = args else { return Value::String("args: a tuple".into()) };
    let mut args = args.into_iter();
    let mut next = || args.next().unwrap_or(Value::Bool(false));
    let mut two = || match (next(), next()) {
        (Value::String(a), Value::String(b)) => (a, b),
        other => panic!("{function}: {other:?}"),
    };
    match function.as_str() {
        "node.use" => match next() {
            Value::String(n) => node_use(n),
            other => other,
        },
        "node.admit" => node_admit(bytes(next())),
        "identity.node-key" => node_key(),
        "output.accept" => {
            let (input, rules) = two();
            accept(input, rules, next())
        }
        "output.id" => { let (i, r) = two(); id(i, r) }
        "output.accepted" => { let (i, r) = two(); accepted(i, r) }
        "rule.named" => named(bytes(next())),
        "rule.outputs" => { let (i, r) = two(); outputs(i, r) }
        "rule.final" => { let (i, r) = two(); finals(i, r) }
        "rule.write" => { let (i, r) = two(); write(i, r) }
        _ => Value::String(format!("no function {function}")),
    }
}
