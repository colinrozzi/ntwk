//! Nodes in step through the default syncer: hosts in one process, each a runtime with a node and
//! a syncer, as two machines would be.
//!
//! Build the node and the syncer first (../build.sh).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer, SigningKey};
use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::config::actor_manifest::{HandlerConfig, ManifestConfig};
use ntwk_host::theater::messages::{default_init_state, TheaterCommand};
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};

/// Every node here has a syncer, which stores its vouch for the node as it starts: one event each,
/// that syncs like any other
const VOUCH: u64 = 1;

struct Peer {
    host: Host,
    syncer: Syncer,
    listen: String,
    home: Arc<tempfile::TempDir>,
    commands: mpsc::UnboundedSender<TheaterCommand>,
}

/// A host with a node and a syncer that syncs everything with my own nodes, its keys in `keys`
async fn peer(keys: &std::path::Path) -> Peer {
    peer_with(keys, true).await
}

/// A host with a node and a syncer, its keys in `keys`
async fn peer_with(keys: &std::path::Path, everything: bool) -> Peer {
    peer_in(Arc::new(tempfile::tempdir().unwrap()), keys, everything).await
}

/// [`peer_with`], in this folder
async fn peer_in(home: Arc<tempfile::TempDir>, keys: &std::path::Path, everything: bool) -> Peer {
    let listen = ntwk_syncer::free_address().unwrap();
    let builder = ntwk_host::Builder::with_keys(home.path(), keys).handler(ntwk_syncer::tcp_template(vec![listen.clone()]));
    let commands = builder.commands();
    let host = builder.start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: None, peers: Vec::new(), everything, sync: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    Peer { host, syncer, listen, home, commands }
}

// ── events ──────────────────────────────────────────────────────────────────

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// (id, sig, text): a genesis, or an event in a ntwk with the ntwk's genesis for its parent
fn event(k: &SigningKey, ntwk: Option<&str>, body: &str) -> (String, Vec<u8>, Vec<u8>) {
    let (n, p) = ntwk.map(|n| (format!("ntwk {n}\n"), format!("parent {n}\n"))).unwrap_or_default();
    let t = format!("evt 1\n{n}author ed25519:{}\n{p}body {}\n{body}", hex(k.verifying_key().as_bytes()), body.len());
    let id = format!("sha256:{}", hex(&Sha256::digest(t.as_bytes())));
    let sig = k.sign(format!("evt-sig {id}").as_bytes()).to_bytes().to_vec();
    (id, sig, t.into_bytes())
}

fn bytes(b: &[u8]) -> Value {
    Value::Bytes(b.to_vec())
}

impl Peer {
    async fn node(&self, f: &str, args: Vec<Value>) -> Value {
        ntwk_host::call(self.host.node_handle(), &format!("ntwk:core/ntwk-node.{f}"), args).await.unwrap_or_else(|e| panic!("{f}: {e}"))
    }

    async fn admit(&self, ev: &(String, Vec<u8>, Vec<u8>)) {
        let rec = Value::Record { type_name: "signed-event".into(), fields: vec![("sig".into(), bytes(&ev.1)), ("text".into(), bytes(&ev.2))] };
        self.node("admit", vec![rec]).await;
    }

    async fn head(&self) -> u64 {
        match self.node("head", vec![]).await {
            Value::U64(n) => n,
            v => panic!("head: {v:?}"),
        }
    }

    async fn has(&self, ids: &[String]) -> Vec<bool> {
        let list = Value::List { elem_type: ValueType::String, items: ids.iter().map(|i| Value::String(i.clone())).collect() };
        match self.node("has", vec![list]).await {
            Value::List { items, .. } => items.into_iter().map(|b| matches!(b, Value::Bool(true))).collect(),
            v => panic!("has: {v:?}"),
        }
    }
}

/// Wait until every peer's node holds `n` events
async fn until_all_hold(peers: &[&Peer], n: u64) {
    // a node that's stuck doesn't answer `head` either
    tokio::time::timeout(Duration::from_secs(60), all_hold(peers, n)).await.unwrap_or_else(|_| panic!("a node or a syncer doesn't answer, waiting for {n} events"))
}

