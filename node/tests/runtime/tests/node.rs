//! The ntwk node on a real Theater runtime: admission and refusals, reads, paging, watch, a
//! restart, and its key. The events are written out here by hand, not by ntwk-event, to check it too.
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
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);

fn wasm() -> Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/wasm32-unknown-unknown/release/ntwk_node.wasm");
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}; build the node first"))
}

// ── a runtime and a node ────────────────────────────────────────────────────

struct Node {
    handle: ActorHandle,
}

/// A node in this folder, with a key folder of its own
async fn start(root: &Path, router: MessageRouter) -> Node {
    start_with(root, router, &root.join("keys"), &["ntwk-node-*"]).await
}

/// A node in this folder, with this key folder and these keys of it
async fn start_with(root: &Path, router: MessageRouter, keys: &Path, grant: &[&str]) -> Node {
    let (tx, rx) = mpsc::unbounded_channel::<TheaterCommand>();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
    registry.register(FileSystemHandler::new(
        FileSystemHandlerConfig { path: Some(root.to_path_buf()), new_dir: None, allowed_commands: None },
        None,
    ));
    registry.register(MessageServerHandler::new(None, router));
    registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.to_path_buf()) }));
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
            HandlerConfig::new("keys", std::collections::BTreeMap::from([("keys", grant)])),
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

    /// ([(pos, id)], more)
    async fn news(&self, watch: &str, after: Option<u64>) -> (Vec<(u64, String)>, bool) {
        let page = result(self.call("news", vec![s(watch), opt_u64(after)]).await).expect("news");
        let (pos, ids, more) = entries(&page);
        (pos.into_iter().zip(ids).collect(), more)
    }

    /// (positions, ids, more)
    async fn list(&self, ntwk: &str, after: Option<u64>, limit: u32) -> (Vec<u64>, Vec<String>, bool) {
        let page = result(self.call("list", vec![s(ntwk), opt_u64(after), Value::U32(limit)]).await).expect("list");
        entries(&page)
    }
}

