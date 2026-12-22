//! The ntwk node on a real Theater runtime: admission, reads, paging, watch, and a restart.
//!
//! Build the node first: `cd node && cargo build --release --target wasm32-unknown-unknown`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, ActorMessage, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);

fn wasm() -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/wasm32-unknown-unknown/release/ntwk_node.wasm");
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}; build the node first"))
}

// ── a runtime and a node ────────────────────────────────────────────────────

struct Node {
    handle: ActorHandle,
}

async fn start(root: &Path, router: MessageRouter) -> Node {
    let (tx, rx) = mpsc::unbounded_channel::<TheaterCommand>();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
    registry.register(FileSystemHandler::new(
        FileSystemHandlerConfig { path: Some(root.to_path_buf()), new_dir: None, allowed_commands: None },
        None,
    ));
    registry.register(MessageServerHandler::new(None, router));
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        let mut rt = theater::theater_runtime::TheaterRuntime::new(
            tx_rt,
            rx,
            registry,
            Arc::new(ResourceCache::new()),
            theater_native::TokioSpawn,
        )
        .await
        .expect("runtime");
        rt.run().await
    });

    let manifest = ManifestConfig {
        name: "ntwk-node".into(),
        version: "0.1.0".into(),
        package: "ntwk_node.wasm".into(),
        description: None,
        long_description: None,
        initial_state: None,
        static_package: false,
        permission_policy: HandlerPermissionPolicy::default(),
        handlers: vec![
            HandlerConfig::unit("self"),
            HandlerConfig::new(
                "filesystem",
                FileSystemHandlerConfig { path: Some(root.to_path_buf()), new_dir: None, allowed_commands: None },
            ),
            HandlerConfig::unit("message-server"),
        ],
    };
    let (s_tx, s_rx) = oneshot::channel();
    tx.send(TheaterCommand::SetupActor {
        wasm_bytes: wasm(),
        name: Some("ntwk-node".into()),
        manifest: Some(manifest),
        init_state: default_init_state(),
        response_tx: s_tx,
        subscription_tx: None,
        parent_id: None,
    })
    .unwrap();
    let id = timeout(WAIT, s_rx).await.unwrap().unwrap().expect("setup");
    let (h_tx, h_rx) = oneshot::channel();
    tx.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).unwrap();
    let handle = timeout(WAIT, h_rx).await.unwrap().unwrap().expect("handle");
    let init = handle.call_function("theater:simple/actor.init".into(), Value::Tuple(vec![])).await.expect("init");
    // the host unwraps init's ok: a unit tuple means it started
    assert!(matches!(init, Value::Tuple(ref t) if t.is_empty()) || matches!(init, Value::Result { value: Ok(_), .. }), "init: {init:?}");
    Node { handle }
}

impl Node {
    /// The host answers an export's ok as its value, and its err as an error carrying the err's
    /// debug text: so a typed error reaches a host caller as a string
    async fn call(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        self.handle.call_function(format!("ntwk:core/ntwk-node.{f}"), Value::Tuple(args)).await.map_err(|e| format!("{e:?}"))
    }

    async fn admit(&self, ev: &Event) -> Result<Value, String> {
        let v = self
            .call(
                "admit",
                vec![Value::Record {
                    type_name: "signed-event".into(),
                    fields: vec![("sig".into(), bytes(&ev.sig)), ("text".into(), bytes(&ev.text))],
                }],
            )
            .await;
        result(v)
    }

    async fn head(&self) -> u64 {
        match self.call("head", vec![]).await.unwrap() {
            Value::U64(n) => n,
            v => panic!("head: {v:?}"),
        }
    }

    /// (positions, ids, more)
    async fn list(&self, sm: &str, after: Option<u64>, limit: u32) -> (Vec<u64>, Vec<String>, bool) {
        let page = result(self.call("list", vec![s(sm), opt_u64(after), Value::U32(limit)]).await).expect("list");
        let entries = match field(&page, "entries") {
            Value::List { items, .. } => items.clone(),
            v => panic!("entries: {v:?}"),
        };
        let more = matches!(field(&page, "more"), Value::Bool(true));
        let pos = entries.iter().map(|e| if let Value::U64(p) = field(e, "pos") { *p } else { panic!() }).collect();
        let ids = entries.iter().map(|e| string(field(field(e, "core"), "id"))).collect();
        (pos, ids, more)
    }
}