async fn all_hold(peers: &[&Peer], n: u64) {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let mut heads = Vec::new();
        for p in peers {
            heads.push(p.head().await);
        }
        if heads.iter().all(|&h| h == n) {
            return;
        }
        if Instant::now() > deadline {
            let mut status = String::new();
            for p in peers {
                status.push_str(&p.syncer.status().await.unwrap_or_default());
            }
            panic!("wanted {n} events everywhere, have {heads:?}\n{status}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ── the tests ───────────────────────────────────────────────────────────────

/// Two nodes that each hold events the other lacks, more than one list's worth, so the reconcile
/// splits: after connecting, both hold all of them. Then a new event on either reaches the other
/// by push.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_reconcile_then_push() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = (peer(keys.path()).await, peer(keys.path()).await);
    assert_eq!(a.syncer.key(), b.syncer.key(), "one key folder, one person");
    assert_ne!(a.host.node_key().await.unwrap(), b.host.node_key().await.unwrap(), "each node its own key");

    let colin = SigningKey::from_bytes(&[1; 32]);
    let lobby = event(&colin, None, "kind chat\nname lobby\n");
    let mut ids = vec![lobby.0.clone()];
    a.admit(&lobby).await;
    b.admit(&lobby).await;
    for i in 0..120 {
        let ev = event(&colin, Some(&lobby.0), &format!("message {i}"));
        // the first 70 on a, the last 70 on b: 20 on both
        if i < 70 {
            a.admit(&ev).await;
        }
        if i >= 50 {
            b.admit(&ev).await;
        }
        ids.push(ev.0);
    }
    assert_eq!((a.head().await, b.head().await), (71 + VOUCH, 71 + VOUCH));

    a.syncer.add_peer(&b.listen).await.unwrap();
    until_all_hold(&[&a, &b], 121 + 2 * VOUCH).await;
    assert!(a.has(&ids).await.iter().all(|&h| h) && b.has(&ids).await.iter().all(|&h| h));

    // live, both ways
    let from_b = event(&colin, Some(&lobby.0), "pushed from b");
    b.admit(&from_b).await;
    until_all_hold(&[&a, &b], 122 + 2 * VOUCH).await;
    let from_a = event(&colin, Some(&lobby.0), "pushed from a");
    a.admit(&from_a).await;
    until_all_hold(&[&a, &b], 123 + 2 * VOUCH).await;
}

/// A fresh node takes a whole store at once: many times what an actor's mailbox holds (100), so a
/// message per event would fill it while its reader waits on the node, and both would stop
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fresh_node_syncs_a_thousand_events() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = (peer(keys.path()).await, peer(keys.path()).await);
    let k = SigningKey::from_bytes(&[5; 32]);
    let g = event(&k, None, "kind chat\nname big\n");
    a.admit(&g).await;
    for i in 0..1000 {
        a.admit(&event(&k, Some(&g.0), &format!("message {i}"))).await;
    }
    b.syncer.add_peer(&a.listen).await.unwrap();
    until_all_hold(&[&a, &b], 1001 + 2 * VOUCH).await;

    // b's syncer heard of them all, and of what comes after: it pushes it
    b.admit(&event(&k, Some(&g.0), "after")).await;
    until_all_hold(&[&a, &b], 1002 + 2 * VOUCH).await;
}

/// Three nodes in a line, a - b - c: an event made at a reaches c through b
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_crosses_a_node_in_between() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b, c) = (peer(keys.path()).await, peer(keys.path()).await, peer(keys.path()).await);
    a.syncer.add_peer(&b.listen).await.unwrap();
    c.syncer.add_peer(&b.listen).await.unwrap();
    let k = SigningKey::from_bytes(&[2; 32]);
    let g = event(&k, None, "kind chat\nname line\n");
    a.admit(&g).await;
    until_all_hold(&[&a, &b, &c], 1 + 3 * VOUCH).await;
    c.admit(&event(&k, Some(&g.0), "back the other way")).await;
    until_all_hold(&[&a, &b, &c], 2 + 3 * VOUCH).await;
}

/// An app that syncs on its own, as tickets and agents do: the sync library with a store of its own,
/// and a scope per ntwk, by its id's bare hex. It takes up a scope my nodes offer only if it's so named
struct App {
    /// the person's
    key: SigningKey,
    /// event files, by ntwk and id, both bare hex
    ntwks: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
    /// stored since the protocol was last told, each with its ntwk
    fresh: Vec<(String, Vec<String>)>,
    /// every scope the peer offered that it didn't have
    offered: BTreeSet<String>,
    nonces: u64,
}