/// A page's (positions, ids, more)
fn entries(page: &Value) -> (Vec<u64>, Vec<String>, bool) {
    let entries = match field(page, "entries") {
        Value::List { items, .. } => items.clone(),
        v => panic!("entries: {v:?}"),
    };
    let more = matches!(field(page, "more"), Value::Bool(true));
    let pos = entries.iter().map(|e| if let Value::U64(p) = field(e, "pos") { *p } else { panic!() }).collect();
    let ids = entries.iter().map(|e| string(field(field(e, "core"), "id"))).collect();
    (pos, ids, more)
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

/// The text's id, and the author's signature over `evt-sig <id>`
fn sign(k: &SigningKey, text: Vec<u8>) -> Event {
    let id = format!("sha256:{}", hex(&Sha256::digest(&text)));
    let sig = k.sign(format!("evt-sig {id}").as_bytes()).to_bytes().to_vec();
    Event { id, sig, text }
}

fn author(k: &SigningKey) -> String {
    format!("ed25519:{}", hex(k.verifying_key().as_bytes()))
}

/// An event's text, as given: parents in this order, right or not
fn text(author: &str, ntwk: Option<&str>, parents: &[&str], body: &str) -> String {
    let ntwk = ntwk.map(|n| format!("ntwk {n}\n")).unwrap_or_default();
    let parents: String = parents.iter().map(|p| format!("parent {p}\n")).collect();
    format!("evt 1\n{ntwk}author {author}\n{parents}body {}\n{body}", body.len())
}

fn event(k: &SigningKey, ntwk: Option<&str>, parents: &[&str], body: &str) -> Event {
    sign(k, text(&author(k), ntwk, parents, body).into_bytes())
}

/// An id no event here has
fn stranger(byte: &str) -> String {
    format!("sha256:{}", byte.repeat(32))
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

/// The watch the next message says has news
async fn told(rx: &mut mpsc::Receiver<ActorMessage>) -> String {
    let msg = timeout(WAIT, rx.recv()).await.expect("a message in time").expect("mailbox open");
    let ActorMessage::Send(send) = msg else { panic!("not a send") };
    let text = String::from_utf8(send.data).unwrap();
    text.strip_prefix("ntwk-stored ").and_then(|w| w.strip_suffix("\n")).expect("ntwk-stored <watch>").to_string()
}

/// A watch's next message, answered: (watch id, [(pos, id)] after this position)
async fn next_note(node: &Node, rx: &mut mpsc::Receiver<ActorMessage>, after: Option<u64>) -> (String, Vec<(u64, String)>) {
    let watch = told(rx).await;
    let (entries, _) = node.news(&watch, after).await;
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

    let hi = event(&colin, Some(&genesis.id), &[&genesis.id], "hi");
    let a = node.admit(&hi).await.unwrap();
    assert_eq!(admitted(&a), (true, 2));
    let core = field(&a, "core");
    assert_eq!(string(field(core, "author")), author(&colin));
    assert_eq!(field(core, "ntwk"), &Value::Option { inner_type: ValueType::String, value: Some(Box::new(s(&genesis.id))) });
    assert_eq!(field(core, "parents"), &strings(&[&genesis.id]));

    // get and has, in the order asked
    let missing = stranger("cd");
    let got = result(node.call("get", vec![strings(&[&hi.id, &missing])]).await).unwrap();
    let Value::List { items, .. } = got else { panic!() };
    let Value::Option { value: Some(ev), .. } = &items[0] else { panic!("hi held") };
    assert_eq!(raw(field(ev, "text")), hi.text);
    assert_eq!(raw(field(ev, "sig")), hi.sig);
    assert!(matches!(&items[1], Value::Option { value: None, .. }));
    let has = result(node.call("has", vec![strings(&[&missing, &genesis.id, genesis.id.strip_prefix("sha256:").unwrap()])]).await).unwrap();
    assert_eq!(has, Value::List { elem_type: ValueType::Bool, items: vec![Value::Bool(false), Value::Bool(true), Value::Bool(false)] });
}

/// The node judges an event alone: it takes one whose parents, or genesis, or whole ntwk it has never
/// seen, at once, lists it and tells its watchers. The parents may come later, or never
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_is_admitted_without_its_parents() {
    let dir = tempfile::tempdir().unwrap();
    let router = MessageRouter::new();
    let node = start(dir.path(), router.clone()).await;
    let colin = key(1);
    let (me, mut rx) = watcher(&router).await;
    let none = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    result(node.call("watch", vec![s(&me.to_string()), none, opt_u64(None)]).await).unwrap();

    // a chain, given to the node youngest first
    let genesis = event(&colin, None, &[], "g");
    let one = event(&colin, Some(&genesis.id), &[&genesis.id], "one");
    let two = event(&colin, Some(&genesis.id), &[&one.id], "two");
    for (i, ev) in [&two, &one, &genesis].into_iter().enumerate() {
        let pos = i as u64 + 1;
        assert_eq!(admitted(&node.admit(ev).await.unwrap()), (true, pos));
        assert_eq!(next_note(&node, &mut rx, Some(i as u64)).await.1, vec![(pos, ev.id.clone())], "told of it as it's stored");
    }
    quiet(&mut rx).await;
    let (_, ids, _) = node.list(&genesis.id, None, 10).await;
    assert_eq!(ids, vec![two.id, one.id.clone(), genesis.id.clone()], "listed in the order stored");

    // parents nobody has, and one in another ntwk
    let elsewhere = event(&colin, None, &[], "another ntwk");
    node.admit(&elsewhere).await.unwrap();
    let mut parents = [stranger("ab"), elsewhere.id.clone(), one.id.clone()];
    parents.sort();
    let mixed = event(&colin, Some(&genesis.id), &[&parents[0], &parents[1], &parents[2]], "derived");
    assert_eq!(admitted(&node.admit(&mixed).await.unwrap()), (true, 5));

    // the ntwk line is a claim: the node files by it and doesn't check it
    let astray = event(&colin, Some(&stranger("cd")), &[&one.id], "not really there");
    assert_eq!(admitted(&node.admit(&astray).await.unwrap()), (true, 6));
    assert_eq!(node.list(&stranger("cd"), None, 10).await.1, vec![astray.id]);
}

/// Every reason the node has to refuse an event, and that a refused one leaves nothing behind
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals() {
    let dir = tempfile::tempdir().unwrap();
    let node = start(dir.path(), MessageRouter::new()).await;
    let colin = key(1);
    let me = author(&colin);
    let (n, p, q) = (stranger("aa"), stranger("bb"), stranger("cc"));
    let refused = async |ev: &Event| case(&node.admit(ev).await.unwrap_err());

    // the signature: another key's; the author's of the bare id, of another word, with an LF, of
    // another event; cut short; and an event changed after it was signed
    let good = event(&colin, Some(&n), &[&p], "hello");
    let with = |sig: Vec<u8>| Event { id: good.id.clone(), sig, text: good.text.clone() };
    let signs = |k: &SigningKey, what: String| with(k.sign(what.as_bytes()).to_bytes().to_vec());
    let hex_id = good.id.strip_prefix("sha256:").unwrap();
    for bad in [
        signs(&key(2), format!("evt-sig {}", good.id)),
        signs(&colin, good.id.clone()),
        signs(&colin, hex_id.to_string()),
        signs(&colin, format!("evt-sig {hex_id}")),
        signs(&colin, format!("evt-sig {}\n", good.id)),
        signs(&colin, format!("evt-sig  {}", good.id)),
        signs(&colin, format!("ntwk-sync {}", good.id)),
        with(event(&colin, Some(&n), &[&p], "other").sig),
        with(good.sig[..63].to_vec()),
        with(Vec::new()),
    ] {
        assert_eq!(refused(&bad).await, "bad-signature");
    }
    let mut changed = event(&colin, Some(&n), &[&p], "hello");
    *changed.text.last_mut().unwrap() = b'O';
    assert_eq!(refused(&changed).await, "bad-signature");
    // an author who isn't the signer
    let claimed = sign(&key(2), text(&me, Some(&n), &[&p], "x").into_bytes());
    assert_eq!(refused(&claimed).await, "bad-signature");

    // malformed, each well signed (event/tests has every rule; these show the node applies them)
    let ok = text(&me, Some(&n), &[&p, &q], "hi");
    let bare = hex(colin.verifying_key().as_bytes());
    for bad in [
        // the genesis rule
        text(&me, Some(&n), &[], "hi"),
        text(&me, None, &[&p], "hi"),
        // parents
        text(&me, Some(&n), &[&q, &p], "hi"),
        text(&me, Some(&n), &[&p, &p], "hi"),
        // names
        text(&bare, Some(&n), &[&p], "hi"),
        text(&me, Some(&"aa".repeat(32)), &[&p], "hi"),
        text(&me, Some(&n), &[&"bb".repeat(32)], "hi"),
        text(&me, Some(&n), &[&p.to_uppercase()], "hi"),
        // the lines, and the length
        ok.replace("author", "kind chat\nauthor"),
        ok.replace("body 2", "body 02"),
        ok.replace("body 2", "body +2"),
        ok.replace("body 2", "body 3"),
        ok.replace("body 2", "body 1"),
        ok.replace('\n', "\r\n"),
        ok.replace("evt 1", "evt 01"),
        // the event before this one
        format!("ntwk 1\nauthor {bare}\nbody 2\nhi"),
        String::new(),
    ] {
        assert_eq!(refused(&sign(&colin, bad.clone().into_bytes())).await, "malformed", "{bad:?}");
    }

    // unknown, which isn't malformed
    for new in [
        ok.replace("evt 1", "evt 2"),
        text("ml-dsa-65:00", Some(&n), &[&p], "hi"),
        text(&me, Some("blake3:00"), &[&p], "hi"),
        text(&me, Some(&n), &["blake3:00"], "hi"),
    ] {
        assert_eq!(refused(&sign(&colin, new.clone().into_bytes())).await, "unknown", "{new:?}");
    }

    let big = event(&colin, None, &[], &"x".repeat(1 << 20));
    assert_eq!(refused(&big).await, "too-large");

    assert_eq!(node.head().await, 0, "nothing refused was stored");
    assert_eq!(std::fs::read_dir(dir.path().join("events")).unwrap().count(), 0);
    // and the text they were made from is fine
    node.admit(&sign(&colin, ok.into_bytes())).await.unwrap();
}

/// A store an older node wrote holds events this one would refuse: it says so, and doesn't start
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_nodes_store_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let line = format!("{} - {} -\n", "ab".repeat(32), "cd".repeat(32));
    std::fs::write(dir.path().join("log"), &line).unwrap();
    let started = tokio::spawn({
        let root = dir.path().to_path_buf();
        async move { start(&root, MessageRouter::new()).await }
    });
    let why = started.await.err().expect("the node must not start").into_panic();
    let why = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(why.contains("older node"), "{why}");
    assert_eq!(std::fs::read_to_string(dir.path().join("log")).unwrap(), line, "left as it was");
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
            node.admit(&event(&tova, Some(&other.id), &[&other.id], &format!("elsewhere {i}"))).await.unwrap();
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
        assert_eq!(node.list(&stranger("ef"), None, 10).await, (vec![], vec![], false));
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

    // watch the lobby since position 1: the backlog is the post at 2, not the other ntwk's 3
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
    assert_eq!(next_note(&node, &mut rx, None).await, (w.clone(), vec![(2, first.id.clone())]));
    quiet(&mut rx).await;

    // then each new event in the lobby, and nothing from elsewhere
    node.admit(&event(&colin, Some(&other.id), &[&other.id], "elsewhere")).await.unwrap();
    let second = event(&colin, Some(&lobby.id), &[&first.id], "two");
    node.admit(&second).await.unwrap();
    assert_eq!(next_note(&node, &mut rx, Some(2)).await, (w.clone(), vec![(5, second.id.clone())]));
    node.admit(&second).await.unwrap();
    quiet(&mut rx).await;

    // a watch of everything from the start sees all five, in order
    let (me2, mut rx2) = watcher(&router).await;
    let none = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    let w2 = string(&result(node.call("watch", vec![s(&me2.to_string()), none, opt_u64(Some(0))]).await).unwrap());
    let (_, all) = next_note(&node, &mut rx2, None).await;
    assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);

    // unwatch stops it; a second unwatch says there's no such watch
    result(node.call("unwatch", vec![s(&w)]).await).unwrap();
    assert_eq!(case(&result(node.call("unwatch", vec![s(&w)]).await).unwrap_err()), "no-such-watch");
    node.admit(&event(&colin, Some(&lobby.id), &[&second.id], "three")).await.unwrap();
    quiet(&mut rx).await;
    assert_eq!(case(&result(node.call("news", vec![s(&w), opt_u64(None)]).await).unwrap_err()), "no-such-watch");
    let (told_of, last) = next_note(&node, &mut rx2, Some(5)).await;
    assert_eq!((told_of, last.iter().map(|e| e.0).collect::<Vec<_>>()), (w2, vec![6]));
}

