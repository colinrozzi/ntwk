//! The peers folder: who is listed in it, however the processes that were ended.
//!
//! Build the node and the syncer first (../build.sh).

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ntwk_host::Host;
use ntwk_syncer::{Options, Syncer};

/// Set for [`a_process_to_kill`]: the folder it's to work in
const IN: &str = "NTWK_TEST_PEERS_IN";

/// A node and its syncer, listed in `dir`/peers
async fn up(dir: &Path, home: &str) -> (Host, Syncer, String) {
    let listen = ntwk_syncer::free_address().unwrap();
    let host = ntwk_host::Builder::with_keys(dir.join(home), dir.join("keys")).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await.unwrap();
    let opts = Options { listen: listen.clone(), peers_dir: Some(dir.join("peers")), peers: Vec::new(), everything: true, sync: Vec::new() };
    let syncer = ntwk_syncer::start(&host, opts).await.unwrap();
    (host, syncer, listen)
}

/// Every address in the folder, as any reader of it sees them
fn listed(dir: &Path) -> Vec<String> {
    let Ok(files) = std::fs::read_dir(dir.join("peers")) else { return Vec::new() };
    let mut all: Vec<String> = files.filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok()).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    all.sort();
    all
}

async fn until(what: &str, dir: &Path, ok: impl Fn(&[String]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ok(&listed(dir)) {
        assert!(Instant::now() < deadline, "{what}: the folder has {:?}", listed(dir));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Killed at the end of the test, however it ends
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Not a test of its own: what [`a_killed_process_is_taken_off_the_list`] starts, and kills
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_to_kill() {
    let Some(dir) = std::env::var_os(IN) else { return };
    let _up = up(Path::new(&dir), "killed").await;
    tokio::time::sleep(Duration::from_secs(120)).await;
}

/// A process that's killed can't take its address off the list: the others do. They leave the ones that
/// are up, and what a person listed, whether or not it answers
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_process_is_taken_off_the_list() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir(dir.join("peers")).unwrap();
    // a tunnel to another machine, say, that's down for now
    let by_hand = ntwk_syncer::free_address().unwrap();
    std::fs::write(dir.join("peers/box"), format!("{by_hand}\n")).unwrap();

    let me = std::env::current_exe().unwrap();
    let mut killed = Process(Command::new(me).args(["--exact", "a_process_to_kill"]).env(IN, dir).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    until("a process lists itself", dir, |all| all.len() == 2).await;
    let its = listed(dir).into_iter().find(|a| *a != by_hand).unwrap();

    let (_a, _a_syncer, a) = up(dir, "a").await;
    let (_b, b_syncer, b) = up(dir, "b").await;
    // two of the syncers' looks at the folder, and more
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut all = vec![its.clone(), by_hand.clone(), a.clone(), b.clone()];
    all.sort();
    assert_eq!(listed(dir), all, "everyone up stays listed");

    killed.0.kill().unwrap(); // SIGKILL
    killed.0.wait().unwrap();
    until("the killed one goes", dir, |all| !all.contains(&its)).await;
    let mut left = vec![by_hand.clone(), a.clone()];
    left.sort();
    drop(b_syncer);
    until("one that ends takes itself off", dir, |all| all == left).await;
}