fn bare(id: &str) -> String {
    ntwk_event::hex_of_id(id).unwrap().to_string()
}

impl App {
    fn new(key: SigningKey) -> Self {
        App { key, ntwks: BTreeMap::new(), fresh: Vec::new(), offered: BTreeSet::new(), nonces: 0 }
    }

    fn holds(&self, id: &str) -> bool {
        self.ntwks.values().any(|n| n.contains_key(&bare(id)))
    }

    fn store(&mut self, ev: &(String, Vec<u8>, Vec<u8>)) {
        ntwk_sync::App::admit(self, &[&ev.1[..], &ev.2[..]].concat()).unwrap();
    }
}

impl ntwk_sync::App for App {
    fn key(&self) -> String {
        hex(self.key.verifying_key().as_bytes())
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        Ok(self.key.sign(data).to_bytes())
    }
    fn nonce(&mut self) -> String {
        self.nonces += 1;
        format!("{:032x}", self.nonces)
    }
    fn random(&mut self) -> Result<[u8; 32], String> {
        Err("it connects in plain".to_string())
    }
    fn knows(&self, key: &str) -> bool {
        key == self.key()
    }
    fn offer(&self, _key: &str) -> Vec<String> {
        self.ntwks.keys().cloned().collect()
    }
    fn take_up(&mut self, _key: &str, scope: &str) -> bool {
        self.offered.insert(scope.to_string());
        let named = scope.len() == 64 && scope.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if named {
            self.ntwks.entry(scope.to_string()).or_default();
        }
        named
    }
    fn ids(&self, scope: &str, prefix: &str) -> Vec<String> {
        self.ntwks.get(scope).into_iter().flat_map(|n| n.keys()).filter(|i| i.starts_with(prefix)).cloned().collect()
    }
    fn scopes_of(&self, text: &[u8]) -> Vec<String> {
        ntwk_event::parse(text).map(|e| bare(e.network())).into_iter().collect()
    }
    fn get(&mut self, ids: &[String]) -> Vec<(String, Vec<u8>)> {
        ids.iter().filter_map(|i| Some((i.clone(), self.ntwks.values().find_map(|n| n.get(i))?.clone()))).collect()
    }
    fn admit(&mut self, file: &[u8]) -> Result<String, String> {
        let ev = ntwk_event::parse(&file[64..]).map_err(|e| format!("{e:?}"))?;
        let (id, ntwk) = (bare(&ev.id), bare(ev.network()));
        if self.ntwks.entry(ntwk.clone()).or_default().insert(id.clone(), file.to_vec()).is_none() {
            self.fresh.push((id.clone(), vec![ntwk]));
        }
        Ok(id)
    }
}

/// Carry bytes between an app and the syncer it's connected to until the app holds these events
async fn until_app_holds(app: &mut App, sync: &mut ntwk_sync::Sync, conn: &mut TcpStream, ids: &[&str]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut buf = vec![0; 64 << 10];
    loop {
        let fresh = std::mem::take(&mut app.fresh);
        for (_, bytes) in sync.stored(app, &fresh).send {
            conn.write_all(&bytes).await.unwrap();
        }
        if ids.iter().all(|i| app.holds(i)) {
            return;
        }
        let Ok(n) = tokio::time::timeout_at(deadline, conn.read(&mut buf)).await else {
            panic!("the app never got {ids:?}; the syncer offered it {:?}", app.offered)
        };
        let n = n.unwrap();
        assert!(n > 0, "the syncer hung up");
        let out = sync.receive(app, "syncer", &buf[..n]);
        assert!(out.close.is_empty(), "{:?}", out.close);
        for (_, bytes) in out.send {
            conn.write_all(&bytes).await.unwrap();
        }
    }
}