// ── events ──────────────────────────────────────────────────────────────────

struct Event {
    id: String,
    sig: Vec<u8>,
    text: Vec<u8>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn sign(k: &SigningKey, text: Vec<u8>) -> Event {
    let id = hex(&Sha256::digest(&text));
    let sig = k.sign(id.as_bytes()).to_bytes().to_vec();
    Event { id, sig, text }
}

fn event(k: &SigningKey, sm: Option<&str>, parents: &[&str], body: &str) -> Event {
    let mut t = format!("ntwk 1\nauthor {}\n", hex(k.verifying_key().as_bytes()));
    if let Some(sm) = sm {
        t.push_str(&format!("sm {sm}\n"));
    }
    for p in parents {
        t.push_str(&format!("parent {p}\n"));
    }
    t.push_str(&format!("body {}\n{body}", body.len()));
    sign(k, t.into_bytes())
}

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.into())
}

fn bytes(b: &[u8]) -> Value {
    Value::List { elem_type: ValueType::U8, items: b.iter().map(|&x| Value::U8(x)).collect() }
}

fn strings(v: &[&str]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn opt_u64(v: Option<u64>) -> Value {
    Value::Option { inner_type: ValueType::U64, value: v.map(|p| Box::new(Value::U64(p))) }
}

fn result(v: Result<Value, String>) -> Result<Value, String> {
    v
}

fn field<'a>(v: &'a Value, name: &str) -> &'a Value {
    match v {
        Value::Record { fields, .. } => &fields.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name} in {v:?}")).1,
        v => panic!("not a record: {v:?}"),
    }
}

/// list<u8> as bytes, in either form packr carries it
fn raw(v: &Value) -> Vec<u8> {
    match v {
        Value::Bytes(b) => b.clone(),
        Value::List { items, .. } => items.iter().map(|x| if let Value::U8(b) = x { *b } else { panic!("{x:?}") }).collect(),
        v => panic!("not bytes: {v:?}"),
    }
}

fn string(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        v => panic!("not a string: {v:?}"),
    }
}

/// The case of an error variant, from the error's text
fn case(e: &str) -> String {
    let e = e.replace('\\', "");
    let at = e.find("case_name: \"").unwrap_or_else(|| panic!("no variant in {e}")) + 12;
    let end = e[at..].find('"').unwrap();
    e[at..at + end].to_string()
}

fn admitted(v: &Value) -> (bool, u64) {
    let new = matches!(field(v, "new"), Value::Bool(true));
    let pos = if let Value::U64(p) = field(v, "pos") { *p } else { panic!() };
    (new, pos)
}

// ── a watcher the test plays ────────────────────────────────────────────────

async fn watcher(router: &MessageRouter) -> (TheaterId, mpsc::Receiver<ActorMessage>) {
    let id = TheaterId::generate();
    let (tx, rx) = mpsc::channel(100);
    router.register_actor(id, tx).await.unwrap();
    (id, rx)
}

/// The next notification's lines after its header: (watch id, [(pos, id)])
async fn next_note(rx: &mut mpsc::Receiver<ActorMessage>) -> (String, Vec<(u64, String)>) {
    let msg = timeout(WAIT, rx.recv()).await.expect("a notification in time").expect("mailbox open");
    let ActorMessage::Send(send) = msg else { panic!("not a send") };
    let text = String::from_utf8(send.data).unwrap();
    let mut lines = text.lines();
    let watch = lines.next().unwrap().strip_prefix("ntwk-stored ").expect("header").to_string();
    let entries = lines
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            assert_eq!(f.len(), 5, "line {l}");
            (f[0].parse().unwrap(), f[1].to_string())
        })
        .collect();
    (watch, entries)
}

