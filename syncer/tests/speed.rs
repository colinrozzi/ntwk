//! What encryption costs inside an actor: the handshake, and events on their way, each beside the same in plain.
//! It measures, and checks only that everything arrives.
//!
//!     cargo test --release --test speed -- --ignored --nocapture
//!
//! Build the node and the syncer first (../build.sh).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer, SigningKey};
use ntwk_host::theater::pack_bridge::Value;
use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn up(dir: &Path, home: &str) -> (Host, Syncer, String) {
    let listen = ntwk_syncer::free_address().unwrap();
    let host = ntwk_host::Builder::with_keys(dir.join(home), dir.join("keys")).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: None, peers: Vec::new(), everything: true, sync: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    (host, syncer, listen)
}

/// A peer outside any actor, with nothing to sync: the person's own key, shown with no vouch
struct Native {
    key: SigningKey,
    n: u64,
}

impl ntwk_sync::App for Native {
    fn key(&self) -> String {
        hex(self.key.verifying_key().as_bytes())
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        Ok(self.key.sign(data).to_bytes())
    }
    fn nonce(&mut self) -> String {
        self.n += 1;
        format!("{:032x}", self.n)
    }
    fn random(&mut self) -> Result<[u8; 32], String> {
        self.n += 1;
        // not random: it only has to be a key
        Ok(SigningKey::from_bytes(&[self.n as u8; 32]).verifying_key().to_bytes())
    }
    fn knows(&self, _: &str) -> bool {
        true
    }
    fn offer(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn ids(&self, _: &str, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn scopes_of(&self, _: &[u8]) -> Vec<String> {
        Vec::new()
    }
    fn get(&mut self, _: &[String]) -> Vec<(String, Vec<u8>)> {
        Vec::new()
    }
    fn admit(&mut self, _: &[u8]) -> Result<String, String> {
        Err("none".to_string())
    }
}

/// From a connection that's up to both having proved their keys: the actor's first word after it has
async fn handshake(app: &mut Native, to: &str, expect: &[String]) -> Duration {
    let mut conn = TcpStream::connect(to).await.unwrap();
    conn.set_nodelay(true).unwrap();
    let mut sync = ntwk_sync::Sync::new();
    let start = Instant::now();
    let mut out = sync.open(app, "c", true, expect);
    let mut buf = vec![0; 64 << 10];
    let mut proved = false;
    loop {
        for (_, b) in out.send {
            conn.write_all(&b).await.unwrap();
        }
        let n = conn.read(&mut buf).await.unwrap();
        assert!(n > 0, "it hung up");
        if proved {
            return start.elapsed();
        }
        out = sync.receive(app, "c", &buf[..n]);
        assert!(out.close.is_empty(), "{:?}", out.close);
        // it has proved its key, and has been sent ours: what comes next, it says once it has checked that
        proved = sync.peers()[0].key.is_some();
    }
}

fn median(mut all: Vec<Duration>) -> Duration {
    all.sort();
    all[all.len() / 2]
}

/// A chat of this many events of this size on this node
async fn chat(host: &Host, events: usize, size: usize) {
    let k = SigningKey::from_bytes(&[3; 32]);
    let author = ntwk_event::key_from_hex(&hex(k.verifying_key().as_bytes()));
    let genesis = ntwk_event::encode(None, &author, &[], b"kind chat\nname speed\n").unwrap();
    let g = ntwk_event::id_of(&genesis);
    let rest = (0..events).map(|i| ntwk_event::encode(Some(&g), &author, &[g.clone()], format!("{i} {}", "x".repeat(size)).as_bytes()).unwrap());
    for text in std::iter::once(genesis.clone()).chain(rest) {
        let sig = k.sign(ntwk_event::to_sign(&ntwk_event::id_of(&text)).as_bytes()).to_bytes().to_vec();
        let ev = Value::Record { type_name: "signed-event".into(), fields: vec![("sig".into(), Value::Bytes(sig)), ("text".into(), Value::Bytes(text))] };
        ntwk_host::call(host.node_handle(), "ntwk:core/ntwk-node.admit", vec![ev]).await.unwrap();
    }
}

/// How long a fresh node takes to get a chat from another
async fn sync(events: usize, size: usize, encrypt: bool) -> Duration {
    let dir = tempfile::tempdir().unwrap();
    let ((a, sa, listen), (b, sb, _)) = (up(dir.path(), "a").await, up(dir.path(), "b").await);
    chat(&a, events, size).await;
    sa.add_peer(&b.node_key().await.unwrap().key).await.unwrap();
    let line = if encrypt { format!("{listen} {}", a.node_key().await.unwrap().key) } else { listen };
    let start = Instant::now();
    sb.add_peer(&line).await.unwrap();
    // the chat, its genesis, and a vouch for each node
    loop {
        match ntwk_host::call(b.node_handle(), "ntwk:core/ntwk-node.head", vec![]).await.unwrap() {
            Value::U64(n) if n >= events as u64 + 3 => break,
            _ => tokio::time::sleep(Duration::from_millis(2)).await,
        }
        assert!(start.elapsed() < Duration::from_secs(60), "it never got there");
    }
    let took = start.elapsed();
    assert_eq!(sb.status().await.unwrap().contains("encrypted"), encrypt);
    took
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "it measures, for a minute: run it alone, in release"]
async fn what_encryption_costs() {
    let dir = tempfile::tempdir().unwrap();
    let (host, syncer, listen) = up(dir.path(), "a").await;
    let seed = std::fs::read_to_string(dir.path().join("keys/ntwk-me.key")).unwrap();
    let seed: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&seed.trim()[2 * i..2 * i + 2], 16).unwrap()).collect();
    let mut app = Native { key: SigningKey::from_bytes(&seed.try_into().unwrap()), n: 0 };
    syncer.add_peer(&format!("ed25519:{}", ntwk_sync::App::key(&app))).await.unwrap();
    let key = vec![host.node_key().await.unwrap().key["ed25519:".len()..].to_string()];

    let mut took: BTreeMap<bool, Vec<Duration>> = BTreeMap::new();
    for i in 0..202 {
        let encrypt = i % 2 == 1;
        let t = handshake(&mut app, &listen, if encrypt { &key } else { &[] }).await;
        // the first of each isn't warm
        if i > 1 {
            took.entry(encrypt).or_default().push(t);
        }
    }
    println!("\nhandshake, connection up to both keys proved (median of 100):");
    println!("  plain {:?}, encrypted {:?}", median(took.remove(&false).unwrap()), median(took.remove(&true).unwrap()));
    drop((host, syncer));

    for (events, size) in [(32, 900 << 10), (1000, 300)] {
        let mut took: BTreeMap<bool, Vec<Duration>> = BTreeMap::new();
        for i in 0..6 {
            took.entry(i % 2 == 1).or_default().push(sync(events, size, i % 2 == 1).await);
        }
        let mb = (events * size) as f64 / 1e6;
        println!("{events} events of {size} bytes, {mb:.1} MB, to a fresh node (median of 3):");
        for (encrypt, all) in took {
            let (least, most) = (*all.iter().min().unwrap(), *all.iter().max().unwrap());
            let t = median(all);
            println!("  {} {t:?} ({least:?} to {most:?}), {:.1} MB/s, {:.0} events/s", if encrypt { "encrypted" } else { "plain    " }, mb / t.as_secs_f64(), events as f64 / t.as_secs_f64());
        }
    }
}