/// An app's own syncer and the default one, both mine, know a ntwk's scope by the same name, its id's
/// bare hex: each takes up what the other has, and then they push
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_apps_syncer_and_this_one_name_a_ntwk_the_same() {
    let keys = tempfile::tempdir().unwrap();
    let a = peer(keys.path()).await;
    let seed = std::fs::read_to_string(keys.path().join("ntwk-me.key")).unwrap();
    let seed: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap()).collect();
    let mut app = App::new(SigningKey::from_bytes(&seed.try_into().unwrap()));
    assert_eq!(ntwk_sync::App::key(&app), a.syncer.key());

    let k = SigningKey::from_bytes(&[6; 32]);
    let (ours, project) = (event(&k, None, "kind chat\nname ours\n"), event(&k, None, "kind project\nname theirs\n"));
    let ticket = event(&k, Some(&project.0), "kind ticket\n");
    a.admit(&ours).await;
    app.store(&project);
    app.store(&ticket);

    let mut sync = ntwk_sync::Sync::new();
    let mut conn = TcpStream::connect(&a.listen).await.unwrap();
    for (_, bytes) in sync.open(&mut app, "syncer", true, &[]).send {
        conn.write_all(&bytes).await.unwrap();
    }
    // the syncer's ntwk reaches the app, and the app's the syncer's node
    until_app_holds(&mut app, &mut sync, &mut conn, &[&ours.0]).await;
    let late = event(&k, Some(&project.0), "pushed by the app");
    app.store(&late);
    let (live, here) = (event(&k, Some(&project.0), "pushed by the syncer"), event(&k, Some(&ours.0), "and in its own"));
    a.admit(&live).await;
    a.admit(&here).await;
    until_app_holds(&mut app, &mut sync, &mut conn, &[&live.0, &here.0]).await;
    until_all_hold(&[&a], 6 + VOUCH).await;
    assert!(a.has(&[project.0, ticket.0, late.0]).await.iter().all(|&h| h));

    let status = a.syncer.status().await.unwrap();
    assert!(status.contains(&format!("machine {} 2 events", &bare(&ours.0)[..16])), "{status}");
}

/// Someone else's node: it syncs nothing with mine until we both name a machine to sync with each
/// other's key, and then only that machine, live too
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_key_syncs_only_the_machine_shared_with_it() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, other) = (peer(mine.path()).await, peer(theirs.path()).await);
    assert_ne!(a.syncer.key(), other.syncer.key());
    let k = SigningKey::from_bytes(&[3; 32]);
    let shared = event(&k, None, "kind chat\nname shared\n");
    let private = event(&k, None, "kind chat\nname private\n");
    a.admit(&shared).await;
    a.admit(&event(&k, Some(&shared.0), "in shared")).await;
    a.admit(&private).await;
    a.admit(&event(&k, Some(&private.0), "in private")).await;

    other.syncer.add_peer(&a.listen).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(other.head().await, VOUCH, "a key no rule names gets nothing");

    a.syncer.sync(&shared.0, &[other.syncer.key().to_string()]).await.unwrap();
    other.syncer.sync(&shared.0, &[a.syncer.key().to_string()]).await.unwrap();
    // the other node reconnects on its next tick, and takes the shared machine only
    until_all_hold(&[&other], 2 + VOUCH).await;
    assert_eq!(other.has(&[shared.0.clone(), private.0.clone()]).await, vec![true, false]);

    // live: the shared machine's new events reach it, the private one's don't
    a.admit(&event(&k, Some(&private.0), "still private")).await;
    let live = event(&k, Some(&shared.0), "live in shared");
    a.admit(&live).await;
    until_all_hold(&[&other], 3 + VOUCH).await;
    assert_eq!(other.has(&[live.0.clone()]).await, vec![true]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(other.head().await, 3 + VOUCH);
}

/// My own nodes, not syncing everything: only the machine both name
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_nodes_can_sync_just_one_machine() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = (peer_with(keys.path(), false).await, peer_with(keys.path(), false).await);
    let k = SigningKey::from_bytes(&[4; 32]);
    let (x, y) = (event(&k, None, "kind chat\nname x\n"), event(&k, None, "kind chat\nname y\n"));
    a.admit(&x).await;
    a.admit(&y).await;
    a.syncer.add_peer(&b.listen).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(b.head().await, VOUCH, "nothing named, nothing synced");

    // b joins x: it has none of x's events yet
    a.syncer.sync(&x.0, &[]).await.unwrap();
    b.syncer.sync(&x.0, &[]).await.unwrap();
    until_all_hold(&[&b], 1 + VOUCH).await;
    assert_eq!(b.has(&[x.0.clone(), y.0.clone()]).await, vec![true, false]);
}

