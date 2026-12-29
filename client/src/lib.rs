//! ntwk-client: an app's client of its node, as a packr package. See client.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ntwk_event::{accept, accepted, accepting, encode, id_of, key_from_hex, members, parse, quorum_rules, settle, settled, to_sign, vouch, Event, Quorum};
use packr_guest::{export, import, pack_types, Value, ValueType};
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
/// The last position read of each watch: where its next news starts
static READ: StateCell<BTreeMap<String, u64>> = StateCell::new();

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

/// The ids of the events the node holds in a ntwk, after a position, and the position of the last: a page of
/// them, and whether more follow
fn listed(ntwk: &str, after: u64) -> Result<(Vec<String>, u64, bool), String> {
    let from = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(after))) };
    let page = node("list", vec![s(ntwk), from, Value::U32(256)])?;
    let Some(Value::List { items, .. }) = field(&page, "entries") else { return Err("list: no entries".to_string()) };
    let last = items.last().and_then(|e| field(e, "pos")).and_then(|p| if let Value::U64(p) = p { Some(*p) } else { None });
    let ids = items.iter().filter_map(|e| if let Some(Value::String(id)) = field(e, "core").and_then(|c| field(c, "id")) { Some(id.clone()) } else { None }).collect();
    Ok((ids, last.unwrap_or(after), matches!(field(&page, "more"), Some(Value::Bool(true)))))
}

fn forget(watch: &str) {
    if READ.is_set() {
        READ.with_mut(|r| r.remove(watch));
    }
}

/// What a watch has that wasn't read yet. The position moves only when the node's answer is here, so
/// what a failed call would have read comes with the next one
fn news(watch: &str) -> Result<Vec<Value>, String> {
    if !READ.is_set() {
        READ.set(BTreeMap::new());
    }
    let after = READ.with(|r| r.get(watch).copied());
    let after = Value::Option { inner_type: ValueType::U64, value: after.map(|p| Box::new(Value::U64(p))) };
    let page = node("news", vec![s(watch), after])?;
    let Some(Value::List { items, .. }) = field(&page, "entries") else { return Err("news: no entries".to_string()) };
    if let Some(Value::U64(pos)) = items.last().and_then(|e| field(e, "pos")) {
        READ.with_mut(|r| r.insert(watch.to_string(), *pos));
    }
    Ok(items.iter().filter_map(stored).collect())
}

/// An event as the node lists it, as this package's `stored`
fn stored(e: &Value) -> Option<Value> {
    let core = field(e, "core")?;
    let id = field(core, "id")?;
    let sm = match field(core, "ntwk")? {
        Value::Option { value: Some(n), .. } => &**n,
        // a genesis: its own id names its ntwk
        _ => id,
    };
    Some(rec(
        "stored",
        vec![
            ("pos", field(e, "pos")?.clone()),
            ("id", id.clone()),
            ("sm", sm.clone()),
            ("author", field(core, "author")?.clone()),
            ("parents", field(core, "parents")?.clone()),
        ],
    ))
}

// ── events ──────────────────────────────────────────────────────────────────

fn read(text: &[u8]) -> Result<Event<'_>, String> {
    parse(text).map_err(|e| e.to_string())
}

fn event_value(e: Event) -> Value {
    rec(
        "event",
        vec![
            ("id", s(&e.id)),
            ("author", s(&e.author)),
            ("sm", s(e.network())),
            ("genesis", Value::Bool(e.ntwk.is_none())),
            ("parents", strings(&e.parents)),
            ("body", bytes(e.body)),
        ],
    )
}

fn files_value(f: Vec<(String, Vec<u8>)>) -> Value {
    Value::List { elem_type: ValueType::Record("event-file".to_string()), items: f.into_iter().map(|(id, file)| rec("event-file", vec![("id", s(&id)), ("file", bytes(&file))])).collect() }
}

/// A key's public half, as an event names it: the keys handler gives its bare hex
fn key_of(name: &str) -> Result<String, String> {
    let hex = match key_public(name.to_string()) {
        Ok(k) => Ok(k),
        // another actor sharing the key folder may make it first
        Err(_) => key_new(name.to_string()).or_else(|_| key_public(name.to_string())).map_err(|e| format!("making key {}: {}", name, e)),
    };
    hex.map(|h| key_from_hex(&h))
}

/// Sign an event's text with a key, by its name: the event's file
fn sign(key: &str, text: &[u8]) -> Result<Vec<u8>, String> {
    let sig = key_sign(key.to_string(), to_sign(&id_of(text)).into_bytes()).map_err(|e| format!("signing: {}", e))?;
    let mut file = unhex(&sig).filter(|b| b.len() == 64).ok_or("signing: not a 64-byte signature")?;
    file.extend_from_slice(text);
    Ok(file)
}

/// The node's own key: its name, and its public half as events name it
fn node_key_of() -> Result<(String, String), String> {
    let k = node("key", vec![])?;
    match (field(&k, "name"), field(&k, "key")) {
        (Some(Value::String(name)), Some(Value::String(key))) => Ok((name.clone(), key.clone())),
        _ => Err("key: not a node-key".to_string()),
    }
}

