//! What two nodes take to sync big events. A test of its own process, as what it measures is the process's.
//!
//! Build the node and the syncer first (../build.sh).

use std::path::Path;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use ntwk_host::theater::pack_bridge::Value;
use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};

const EVENTS: u64 = 8;
const SIZE: usize = 900 << 10;

/// The most memory this process has had, in MB
fn peak() -> u64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) }, 0);
    // bytes on macOS, KB on Linux
    u.ru_maxrss as u64 / if cfg!(target_os = "macos") { 1 << 20 } else { 1 << 10 }
}

async fn up(dir: &Path, home: &str) -> (Host, Syncer, String) {
    let listen = ntwk_syncer::free_address().unwrap();
    let host = ntwk_host::Builder::with_keys(dir.join(home), dir.join("keys")).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: None, peers: Vec::new(), everything: true, sync: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    (host, syncer, listen)
}

/// A chat of [`EVENTS`] events of [`SIZE`] bytes, by the key of this seed
async fn big_chat(host: &Host, seed: u8) {
    let k = SigningKey::from_bytes(&[seed; 32]);
    let author = ntwk_event::key_from_hex(&k.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>());
    let genesis = ntwk_event::encode(None, &author, &[], b"kind chat\nname big\n").unwrap();
    let g = ntwk_event::id_of(&genesis);
    let mut events = vec![genesis];
    events.extend((0..EVENTS).map(|i| ntwk_event::encode(Some(&g), &author, &[g.clone()], format!("{i} {}", "x".repeat(SIZE)).as_bytes()).unwrap()));
    for text in events {
        let sig = k.sign(ntwk_event::to_sign(&ntwk_event::id_of(&text)).as_bytes()).to_bytes().to_vec();
        let ev = Value::Record { type_name: "signed-event".into(), fields: vec![("sig".into(), Value::Bytes(sig)), ("text".into(), Value::Bytes(text))] };
        ntwk_host::call(host.node_handle(), "ntwk:core/ntwk-node.admit", vec![ev]).await.unwrap();
    }
}

async fn head(host: &Host) -> u64 {
    match ntwk_host::call(host.node_handle(), "ntwk:core/ntwk-node.head", vec![]).await.unwrap() {
        Value::U64(n) => n,
        v => panic!("head: {v:?}"),
    }
}

/// An actor's memory never shrinks, so what one event takes on its way through, each actor keeps. As a
/// `Value` for each byte, that was 100 MB and more in each of the eight memories here, 1 GB in all
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn big_events_dont_take_a_value_for_each_byte() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _syncer, listen) = up(dir.path(), "a").await;
    let (b, syncer, _) = up(dir.path(), "b").await;
    big_chat(&a, 1).await;
    big_chat(&b, 2).await;
    syncer.add_peer(&listen).await.unwrap();
    // each its own chat and the other's, and a vouch for each node
    let all = 2 * (EVENTS + 1) + 2;
    let held = async {
        while head(&a).await < all || head(&b).await < all {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(120), held).await.expect("both hold everything");
    let peak = peak();
    println!("peak: {peak} MB");
    assert!(peak < 600, "{peak} MB, for events of {} MB in all", 2 * EVENTS as usize * SIZE >> 20);
}