/// The id of a person's vouch for a node, as anyone who knows both keys can work it out
fn vouch_id(person: &str, node: &str) -> String {
    let body = format!("kind node\nkey {node}\n");
    let t = format!("evt 1\nauthor ed25519:{person}\nbody {}\n{body}", body.len());
    format!("sha256:{}", hex(&Sha256::digest(t.as_bytes())))
}

/// Each node's vouch is in its store, reaches my other nodes, and is one event however often the node
/// starts. My other node can tell whose each of them is; someone else's isn't mine
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_nodes_learn_of_each_other_by_their_vouches() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b, other) = (peer(mine.path()).await, peer(mine.path()).await, peer(theirs.path()).await);
    let me = a.syncer.key().to_string();
    let mut vouches = Vec::new();
    for p in [&a, &b, &other] {
        vouches.push(vouch_id(&me, &p.host.node_key().await.unwrap().key));
    }
    assert_eq!(a.has(&vouches).await, vec![true, false, false]);
    a.syncer.add_peer(&b.listen).await.unwrap();
    until_all_hold(&[&a, &b], 2 * VOUCH).await;
    assert_eq!(a.has(&vouches).await, vec![true, true, false]);
    assert_eq!(b.has(&vouches).await, vec![true, true, false]);

    // a's folder, started again: the same node, and the same vouch, which it holds already
    let again = peer_in(a.home.clone(), mine.path(), false).await;
    assert_eq!(again.host.node_key().await.unwrap(), a.host.node_key().await.unwrap());
    assert_eq!(again.head().await, 2 * VOUCH);
}

/// A package on its own, as an actor, by its handle
async fn package(commands: &mpsc::UnboundedSender<TheaterCommand>, wasm: &[u8], handlers: Vec<HandlerConfig>) -> ActorHandle {
    let manifest = ManifestConfig {
        name: "app".into(),
        version: "0.1.0".into(),
        package: "app.wasm".into(),
        description: None,
        long_description: None,
        initial_state: None,
        static_package: false,
        permission_policy: Default::default(),
        handlers,
    };
    let (response_tx, set_up) = oneshot::channel();
    let spawn = TheaterCommand::SpawnActor {
        actor_id: None,
        wasm_bytes: wasm.to_vec(),
        name: Some("app".into()),
        manifest: Some(manifest),
        init_state: default_init_state(),
        wait: true,
        response_tx,
        subscription_tx: None,
        parent_id: None,
    };
    commands.send(spawn).unwrap();
    let actor_id = set_up.await.unwrap().unwrap();
    let (response_tx, handle) = oneshot::channel();
    commands.send(TheaterCommand::GetActorHandle { actor_id, response_tx }).unwrap();
    handle.await.unwrap().unwrap()
}