/// However much is stored while a watcher doesn't read, it has one message: its mailbox here holds
/// just one, and the node never waits on it. Then it gets all of it, a page and a message at a time
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_is_one_message() {
    let dir = tempfile::tempdir().unwrap();
    let router = MessageRouter::new();
    let node = start(dir.path(), router.clone()).await;
    let colin = key(1);
    let every = || Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    let mailbox = async || {
        let (id, (tx, rx)) = (TheaterId::generate(), mpsc::channel(1));
        router.register_actor(id, tx).await.unwrap();
        (id, rx)
    };

    let (live, mut live_rx) = mailbox().await;
    result(node.call("watch", vec![s(&live.to_string()), every(), opt_u64(None)]).await).unwrap();
    let genesis = event(&colin, None, &[], "g");
    timeout(WAIT, node.admit(&genesis)).await.expect("not stuck").unwrap();
    for i in 1..200 {
        let ev = event(&colin, Some(&genesis.id), &[&genesis.id], &format!("message {i}"));
        timeout(WAIT, node.admit(&ev)).await.expect("not stuck").unwrap();
    }
    // the same for what was stored before the watch
    let (late, mut late_rx) = mailbox().await;
    timeout(WAIT, node.call("watch", vec![s(&late.to_string()), every(), opt_u64(Some(0))])).await.expect("not stuck").unwrap();

    for rx in [&mut live_rx, &mut late_rx] {
        let (mut got, mut after) = (Vec::new(), None);
        loop {
            let watch = told(rx).await;
            assert!(rx.try_recv().is_err(), "one message at a time");
            let (page, more) = node.news(&watch, after).await;
            // an answer that got lost can be asked for again: it's the watcher that says where it is
            if !more {
                assert_eq!(node.news(&watch, after).await.0, page);
            }
            got.extend(page.iter().map(|e| e.0));
            after = got.last().copied();
            if !more {
                break;
            }
        }
        assert_eq!(got, (1..=200).collect::<Vec<u64>>());
        quiet(rx).await;
    }

    // all read: the next event is told of again
    node.admit(&event(&colin, Some(&genesis.id), &[&genesis.id], "after")).await.unwrap();
    assert_eq!(next_note(&node, &mut live_rx, Some(200)).await.1.len(), 1);
}