async fn quiet(rx: &mut mpsc::Receiver<ActorMessage>) {
    assert!(timeout(Duration::from_millis(300), rx.recv()).await.is_err(), "no more notifications");
}

// ── the tests ───────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission() {
    let dir = tempfile::tempdir().unwrap();
    let node = start(dir.path(), MessageRouter::new()).await;
    let colin = key(1);
    assert_eq!(node.head().await, 0);

    // a genesis, then the same again: one event
    let genesis = event(&colin, None, &[], "kind chat\nname lobby\n");
    let a = node.admit(&genesis).await.expect("genesis");
    assert_eq!(admitted(&a), (true, 1));
    assert_eq!(string(field(field(&a, "core"), "id")), genesis.id);
    assert_eq!(admitted(&node.admit(&genesis).await.unwrap()), (false, 1));

    // a post into it, and one whose parent the node has never seen: parents aren't required
    let hi = event(&colin, Some(&genesis.id), &[&genesis.id], "hi");
    assert_eq!(admitted(&node.admit(&hi).await.unwrap()), (true, 2));
    let orphan = event(&colin, Some(&genesis.id), &[&"ab".repeat(32)], "from the future");
    assert_eq!(admitted(&node.admit(&orphan).await.unwrap()), (true, 3));

    // refused: another key's signature, a changed text, bad forms
    let mut forged = event(&colin, Some(&genesis.id), &[], "forged");
    forged.sig = key(2).sign(forged.id.as_bytes()).to_bytes().to_vec();
    assert_eq!(case(&node.admit(&forged).await.unwrap_err()), "bad-signature");
    let mut changed = event(&colin, Some(&genesis.id), &[], "hello");
    // the body's last byte, so the text still parses but isn't what was signed
    *changed.text.last_mut().unwrap() = b'O';
    assert_eq!(case(&node.admit(&changed).await.unwrap_err()), "bad-signature");
    for bad in [
        "ntwk 2\nauthor x\nbody 0\n".to_string(),
        format!("ntwk 1\nauthor {}\nbody 9\nshort", hex(colin.verifying_key().as_bytes())),
        format!("ntwk 1\nauthor {}\nparent {}\nsm {}\nbody 0\n", hex(colin.verifying_key().as_bytes()), genesis.id, genesis.id),
        format!("ntwk 1\nauthor {}\nkind chat\nbody 0\n", hex(colin.verifying_key().as_bytes())),
    ] {
        let ev = sign(&colin, bad.clone().into_bytes());
        assert_eq!(case(&node.admit(&ev).await.unwrap_err()), "malformed", "{bad:?}");
    }
    assert_eq!(node.head().await, 3, "nothing refused was stored");

    // get and has, in the order asked
    let missing = "cd".repeat(32);
    let got = result(node.call("get", vec![strings(&[&hi.id, &missing])]).await).unwrap();
    let Value::List { items, .. } = got else { panic!() };
    let Value::Option { value: Some(ev), .. } = &items[0] else { panic!("hi held") };
    assert_eq!(raw(field(ev, "text")), hi.text);
    assert_eq!(raw(field(ev, "sig")), hi.sig);
    assert!(matches!(&items[1], Value::Option { value: None, .. }));
    let has = result(node.call("has", vec![strings(&[&missing, &genesis.id, "not an id"])]).await).unwrap();
    assert_eq!(has, Value::List { elem_type: ValueType::Bool, items: vec![Value::Bool(false), Value::Bool(true), Value::Bool(false)] });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lists_page_and_a_restart_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (colin, tova) = (key(1), key(3));
    let lobby = event(&colin, None, &[], "kind chat\nname lobby\n");
    let other = event(&tova, None, &[], "kind chat\nname other\n");
    let mut ids = vec![lobby.id.clone()];
    {
        let node = start(dir.path(), MessageRouter::new()).await;
        node.admit(&lobby).await.unwrap();
        node.admit(&other).await.unwrap();
        let mut prev = lobby.id.clone();
        for i in 0..5 {
            let k = if i % 2 == 0 { &colin } else { &tova };
            let ev = event(k, Some(&lobby.id), &[&prev], &format!("message {i}"));
            node.admit(&ev).await.unwrap();
            node.admit(&event(&tova, Some(&other.id), &[], &format!("elsewhere {i}"))).await.unwrap();
            prev = ev.id.clone();
            ids.push(ev.id);
        }
        // lobby holds positions 1, 3, 5, 7, 9, 11; a page of 4, then the rest
        let (pos, page, more) = node.list(&lobby.id, None, 4).await;
        assert_eq!((pos, more), (vec![1, 3, 5, 7], true));
        assert_eq!(page, ids[..4]);
        let (pos, page, more) = node.list(&lobby.id, Some(7), 4).await;
        assert_eq!((pos, more), (vec![9, 11], false));
        assert_eq!(page, ids[4..]);
        assert_eq!(node.list(&"ef".repeat(32), None, 10).await, (vec![], vec![], false));
        assert_eq!(node.head().await, 12);
    }
    // a new node on the same directory reads its log back
    let node = start(dir.path(), MessageRouter::new()).await;
    assert_eq!(node.head().await, 12);
    let (_, page, _) = node.list(&lobby.id, None, 100).await;
    assert_eq!(page, ids);
    assert_eq!(admitted(&node.admit(&lobby).await.unwrap()), (false, 1));
    let next = event(&colin, Some(&lobby.id), &[&ids[5]], "after the restart");
    assert_eq!(admitted(&node.admit(&next).await.unwrap()), (true, 13));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_resumes_then_follows() {
    let dir = tempfile::tempdir().unwrap();
    let router = MessageRouter::new();
    let node = start(dir.path(), router.clone()).await;
    let colin = key(1);
    let lobby = event(&colin, None, &[], "kind chat\nname lobby\n");
    let other = event(&colin, None, &[], "kind chat\nname other\n");
    node.admit(&lobby).await.unwrap();
    let first = event(&colin, Some(&lobby.id), &[&lobby.id], "one");
    node.admit(&first).await.unwrap();
    node.admit(&other).await.unwrap();

    // watch the lobby since position 1: the backlog is the post at 2, not the other machine's 3
    let (me, mut rx) = watcher(&router).await;
    let w = result(
        node.call(
            "watch",
            vec![
                s(&me.to_string()),
                Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: Some(Box::new(strings(&[&lobby.id]))) },
                opt_u64(Some(1)),
            ],
        )
        .await,
    )
    .unwrap();
    let w = string(&w);
    assert_eq!(next_note(&mut rx).await, (w.clone(), vec![(2, first.id.clone())]));
    quiet(&mut rx).await;

    // then each new event in the lobby, and nothing from elsewhere
    node.admit(&event(&colin, Some(&other.id), &[], "elsewhere")).await.unwrap();
    let second = event(&colin, Some(&lobby.id), &[&first.id], "two");
    node.admit(&second).await.unwrap();
    assert_eq!(next_note(&mut rx).await, (w.clone(), vec![(5, second.id.clone())]));
    node.admit(&second).await.unwrap();
    quiet(&mut rx).await;

    // a watch of everything from the start sees all five, in order
    let (me2, mut rx2) = watcher(&router).await;
    let none = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    let w2 = string(&result(node.call("watch", vec![s(&me2.to_string()), none, opt_u64(Some(0))]).await).unwrap());
    let (_, all) = next_note(&mut rx2).await;
    assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);

    // unwatch stops it; a second unwatch says there's no such watch
    result(node.call("unwatch", vec![s(&w)]).await).unwrap();
    assert_eq!(case(&result(node.call("unwatch", vec![s(&w)]).await).unwrap_err()), "no-such-watch");
    node.admit(&event(&colin, Some(&lobby.id), &[&second.id], "three")).await.unwrap();
    quiet(&mut rx).await;
    assert_eq!(next_note(&mut rx2).await.1.len(), 1);
    let _ = w2;
}