// ── accepting ntwks ─────────────────────────────────────────────────────────

/// An accepting ntwk of this node's (docs/ACCEPTING.md)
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
            None => node_key_of()?,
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
        let Value::List { items: held, .. } = node("has", vec![strings(&ids)])? else { return Err("has: not a list".to_string()) };
        for ((_, text), held) in batch.iter().zip(held) {
            if !matches!(held, Value::Bool(true)) {
                admit_file(&sign(&key, text)?)?;
            }
            with_output(input, rules, |o| o.unwritten.remove(0))?;
        }
    }
}

/// Which events this node's output of an input accepts, as its store has it, and by which accepts. `of` reads one.
/// Anyone can write an event in any ntwk: only what this node signed is its word
fn written(input: &str, rules: &str, of: fn(&Event) -> Option<String>) -> Result<Vec<(String, String)>, String> {
    let (output, key) = with_output(input, rules, |o| (o.id.clone(), o.key.1.clone()))?;
    let (mut found, mut after, mut more) = (Vec::new(), 0, true);
    while more {
        let ids;
        (ids, after, more) = listed(&output, after)?;
        for (id, file) in files(&ids)? {
            let e = read(&file[64..])?;
            if e.author == key {
                found.extend(of(&e).map(|event| (event, id)));
            }
        }
    }
    Ok(found)
}

// ── the quorum rule ─────────────────────────────────────────────────────────

/// What the members of a ntwk have accepted by an app's rules (docs/proposals/QUORUM.md), as far as it's been read
struct Agreed {
    quorum: Quorum,
    /// each member's output, and the position it's read up to
    read: Vec<(String, u64)>,
    /// final, and not answered yet
    unsaid: Vec<String>,
    /// what the node's consensus ntwk had when this started is noted
    resumed: bool,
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
        let (_, file) = files(&[input.to_string()])?.pop().ok_or_else(|| format!("the genesis of {} isn't here", input))?;
        let names = members(read(&file[64..])?.body).map_err(|r| r.to_string())?.ok_or_else(|| format!("{} names no members", input))?;
        let quorum = Quorum::new(&names, input, rules).map_err(|r| r.to_string())?;
        let read = quorum.outputs().map(|o| (o.to_string(), 0)).collect();
        AGREED.with_mut(|a| a.insert(of.clone(), Agreed { quorum, read, unsaid: Vec::new(), resumed: false }));
    }
    Ok(AGREED.with_mut(|a| f(a.get_mut(&of).unwrap())))
}

/// Read what's new in the members' outputs. The position moves only once what's up to it was taken in
fn read_members(input: &str, rules: &str) -> Result<(), String> {
    for n in 0..with_agreed(input, rules, |a| a.read.len())? {
        let mut more = true;
        while more {
            let (output, after) = with_agreed(input, rules, |a| a.read[n].clone())?;
            let (ids, last);
            (ids, last, more) = listed(&output, after)?;
            let files = files(&ids)?;
            let events = files.iter().map(|(_, f)| read(&f[64..])).collect::<Result<Vec<_>, _>>()?;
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
    let by = quorum_rules(rules);
    if !with_agreed(input, rules, |a| a.resumed)? {
        // a final event is accepted once, though more members may have accepted it since
        let before = written(input, &by, settled)?;
        with_output(input, &by, |o| o.accepts.extend(before))?;
        with_agreed(input, rules, |a| a.resumed = true)?;
    }
    let done = with_output(input, &by, |o| o.accepts.keys().cloned().collect::<BTreeSet<_>>())?;
    let new: Vec<(String, Vec<String>)> = with_agreed(input, rules, |a| a.quorum.finals().filter(|e| !done.contains(*e)).filter_map(|e| Some((e.clone(), a.quorum.proof(e)?))).collect())?;
    with_output(input, &by, |o| {
        for (event, proof) in new {
            let text = settle(&o.key.1, &o.id, &event, &proof).map_err(|r| r.to_string())?;
            let id = id_of(&text);
            o.accepts.insert(event, id.clone());
            o.unwritten.push((id, text));
        }
        Ok::<_, String>(())
    })??;
    write_output(input, &by)?;
    with_output(input, &by, |o| o.id.clone())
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
        let text = encode(sm.as_deref(), &key_of(&key)?, &parents, &body).map_err(|r| format!("publish: {}", r))?;
        admit_file(&sign(&key, &text)?)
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
        let items = fs.into_iter().filter_map(|(_, f)| read(&f[64..]).ok().map(event_value)).collect();
        Value::List { elem_type: ValueType::Record("event".to_string()), items }
    });
    answer(r, ValueType::List(Box::new(ValueType::Record("event".to_string()))))
}

