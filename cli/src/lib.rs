//! ntwk's first app: the actor behind the `ntwk` command.
//!
//! The ntwk host runs it beside the node and calls `run` with each command's words. It talks to the
//! node only through the node's exports (rpc), and signs with a key the keys handler holds, so it
//! never sees a private key.
//!
//! What it keeps, under its filesystem root: `names`, a line per chat, `<name> <sm id>`.
//!
//! The event bodies it writes (conventions, not the core: docs/CORE.md 3.1):
//!
//! ```text
//! kind chat            a genesis: a new chat
//! name <name>
//! nonce <u64>          so two chats with one name and one author differ
//!
//! kind post            a message, its parent the newest event the node holds in the chat
//!
//! <text>
//! ```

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

pack_types!(file = "cli.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/keys", name = "key-new")]
fn key_new(name: String) -> Result<String, String>;

#[import(module = "theater:simple/keys", name = "public")]
fn key_public(name: String) -> Result<String, String>;

#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;

#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;

#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;

#[import(module = "theater:simple/filesystem", name = "write-file")]
fn fs_write(path: String, content: Vec<u8>) -> Value;

/// The key this app signs with
const KEY: &str = "ntwk-me";

const HELP: &str = "\
ntwk up                      run the node (and this app) here
ntwk id                      your key
ntwk new <name>              start a chat
ntwk post <chat> <text...>   post to a chat
ntwk read <chat>             what a chat holds
ntwk follows <chat>          what a chat holds, then each new post as it lands
ntwk join <name> <chat id>   name a chat someone gave you
ntwk chats                   your chats
ntwk sync                    this node's syncer: its key, machines and peers
ntwk sync <sm> [key...]      sync a state machine with your own nodes, and with these keys' nodes
ntwk peer <host:port>        connect to a node elsewhere (it must sync something with this one too)
";

static NODE: StateCell<String> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let n = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    s.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn short(id: &str) -> &str {
    &id[..8.min(id.len())]
}

fn unit() -> Value {
    Value::Tuple(vec![])
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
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

fn string(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(x)) => Some(x.clone()),
        _ => None,
    }
}

// ── the node ────────────────────────────────────────────────────────────────

/// Call one of the node's exports. An error the node answers (a variant) arrives as its debug
/// text; this makes it `case: detail` again
fn node(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let node = NODE.with(|n| n.clone());
    let none = Value::Option { inner_type: ValueType::Record("call-options".to_string()), value: None };
    match rpc_call(node, format!("ntwk:core/ntwk-node.{}", f), Value::Tuple(args), none) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => readable(&m),
            other => format!("{:?}", other),
        }),
        other => Err(format!("node.{}: an answer that isn't a result: {:?}", f, other)),
    }
}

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

/// Sign and admit a text; answers its id
fn admit(text: Vec<u8>) -> Result<String, String> {
    let id = hex(&Sha256::digest(&text));
    let sig = key_sign(KEY.to_string(), id.as_bytes().to_vec()).map_err(|e| format!("signing: {}", e))?;
    let sig = unhex(&sig).filter(|b| b.len() == 64).ok_or("signing: not a 64-byte signature")?;
    let event = Value::Record {
        type_name: "signed-event".to_string(),
        fields: vec![("sig".to_string(), bytes(&sig)), ("text".to_string(), bytes(&text))],
    };
    node("admit", vec![event])?;
    Ok(id)
}

/// Every id the node holds in a chat, in the order it stored them
fn all_ids(sm: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut after: Option<u64> = None;
    loop {
        let after_v = Value::Option { inner_type: ValueType::U64, value: after.map(|p| Box::new(Value::U64(p))) };
        let page = node("list", vec![s(sm), after_v, Value::U32(256)])?;
        let Some(Value::List { items, .. }) = field(&page, "entries") else { return Err("list: no entries".to_string()) };
        for e in items {
            if let Some(Value::U64(p)) = field(e, "pos") {
                after = Some(*p);
            }
            if let Some(id) = string(field(e, "core").and_then(|c| field(c, "id"))) {
                out.push(id);
            }
        }
        if !matches!(field(&page, "more"), Some(Value::Bool(true))) || items.is_empty() {
            return Ok(out);
        }
    }
}

// ── keys and names ──────────────────────────────────────────────────────────

fn me() -> Result<String, String> {
    match key_public(KEY.to_string()) {
        Ok(k) => Ok(k),
        // another app sharing the key folder may make it first
        Err(_) => key_new(KEY.to_string()).or_else(|_| key_public(KEY.to_string())).map_err(|e| format!("making your key: {}", e)),
    }
}

fn names() -> Vec<(String, String)> {
    let content = match fs_read("names".to_string()) {
        Value::Result { value: Ok(v), .. } => as_bytes(&v).unwrap_or_default(),
        _ => Vec::new(),
    };
    let text = String::from_utf8(content).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(' ')).map(|(n, id)| (n.to_string(), id.to_string())).collect()
}

fn add_name(name: &str, id: &str) -> Result<(), String> {
    let mut all = names();
    all.retain(|(n, _)| n != name);
    all.push((name.to_string(), id.to_string()));
    let text: String = all.iter().map(|(n, id)| format!("{} {}\n", n, id)).collect();
    match fs_write("names".to_string(), text.into_bytes()) {
        Value::Result { value: Ok(_), .. } => Ok(()),
        other => Err(format!("saving names: {:?}", other)),
    }
}

/// A chat by name, or by id
fn chat(name: &str) -> Result<String, String> {
    if let Some((_, id)) = names().into_iter().find(|(n, _)| n == name) {
        return Ok(id);
    }
    if is_id(name) {
        return Ok(name.to_string());
    }
    Err(format!("no chat named {} (ntwk chats lists yours)", name))
}

