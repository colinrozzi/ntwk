//! Connects to one peer for the actor that syncs, so that waiting for it holds up nothing else.
//!
//! An actor handles one call at a time, and Theater's `tcp.connect` waits for the peer: 10 s for an address
//! that doesn't answer. The actor that drives an app's connections would keep every other peer, and its
//! callers, waiting that long. So it has a dialer connect, one per peer, and is only told what came of it.
//! See dialer.pact.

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

pack_types!(file = "dialer.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/lifecycle", name = "link")]
fn link(subject: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "connect")]
fn tcp_connect(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "transfer-async")]
fn tcp_transfer(conn: String, to: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

/// Who it connects for, once asked
static ASKER: StateCell<String> = StateCell::new();

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    let value = match r {
        Ok(v) => Ok(Box::new(v)),
        Err(e) => Err(Box::new(Value::String(e))),
    };
    Value::Result { ok_type, err_type: ValueType::String, value }
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("ntwk-dialer: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

/// Connect, and give the connection to who asked
fn dial(address: &str, asker: &str) -> Result<String, String> {
    let conn = tcp_connect(address.to_string())?;
    if let Err(e) = tcp_transfer(conn.clone(), asker.to_string()) {
        let _ = tcp_close(conn);
        return Err(e);
    }
    Ok(conn)
}

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(register())
}

#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    unit((|| {
        let ask = String::from_utf8(message).map_err(|e| e.to_string())?;
        let (asker, address) = ask.split_once(' ').ok_or_else(|| format!("not `<actor id> <address>`: {}", ask))?;
        if !ASKER.is_set() {
            // its spawner's end doesn't end it otherwise
            link(asker.to_string())?;
            ASKER.set(asker.to_string());
        }
        let conn = answer(dial(address, asker).map(Value::String), ValueType::String);
        let none = Value::Option { inner_type: ValueType::U64, value: None };
        match rpc_call(asker.to_string(), "ntwk:sync/dialing.dialed".to_string(), Value::Tuple(vec![Value::String(address.to_string()), conn]), none) {
            Value::Result { value: Err(e), .. } => Err(format!("telling {}: {:?}", asker, e)),
            _ => Ok(()),
        }
    })())
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    let bytes = ValueType::List(Box::new(ValueType::U8));
    answer(Ok(Value::Option { inner_type: bytes.clone(), value: None }), ValueType::Option(Box::new(bytes)))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let none = Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None };
    let refuse = Value::Record { type_name: "channel-accept".to_string(), fields: vec![("accepted".to_string(), Value::Bool(false)), ("message".to_string(), none)] };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Vec<u8>) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit(Ok(()))
}