/// A watcher that's gone, as an actor that trapped is, is told nothing more: its watch goes with it. The
/// one that takes its place watches again, and misses nothing; the others' watches stay
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gone_watchers_watch_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let router = MessageRouter::new();
    let node = start(dir.path(), router.clone()).await;
    let colin = key(1);
    let every = || Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    let watch = async |id: TheaterId, since| string(&result(node.call("watch", vec![s(&id.to_string()), every(), opt_u64(since)]).await).unwrap());
    let ((gone, gone_rx), (stays, mut stays_rx)) = (watcher(&router).await, watcher(&router).await);
    let (w1, w2) = (watch(gone, None).await, watch(stays, None).await);

    router.unregister_actor(gone).await;
    drop(gone_rx);
    let genesis = event(&colin, None, &[], "g");
    node.admit(&genesis).await.unwrap();
    assert_eq!(case(&result(node.call("news", vec![s(&w1), opt_u64(None)]).await).unwrap_err()), "no-such-watch");

    let (again, mut again_rx) = watcher(&router).await;
    let w3 = watch(again, Some(0)).await;
    assert_eq!(next_note(&node, &mut again_rx, None).await, (w3.clone(), vec![(1, genesis.id.clone())]));
    assert_eq!(next_note(&node, &mut stays_rx, None).await, (w2.clone(), vec![(1, genesis.id.clone())]));
    let next = event(&colin, Some(&genesis.id), &[&genesis.id], "next");
    node.admit(&next).await.unwrap();
    assert_eq!(next_note(&node, &mut again_rx, Some(1)).await, (w3, vec![(2, next.id.clone())]));
    assert_eq!(next_note(&node, &mut stays_rx, Some(1)).await, (w2, vec![(2, next.id.clone())]));
}

