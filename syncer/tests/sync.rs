//! Nodes in step through the default syncer: hosts in one process, each a runtime with a node and
//! a syncer, as two machines would be.
//!
//! Build the node and the syncer first (../build.sh).

use std::time::{Duration, Instant};

use ed25519_dalek::{Signer, SigningKey};
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};
use sha2::{Digest, Sha256};

struct Peer {
    host: Host,
    syncer: Syncer,
    listen: String,
    _home: tempfile::TempDir,
}

/// A host with a node and a syncer, its keys in `keys`
async fn peer(keys: &std::path::Path) -> Peer {
    let home = tempfile::tempdir().unwrap();
    let listen = ntwk_syncer::free_address().unwrap();
    let host = ntwk_host::Builder::with_keys(home.path(), keys).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: None, peers: Vec::new(), trust: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    Peer { host, syncer, listen, _home: home }
}

// ── events ──────────────────────────────────────────────────────────────────

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// (id, sig, text)
fn event(k: &SigningKey, sm: Option<&str>, body: &str) -> (String, Vec<u8>, Vec<u8>) {
    let mut t = format!("ntwk 1\nauthor {}\n", hex(k.verifying_key().as_bytes()));
    if let Some(sm) = sm {
        t.push_str(&format!("sm {sm}\n"));
    }
    t.push_str(&format!("body {}\n{body}", body.len()));
    let id = hex(&Sha256::digest(t.as_bytes()));
    let sig = k.sign(id.as_bytes()).to_bytes().to_vec();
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
    let deadline = Instant::now() + Duration::from_secs(20);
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
    assert_eq!(a.syncer.key(), b.syncer.key(), "one key folder, one node key");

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
    assert_eq!((a.head().await, b.head().await), (71, 71));

    a.syncer.add_peer(&b.listen).await.unwrap();
    until_all_hold(&[&a, &b], 121).await;
    assert!(a.has(&ids).await.iter().all(|&h| h) && b.has(&ids).await.iter().all(|&h| h));

    // live, both ways
    let from_b = event(&colin, Some(&lobby.0), "pushed from b");
    b.admit(&from_b).await;
    until_all_hold(&[&a, &b], 122).await;
    let from_a = event(&colin, Some(&lobby.0), "pushed from a");
    a.admit(&from_a).await;
    until_all_hold(&[&a, &b], 123).await;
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
    until_all_hold(&[&a, &b, &c], 1).await;
    c.admit(&event(&k, Some(&g.0), "back the other way")).await;
    until_all_hold(&[&a, &b, &c], 2).await;
}

/// A node with another key syncs nothing until it's trusted, and then everything
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stranger_gets_nothing_until_trusted() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, stranger) = (peer(mine.path()).await, peer(theirs.path()).await);
    assert_ne!(a.syncer.key(), stranger.syncer.key());
    let k = SigningKey::from_bytes(&[3; 32]);
    a.admit(&event(&k, None, "kind chat\nname private\n")).await;

    stranger.syncer.add_peer(&a.listen).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(stranger.head().await, 0, "an untrusted node gets nothing");

    a.syncer.trust(stranger.syncer.key()).await.unwrap();
    stranger.syncer.trust(a.syncer.key()).await.unwrap();
    // the stranger's syncer reconnects on its next tick
    until_all_hold(&[&a, &stranger], 1).await;
}
