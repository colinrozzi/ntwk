//! Nodes that name each other's keys in their peers folders: what goes between them is encrypted, and only
//! those named get in (docs/encrypted-sync.md). Each node has a folder of its own, as on a machine of its own.
//!
//! Build the node and the syncer first (../build.sh).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use ntwk_host::theater::pack_bridge::Value;
use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Peer {
    host: Host,
    syncer: Syncer,
    listen: String,
    /// its node's key, as `ntwk key` prints it
    key: String,
    folder: PathBuf,
}

impl Peer {
    async fn up(dir: &Path, name: &str) -> Peer {
        let listen = ntwk_syncer::free_address().unwrap();
        let folder = dir.join(name).join("peers");
        let host = ntwk_host::Builder::with_keys(dir.join(name).join("home"), dir.join("keys")).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
        let opts = Options { listen: listen.clone(), peers_dir: Some(folder.clone()), peers: Vec::new(), everything: true, sync: Vec::new() };
        let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
        let key = host.node_key().await.unwrap().key;
        Peer { host, syncer, listen, key, folder }
    }

    /// A person writes a line in a file of the folder, or removes the file
    fn lists(&self, file: &str, line: Option<&str>) {
        match line {
            Some(l) => std::fs::write(self.folder.join(file), format!("{l}\n")).unwrap(),
            None => std::fs::remove_file(self.folder.join(file)).unwrap(),
        }
    }

    async fn admit(&self, (sig, text): &(Vec<u8>, Vec<u8>)) {
        let ev = Value::Record { type_name: "signed-event".into(), fields: vec![("sig".into(), Value::Bytes(sig.clone())), ("text".into(), Value::Bytes(text.clone()))] };
        ntwk_host::call(self.host.node_handle(), "ntwk:core/ntwk-node.admit", vec![ev]).await.unwrap();
    }

    async fn head(&self) -> u64 {
        match ntwk_host::call(self.host.node_handle(), "ntwk:core/ntwk-node.head", vec![]).await.unwrap() {
            Value::U64(n) => n,
            v => panic!("head: {v:?}"),
        }
    }

    async fn until(&self, what: &str, ok: impl Fn(&str) -> bool) {
        let mut last = String::new();
        let seen = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                last = self.syncer.status().await.unwrap();
                if ok(&last) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        assert!(seen.await.is_ok(), "never: {what}; the last status was\n{last}");
    }

    async fn until_holds(&self, n: u64) {
        let held = tokio::time::timeout(Duration::from_secs(20), async {
            while self.head().await < n {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        if held.await.is_err() {
            panic!("it has {} events, not {n}\n{}", self.head().await, self.syncer.status().await.unwrap());
        }
    }
}

fn chat(name: &str) -> (Vec<u8>, Vec<u8>) {
    let k = SigningKey::from_bytes(&[9; 32]);
    let author = ntwk_event::key_from_hex(&k.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>());
    let text = ntwk_event::encode(None, &author, &[], format!("kind chat\nname {name}\n").as_bytes()).unwrap();
    (k.sign(ntwk_event::to_sign(&ntwk_event::id_of(&text)).as_bytes()).to_bytes().to_vec(), text)
}

/// A way to `to` that keeps all that goes through it: what someone in between sees
async fn tapped(to: &str) -> (String, Arc<Mutex<Vec<u8>>>) {
    let (listener, to) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), to.to_string());
    let (address, seen) = (listener.local_addr().unwrap().to_string(), Arc::new(Mutex::new(Vec::new())));
    let keeps = seen.clone();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            let Ok(far) = TcpStream::connect(&to).await else { continue };
            let ((nr, nw), (fr, fw)) = (near.into_split(), far.into_split());
            for (mut r, mut w) in [(nr, fw), (fr, nw)] {
                let keeps = keeps.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0; 64 << 10];
                    while let Ok(n @ 1..) = r.read(&mut buf).await {
                        keeps.lock().unwrap().extend_from_slice(&buf[..n]);
                        if w.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        }
    });
    (address, seen)
}

fn saw(seen: &Mutex<Vec<u8>>, what: &str) -> bool {
    seen.lock().unwrap().windows(what.len()).any(|w| w == what.as_bytes())
}

/// Two nodes sync in plain, then their files get keys: they're connected again encrypted, and a node that
/// isn't listed stays out. Taking a line out closes what's open, and putting it back opens it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodes_that_name_each_others_keys_are_encrypted() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (Peer::up(dir.path(), "a").await, Peer::up(dir.path(), "b").await);
    let (address, seen) = tapped(&b.listen).await;
    a.lists("b", Some(&address));
    a.admit(&chat("the first")).await;
    // a vouch for each node, and the chat
    b.until_holds(3).await;
    a.until("plain", |s| s.contains("in plain")).await;
    assert!(saw(&seen, "the first"));

    // a names b's key, and b doesn't have a's yet
    seen.lock().unwrap().clear();
    a.lists("b", Some(&format!("{address} {}", b.key)));
    a.until("the plain one closed", |s| !s.contains("in plain")).await;
    a.admit(&chat("the second")).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.head().await, 3, "not listed, so not let in, and not in plain either");
    b.lists("a", Some(&a.key));
    b.until_holds(4).await;
    a.until("encrypted", |s| s.contains("encrypted")).await;
    b.until("encrypted", |s| s.contains("encrypted")).await;
    b.admit(&chat("the third")).await;
    a.until_holds(5).await;
    for what in ["the second", "the third", "hello", "evt 1", &a.key[8..], &b.key[8..]] {
        assert!(!saw(&seen, what), "{what} can be read");
    }

    b.lists("a", None);
    b.until("closed", |s| !s.contains("encrypted")).await;
    a.admit(&chat("the fourth")).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.head().await, 5, "taken out, it stays out");
    b.lists("a", Some(&a.key));
    b.until_holds(6).await;

    // and at the side that connects
    a.lists("b", None);
    a.until("closed", |s| !s.contains("encrypted") && !s.contains(&address)).await;
}

/// The node there has another key than the one its line names: this one hangs up, and doesn't sync
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_with_another_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (Peer::up(dir.path(), "a").await, Peer::up(dir.path(), "b").await);
    b.lists("a", Some(&a.key));
    a.admit(&chat("not for anyone")).await;
    a.lists("b", Some(&format!("{} {}", b.listen, a.key)));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.head().await, 1, "only its own vouch");
    // a second line for the address, in plain, doesn't make it so
    a.lists("b2", Some(&b.listen));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.head().await, 1);
    a.lists("b", Some(&format!("{} {}", b.listen, b.key)));
    b.until_holds(3).await;
}

/// A line with a key that can't be read connects to nobody, least of all in plain, and the others still count.
/// Given by hand, it's an error
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_line_that_cant_be_read_is_not_plain() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (Peer::up(dir.path(), "a").await, Peer::up(dir.path(), "b").await);
    let (address, seen) = tapped(&b.listen).await;
    a.lists("b", Some(&format!("{address} {}", &b.key[..70])));
    for bad in [format!("{address} {}", &b.key[8..]), format!("{} {address}", b.key), b.key.to_uppercase(), "box".to_string()] {
        assert!(a.syncer.add_peer(&bad).await.is_err(), "{bad}");
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(seen.lock().unwrap().is_empty() && !a.syncer.status().await.unwrap().contains(&address));
    a.lists("c", Some(&b.listen));
    a.until("the other line", |s| s.contains("in plain")).await;
}