fn good_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !is_id(name) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

// ── events, as text ─────────────────────────────────────────────────────────

/// author, sm, header lines and text of an event's text
struct Shown {
    author: String,
    kind: String,
    name: String,
    text: String,
}

fn show(text: &[u8]) -> Option<Shown> {
    let t = core::str::from_utf8(text).ok()?;
    let mut author = String::new();
    let mut rest = t;
    while let Some((line, more)) = rest.split_once('\n') {
        rest = more;
        if let Some(a) = line.strip_prefix("author ") {
            author = a.to_string();
        }
        if line.starts_with("body ") {
            break;
        }
    }
    let (head, body) = rest.split_once("\n\n").unwrap_or((rest, ""));
    let mut kind = String::new();
    let mut name = String::new();
    for line in head.lines() {
        if let Some(k) = line.strip_prefix("kind ") {
            kind = k.to_string();
        }
        if let Some(n) = line.strip_prefix("name ") {
            name = n.to_string();
        }
    }
    Some(Shown { author, kind, name, text: body.to_string() })
}

fn render_ids(ids: &[String]) -> Result<String, String> {
    if ids.is_empty() {
        return Ok(String::new());
    }
    let mine = me().unwrap_or_default();
    let got = node("get", vec![Value::List { elem_type: ValueType::String, items: ids.iter().map(|i| s(i)).collect() }])?;
    let Value::List { items, .. } = got else { return Err("get: not a list".to_string()) };
    let mut out = String::new();
    for (id, item) in ids.iter().zip(items.iter()) {
        let Value::Option { value: Some(ev), .. } = item else { continue };
        let Some(shown) = field(ev, "text").and_then(as_bytes).and_then(|t| show(&t)) else { continue };
        let who = if shown.author == mine { "you".to_string() } else { short(&shown.author).to_string() };
        match shown.kind.as_str() {
            "chat" => out.push_str(&format!("* {} started {} ({})\n", who, shown.name, short(id))),
            "post" => out.push_str(&format!("{:>8}  {}\n", who, shown.text)),
            k => out.push_str(&format!("{:>8}  [{}] {}\n", who, k, short(id))),
        }
    }
    Ok(out)
}

// ── the commands ────────────────────────────────────────────────────────────

fn command(args: &[String]) -> Result<String, String> {
    let words: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    match words.as_slice() {
        [] | ["help"] | ["-h"] | ["--help"] => Ok(HELP.to_string()),
        ["id"] => Ok(format!("{}\n", me()?)),
        ["new", name] => {
            if !good_name(name) {
                return Err(format!("{}: a name is letters, digits, - _ and ., at most 64", name));
            }
            if names().iter().any(|(n, _)| n == name) {
                return Err(format!("you already have a chat named {}", name));
            }
            let author = me()?;
            let body = format!("kind chat\nname {}\nnonce {}\n", name, random_u64());
            let text = format!("ntwk 1\nauthor {}\nbody {}\n{}", author, body.len(), body);
            let id = admit(text.into_bytes())?;
            add_name(name, &id)?;
            Ok(format!("{}  {}\n", name, id))
        }
        ["post", name, text @ ..] if !text.is_empty() => {
            let sm = chat(name)?;
            let author = me()?;
            let parent = all_ids(&sm)?.pop().unwrap_or_else(|| sm.clone());
            let body = format!("kind post\n\n{}", text.join(" "));
            let t = format!("ntwk 1\nauthor {}\nsm {}\nparent {}\nbody {}\n{}", author, sm, parent, body.len(), body);
            let id = admit(t.into_bytes())?;
            Ok(format!("posted {}\n", short(&id)))
        }
        ["read", name] => render_ids(&all_ids(&chat(name)?)?),
        ["join", name, id] => {
            if !good_name(name) || !is_id(id) {
                return Err("ntwk join <name> <64-hex chat id>".to_string());
            }
            add_name(name, id)?;
            Ok(format!("{}  {}\n", name, id))
        }
        ["chats"] => Ok(names().iter().map(|(n, id)| format!("{}  {}\n", n, id)).collect()),
        _ => Err(format!("ntwk {}: not a command\n\n{}", words.join(" "), HELP)),
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    NODE.set(String::new());
    answer(Ok(unit()), ValueType::Tuple(vec![]))
}

#[export(name = "ntwk:cli/cli.setup")]
fn setup(node_id: String) -> Value {
    log(format!("ntwk-cli: talking to node {}", node_id));
    NODE.set(node_id);
    answer(Ok(unit()), ValueType::Tuple(vec![]))
}

#[export(name = "ntwk:cli/cli.run")]
fn run(args: Vec<String>) -> Value {
    answer(command(&args).map(Value::String), ValueType::String)
}

#[export(name = "ntwk:cli/cli.follow")]
fn follow(name: String, sink: String) -> Value {
    let r = chat(&name).and_then(|sm| {
        let sms = Value::Option {
            inner_type: ValueType::List(Box::new(ValueType::String)),
            value: Some(Box::new(Value::List { elem_type: ValueType::String, items: vec![s(&sm)] })),
        };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node("watch", vec![s(&sink), sms, since])
    });
    answer(r, ValueType::String)
}

#[export(name = "ntwk:cli/cli.unfollow")]
fn unfollow(watch_id: String) -> Value {
    answer(node("unwatch", vec![s(&watch_id)]).map(|_| unit()), ValueType::Tuple(vec![]))
}

#[export(name = "ntwk:cli/cli.render")]
fn render(ids: Vec<String>) -> Value {
    answer(render_ids(&ids).map(Value::String), ValueType::String)
}