/// (name, key)
async fn key_of(n: &Node) -> Result<(String, String), String> {
    n.call("key", vec![]).await.map(|k| (string(field(&k, "name")), string(field(&k, "key"))))
}

/// A node makes a key on its first start and has it from then on; another node beside it, with the
/// same key folder, has another
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_has_a_key_of_its_own() {
    let (a, b, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let up = |root: &Path| {
        let root = root.to_path_buf();
        let keys = keys.path().to_path_buf();
        async move { key_of(&start_with(&root, MessageRouter::new(), &keys, &["ntwk-node-*"]).await).await.unwrap() }
    };
    let (first, other) = (up(a.path()).await, up(b.path()).await);
    assert_ne!(first.0, other.0);
    assert_ne!(first.1, other.1);
    assert_eq!(up(a.path()).await, first, "the same folder, the same key");

    // the key it answers is the one the keys handler signs with by that name
    let seed = std::fs::read_to_string(keys.path().join(format!("{}.key", first.0))).unwrap();
    let seed: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap()).collect();
    assert_eq!(author(&SigningKey::from_bytes(&seed.try_into().unwrap())), first.1);
    // and its folder has only the name
    assert_eq!(std::fs::read_to_string(a.path().join("key")).unwrap().trim(), first.0);
}

/// A node whose key is gone says so and makes no other, and one with no grant has none. Both still
/// store
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_without_its_key_says_so_and_stores() {
    let (root, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let grant = ["ntwk-node-*"];
    let (name, _) = key_of(&start_with(root.path(), MessageRouter::new(), keys.path(), &grant).await).await.unwrap();
    std::fs::remove_file(keys.path().join(format!("{name}.key"))).unwrap();

    let n = start_with(root.path(), MessageRouter::new(), keys.path(), &grant).await;
    let e = key_of(&n).await.unwrap_err();
    assert!(case(&e) == "failed" && e.contains(&name) && e.contains("put it back"), "{e}");
    assert_eq!(std::fs::read_dir(keys.path()).unwrap().count(), 0, "no new key");
    n.admit(&event(&key(1), None, &[], "stored all the same")).await.unwrap();
    assert_eq!(n.head().await, 1);

    let ungranted = tempfile::tempdir().unwrap();
    let n = start_with(ungranted.path(), MessageRouter::new(), keys.path(), &[]).await;
    let e = key_of(&n).await.unwrap_err();
    assert!(e.contains("not granted"), "{e}");
    n.admit(&event(&key(1), None, &[], "and here")).await.unwrap();
}