#[export(name = "ntwk:client/node.watch")]
fn watch(watcher: String, sms: Value, since: Value) -> Value {
    // passed through to the node as they came
    string(node("watch", vec![s(&watcher), sms, since]).and_then(|v| match v {
        Value::String(w) => {
            // a node that restarted gives its watches the same names again
            forget(&w);
            Ok(w)
        }
        other => Err(format!("watch: {:?}", other)),
    }))
}

#[export(name = "ntwk:client/node.unwatch")]
fn unwatch(watch: String) -> Value {
    forget(&watch);
    unit(node("unwatch", vec![s(&watch)]).map(|_| ()))
}

#[export(name = "ntwk:client/identity.node-key")]
fn node_key() -> Value {
    let r = node_key_of().map(|(name, key)| rec("node-key", vec![("name", s(&name)), ("key", s(&key))]));
    answer(r, ValueType::Record("node-key".to_string()))
}

#[export(name = "ntwk:client/identity.vouch")]
fn vouch_export(person: String) -> Value {
    let r = (|| {
        let (_, node) = node_key_of()?;
        let text = vouch(&key_of(&person)?, &node).map_err(|r| format!("vouch: {}", r))?;
        let file = sign(&person, &text)?;
        admit_file(&file)?;
        Ok(bytes(&file))
    })();
    answer(r, ValueType::List(Box::new(ValueType::U8)))
}

#[export(name = "ntwk:client/accepting.accept")]
fn accept_export(input: String, rules: String, events: Value) -> Value {
    let texts = |v: Option<&Value>| match v {
        Some(Value::List { items, .. }) => items.iter().filter_map(|x| if let Value::String(x) = x { Some(x.clone()) } else { None }).collect(),
        _ => Vec::new(),
    };
    string((|| {
        let Value::List { items, .. } = &events else { return Err("accept: wants a list of events".to_string()) };
        for e in items {
            let Some(Value::String(event)) = field(e, "event") else { return Err("accept: an event has an id".to_string()) };
            with_output(&input, &rules, |o| o.accept(event, &texts(field(e, "follows"))))??;
        }
        write_output(&input, &rules)?;
        with_output(&input, &rules, |o| o.id.clone())
    })().map_err(|e| format!("accepting: {}", e)))
}

#[export(name = "ntwk:client/accepting.output")]
fn output(input: String, rules: String) -> Value {
    string(with_output(&input, &rules, |o| o.id.clone()).map_err(|e| format!("accepting: {}", e)))
}

fn quorum_list(r: Result<Vec<String>, String>) -> Value {
    answer(r.map(|l| strings(&l)).map_err(|e| format!("quorum: {}", e)), ValueType::List(Box::new(ValueType::String)))
}

#[export(name = "ntwk:client/quorum.named")]
fn quorum_named(body: Vec<u8>) -> Value {
    let quorum = || ValueType::Record("quorum".to_string());
    let r = members(&body).map(|m| {
        let named = m.map(|m| Box::new(rec("quorum", vec![("threshold", Value::U32(m.threshold as u32)), ("members", strings(&m.nodes))])));
        Value::Option { inner_type: quorum(), value: named }
    });
    answer(r.map_err(|r| format!("quorum: {}", r)), ValueType::Option(Box::new(quorum())))
}

#[export(name = "ntwk:client/quorum.outputs")]
fn quorum_outputs(input: String, rules: String) -> Value {
    quorum_list(with_agreed(&input, &rules, |a| a.quorum.outputs().map(|o| o.to_string()).collect()))
}

#[export(name = "ntwk:client/quorum.accepted")]
fn quorum_accepted(input: String, rules: String) -> Value {
    quorum_list(written(&input, &rules, accepted).map(|w| w.into_iter().map(|(event, _)| event).collect()))
}

#[export(name = "ntwk:client/quorum.final")]
fn quorum_final(input: String, rules: String) -> Value {
    quorum_list(read_members(&input, &rules).and_then(|_| with_agreed(&input, &rules, |a| core::mem::take(&mut a.unsaid))))
}

#[export(name = "ntwk:client/quorum.write")]
fn quorum_write(input: String, rules: String) -> Value {
    string(write_agreed(&input, &rules).map_err(|e| format!("quorum: {}", e)))
}

#[export(name = "ntwk:client/events.read")]
fn read_export(text: Vec<u8>) -> Value {
    answer(read(&text).map(event_value), ValueType::Record("event".to_string()))
}

#[export(name = "ntwk:client/events.notification")]
fn notification(message: Vec<u8>) -> Value {
    let none = Value::Option { inner_type: ValueType::Record("notification".to_string()), value: None };
    let Ok(text) = core::str::from_utf8(&message) else { return none };
    let Some(watch) = text.strip_prefix("ntwk-stored ").map(|w| w.trim_end()) else { return none };
    let Ok(stored) = news(watch) else { return none };
    let n = rec("notification", vec![("watch", s(watch)), ("stored", Value::List { elem_type: ValueType::Record("stored".to_string()), items: stored })]);
    Value::Option { inner_type: ValueType::Record("notification".to_string()), value: Some(Box::new(n)) }
}