/// An app beside a node asks for the node's key and signs with it, through ntwk-client's own calls,
/// if it's granted the name; and what it signs is the node's, not the person's
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_signs_as_its_node() {
    let (home, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let builder = ntwk_host::Builder::with_keys(home.path(), keys.path());
    let commands = builder.commands();
    let host = builder.start().await.unwrap();
    let own = host.node_key().await.unwrap();
    let wasm = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../build/ntwk-client.wasm")).unwrap();
    let publish = |app: ActorHandle, name: String| async move {
        let none = Value::Option { inner_type: ValueType::String, value: None };
        let no_parents = Value::List { elem_type: ValueType::String, items: vec![] };
        ntwk_host::call(&app, "ntwk:client/node.publish", vec![Value::String(name), none, no_parents, bytes(b"kind output\n")]).await
    };
    for (grant, may) in [(own.name.as_str(), true), ("ntwk-me", false)] {
        let app = package(&commands, &wasm, vec![HandlerConfig::unit("rpc"), ntwk_host::keys(&[grant])]).await;
        ntwk_host::call(&app, "ntwk:client/node.use", vec![Value::String(host.node().to_string())]).await.unwrap();
        let Value::Record { fields, .. } = ntwk_host::call(&app, "ntwk:client/identity.node-key", vec![]).await.unwrap() else { panic!("not a node-key") };
        assert_eq!(fields.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(), [Value::String(own.name.clone()), Value::String(own.key.clone())]);
        match publish(app, own.name.clone()).await {
            Ok(Value::String(id)) if may => {
                let t = format!("evt 1\nauthor {}\nbody 12\nkind output\n", own.key);
                assert_eq!(id, format!("sha256:{}", hex(&Sha256::digest(t.as_bytes()))));
            }
            Err(e) if !may => assert!(e.contains("not granted"), "{e}"),
            r => panic!("granted {grant}: {r:?}"),
        }
    }
}

/// How far its node's log goes, as an app asks it through ntwk-client: nothing at first, then all it stored
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_asks_how_much_its_node_has() {
    let (home, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let builder = ntwk_host::Builder::with_keys(home.path(), keys.path());
    let commands = builder.commands();
    let host = builder.start().await.unwrap();
    let wasm = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../build/ntwk-client.wasm")).unwrap();
    let app = package(&commands, &wasm, vec![HandlerConfig::unit("rpc"), ntwk_host::keys(&[])]).await;
    let head = || ntwk_host::call(&app, "ntwk:client/log.head", vec![]);
    assert!(head().await.is_err(), "it has no node yet");
    ntwk_host::call(&app, "ntwk:client/node.use", vec![Value::String(host.node().to_string())]).await.unwrap();
    assert_eq!(head().await, Ok(Value::U64(0)));
    let k = SigningKey::from_bytes(&[5; 32]);
    let g = event(&k, None, "kind chat\nname a\n");
    for (e, n) in [(&g, 1), (&event(&k, Some(&g.0), "hi\n"), 2), (&g, 2)] {
        ntwk_host::call(&app, "ntwk:client/node.admit", vec![bytes(&[e.1.as_slice(), &e.2].concat())]).await.unwrap();
        assert_eq!(head().await, Ok(Value::U64(n)), "one it has isn't stored again");
    }
}

// ── many nodes of one person, and peers that don't read ─────────────────────

/// The key a folder of keys has for the person
fn person(keys: &std::path::Path) -> SigningKey {
    let seed = std::fs::read_to_string(keys.join("ntwk-me.key")).unwrap();
    let seed: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap()).collect();
    SigningKey::from_bytes(&seed.try_into().unwrap())
}

/// A chat of `n` events of most of a megabyte each, on this node: more than the sockets between two
/// nodes hold, so whoever sends it all waits for its peer to read
async fn big_chat(p: &Peer, seed: u8, n: usize) -> (String, Vec<u8>, Vec<u8>) {
    let k = SigningKey::from_bytes(&[seed; 32]);
    let g = event(&k, None, &format!("kind chat\nname big {seed}\n"));
    p.admit(&g).await;
    for i in 0..n {
        p.admit(&event(&k, Some(&g.0), &format!("{i} {}", "x".repeat(900 << 10)))).await;
    }
    g
}

/// Of the bytes a peer would send, those one from before peers said how much they take would
fn as_before(bytes: &[u8]) -> Vec<u8> {
    let (mut rest, mut out) = (bytes, Vec::new());
    while !rest.is_empty() {
        let nl = rest.iter().position(|&b| b == b'\n').unwrap();
        let end = nl + 1 + std::str::from_utf8(&rest[..nl]).unwrap().parse::<usize>().unwrap();
        if !rest[nl + 1..].starts_with(b"want +") {
            out.extend_from_slice(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out
}

/// Another node of this person, connected to `to`, which asks for all it has and then never reads
/// again, as one whose machine sleeps, or that's busy, doesn't. Hold what it answers to keep it connected
async fn stops_reading(keys: &std::path::Path, to: &Peer, before: bool) -> TcpStream {
    let mut app = App::new(person(keys));
    let mut sync = ntwk_sync::Sync::new();
    // little room at this end, so it takes less to fill what's between
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(16 << 10).unwrap();
    let mut conn = socket.connect(to.listen.parse().unwrap()).await.unwrap();
    let mut out = sync.open(&mut app, "k", true, &[]);
    let mut buf = vec![0; 64 << 10];
    loop {
        let bytes: Vec<u8> = out.send.into_iter().flat_map(|(_, b)| b).collect();
        // it asks for events: that's the last it's heard of
        let asks = String::from_utf8_lossy(&as_before(&bytes)).contains("\nwant ");
        conn.write_all(&if before { as_before(&bytes) } else { bytes }).await.unwrap();
        if asks {
            return conn;
        }
        let n = tokio::time::timeout(Duration::from_secs(10), conn.read(&mut buf)).await.expect("the syncer answers").unwrap();
        out = sync.receive(&mut app, "k", &buf[..n]);
        assert!(out.close.is_empty(), "{:?}", out.close);
    }
}

/// Wait until a node's status satisfies this
async fn until_status(p: &Peer, within: u64, what: &str, ok: impl Fn(&str) -> bool) {
    let mut last = String::new();
    let seen = tokio::time::timeout(Duration::from_secs(within), async {
        loop {
            last = p.syncer.status().await.unwrap();
            if ok(&last) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(seen.is_ok(), "never: {what}; the last status was\n{last}");
}

fn incoming(status: &str) -> usize {
    status.lines().filter(|l| l.starts_with("incoming ")).count()
}

/// Two nodes of one person sync through a third at once, each getting what the other says; and one can
/// go and come back while the other stays
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_of_my_nodes_sync_with_a_third_at_once() {
    let keys = tempfile::tempdir().unwrap();
    let (k, a, b) = (peer(keys.path()).await, peer(keys.path()).await, peer(keys.path()).await);
    let c = SigningKey::from_bytes(&[7; 32]);
    let g = event(&c, None, "kind chat\nname both\n");
    k.admit(&g).await;
    let (x, y) = tokio::join!(a.syncer.add_peer(&k.listen), b.syncer.add_peer(&k.listen));
    x.and(y).unwrap();
    until_all_hold(&[&k, &a, &b], 1 + 3 * VOUCH).await;
    a.admit(&event(&c, Some(&g.0), "from a")).await;
    b.admit(&event(&c, Some(&g.0), "from b")).await;
    until_all_hold(&[&k, &a, &b], 3 + 3 * VOUCH).await;

    let home = a.home.clone();
    a.commands.send(TheaterCommand::ShutdownRuntime).unwrap();
    drop(a);
    until_status(&k, 10, "one of them gone", |s| incoming(s) == 1).await;
    b.admit(&event(&c, Some(&g.0), "while a was away")).await;
    let a = peer_in(home, keys.path(), true).await;
    a.syncer.add_peer(&k.listen).await.unwrap();
    until_all_hold(&[&k, &a, &b], 4 + 3 * VOUCH).await;
    a.admit(&event(&c, Some(&g.0), "a again")).await;
    b.admit(&event(&c, Some(&g.0), "b still")).await;
    until_all_hold(&[&k, &a, &b], 6 + 3 * VOUCH).await;
}

/// A node of mine that stops reading holds up no other: another connects and gets everything, a peer that
/// goes is seen to, and what's new still goes round
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_stops_reading_holds_up_no_other() {
    one_that_stops_reading(false, 5).await
}

/// The same for one from before peers said how much they take: it's dropped, which takes a little longer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_node_that_stops_reading_is_dropped() {
    one_that_stops_reading(true, 20).await
}

async fn one_that_stops_reading(before: bool, within: u64) {
    let keys = tempfile::tempdir().unwrap();
    let (k, b) = (peer(keys.path()).await, peer(keys.path()).await);
    let big = big_chat(&k, 8, 7).await;
    let idle = TcpStream::connect(&k.listen).await.unwrap();
    until_status(&k, 5, "the idle one connected", |s| incoming(s) == 1).await;
    let stopped = stops_reading(keys.path(), &k, before).await;
    drop(idle);
    until_status(&k, within, "the one that went is gone", |s| !s.contains("connecting")).await;

    b.syncer.add_peer(&k.listen).await.unwrap();
    until_status(&b, within, "connected", |s| s.contains(&format!("{} {} syncing", k.listen, &k.syncer.key()[..8]))).await;
    until_all_hold(&[&k, &b], 8 + 2 * VOUCH).await;
    b.admit(&event(&SigningKey::from_bytes(&[8; 32]), Some(&big.0), "still going")).await;
    until_all_hold(&[&k, &b], 9 + 2 * VOUCH).await;
    drop(stopped);
}

/// Two nodes that each have more for the other than the sockets between them hold: neither can wait for
/// the other to read before it reads itself
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_with_a_lot_for_each_other_both_get_it() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = (peer(keys.path()).await, peer(keys.path()).await);
    big_chat(&a, 9, 8).await;
    big_chat(&b, 10, 8).await;
    a.syncer.add_peer(&b.listen).await.unwrap();
    until_all_hold(&[&a, &b], 18 + 2 * VOUCH).await;
}

/// A call into an actor has 300 s, waiting on a send included, and one that takes longer traps when the
/// send ends. So a peer that doesn't read for longer than that, and then goes, would end the syncer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "takes over five minutes: run it after changing how the syncer sends"]
async fn a_node_that_doesnt_read_for_minutes_and_goes_ends_nothing() {
    let keys = tempfile::tempdir().unwrap();
    let k = peer(keys.path()).await;
    big_chat(&k, 11, 7).await;
    let stopped = stops_reading(keys.path(), &k, true).await;
    tokio::time::sleep(Duration::from_secs(310)).await;
    drop(stopped);
    tokio::time::sleep(Duration::from_secs(2)).await;
    until_status(&k, 10, "still there", |s| s.contains("everything")).await;
}

// ── addresses that don't answer ─────────────────────────────────────────────

/// An address where connecting is never answered, as with a machine that's off or behind a firewall: a
/// listener whose queue is full, so what else comes is dropped. It needs no network, or a route that
/// happens to go nowhere. Hold it to keep it so
struct Silent {
    address: String,
    _listener: tokio::net::TcpListener,
    _queued: Vec<TcpStream>,
}

async fn silent() -> Silent {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let mut queued = Vec::new();
    while let Ok(conn) = tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(&address)).await {
        queued.push(conn.unwrap());
        assert!(queued.len() < 100, "the queue never fills");
    }
    Silent { address, _listener: listener, _queued: queued }
}

/// Peers whose address doesn't answer hold up no other: one that does is connected to and synced with,
/// and callers are answered, all the while they're tried
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_that_doesnt_answer_holds_up_no_other() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = (peer(keys.path()).await, peer(keys.path()).await);
    let (down, also_down) = (silent().await, silent().await);
    let start = Instant::now();
    for address in [&down.address, &also_down.address, &b.listen] {
        a.syncer.add_peer(address).await.unwrap();
    }
    // the first try isn't over, and that shows
    let status = a.syncer.status().await.unwrap();
    assert!(status.contains(&format!("peer {} connecting\n", down.address)), "{status}");
    // a try takes 10 s: the one that's up would be connected to after both, and calls would wait as long. These
    // bounds leave room for a busy machine
    until_status(&a, 10, "connected to the one that's up", |s| s.contains(&format!("{} {} syncing", b.listen, &b.syncer.key()[..8]))).await;
    assert!(start.elapsed() < Duration::from_secs(10), "connecting to the one that's up took {:?}", start.elapsed());

    // longer than one try takes, so it's seen between tries too
    let k = SigningKey::from_bytes(&[12; 32]);
    let g = event(&k, None, "kind chat\nname up\n");
    b.admit(&g).await;
    let (mut n, mut slowest) = (1, Duration::ZERO);
    while start.elapsed() < Duration::from_secs(15) {
        let asked = Instant::now();
        b.admit(&event(&k, Some(&g.0), &format!("message {n}"))).await;
        n += 1;
        until_all_hold(&[&a, &b], n + 2 * VOUCH).await;
        a.syncer.status().await.unwrap();
        slowest = slowest.max(asked.elapsed());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(slowest < Duration::from_secs(5), "an event and a call took {slowest:?}");
    let status = a.syncer.status().await.unwrap();
    assert!(status.contains(&format!("peer {} not connected\n", down.address)), "{status}");
}

/// A peer that isn't up when it's listed is connected to once it is, and again after it goes
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_that_comes_and_goes_is_connected_to_again() {
    let keys = tempfile::tempdir().unwrap();
    let a = peer(keys.path()).await;
    let address = ntwk_syncer::free_address().unwrap();
    a.syncer.add_peer(&address).await.unwrap();
    // refused at least once
    tokio::time::sleep(Duration::from_secs(1)).await;
    let listener = tokio::net::TcpListener::bind(&address).await.unwrap();
    for _ in 0..2 {
        let (mut conn, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await.expect("it connects").unwrap();
        // and it's the syncer's to talk on
        let said = tokio::time::timeout(Duration::from_secs(5), conn.read(&mut [0; 64])).await.expect("it says hello").unwrap();
        assert!(said > 0);
        until_status(&a, 5, "connecting to it", |s| s.contains(&format!("peer {address} connecting"))).await;
    }
}
