//! Nodes in step through the default syncer: hosts in one process, each a runtime with a node and
//! a syncer, as two machines would be.
//!
//! Build the node and the syncer first (../build.sh).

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
use tokio::sync::{mpsc, oneshot};

/// Every node here has a syncer, which stores its vouch for the node as it starts: one event each,
/// that syncs like any other
const VOUCH: u64 = 1;

struct Peer {
    host: Host,
    syncer: Syncer,
    listen: String,
    home: Arc<tempfile::TempDir>,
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
    let host = ntwk_host::Builder::with_keys(home.path(), keys).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: None, peers: Vec::new(), everything, sync: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    Peer { host, syncer, listen, home }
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
    Value::List { elem_type: ValueType::U8, items: b.iter().map(|&x| Value::U8(x)).collect() }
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

/// A package on its own, as an actor: it has no init, which [`Host::spawn`] would call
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
    let setup = TheaterCommand::SetupActor {
        wasm_bytes: wasm.to_vec(),
        name: Some("app".into()),
        manifest: Some(manifest),
        init_state: default_init_state(),
        response_tx,
        subscription_tx: None,
        parent_id: None,
    };
    commands.send(setup).unwrap();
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
