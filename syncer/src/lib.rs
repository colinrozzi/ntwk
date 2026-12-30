//! ntwk's default syncer, and starting it beside a host's node.
//!
//! A host that wants its node kept in step with others registers [`tcp_template`] (with any other
//! addresses its own actors listen on), starts, then calls [`start`]. The syncer (actor/) does the
//! work, proving itself with the node's own key; this side finds peers on this machine through a shared folder, and nudges the syncer to
//! reconnect.
//!
//! ```ignore
//! let listen = ntwk_syncer::free_address()?;
//! let host = ntwk_host::Builder::new(home).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await?;
//! let syncer = ntwk_syncer::start(&host, ntwk_syncer::Options::local(listen)).await?;
//! ```

use std::path::PathBuf;
use std::time::Duration;

use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::config::actor_manifest::HandlerConfig;
use ntwk_host::theater::config::inheritance::{HandlerInheritance, HandlerPermissionPolicy};
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use ntwk_host::Host;
use serde::Serialize;
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};

/// The syncer, composed from actor/ (build.rs finds it)
pub const SYNCER_WASM: &[u8] = include_bytes!(env!("NTWK_WASM"));

/// How often the syncer looks for peers and reconnects
const TICK: Duration = Duration::from_secs(2);

/// The folder every node on this machine lists its syncer's address in: `$NTWK_PEERS`, or
/// `~/.local/share/ntwk/peers`
pub fn default_peers_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("NTWK_PEERS") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk/peers")
}

/// A free port on this machine's loopback, as host:port
pub fn free_address() -> Result<String, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.to_string())
}

/// The host's tcp handler: these listen addresses (the syncer's, and any of the host's own
/// actors'), and connections anywhere. Each actor's own block narrows it
pub fn tcp_template(listen: Vec<String>) -> TcpHandler {
    TcpHandler::new(TcpHandlerConfig { allowed_listen: Some(listen), allowed_connect: None, ..Default::default() })
}

pub struct Options {
    /// where the syncer listens
    pub listen: String,
    /// list this syncer there, and sync with every other one listed: none to skip
    pub peers_dir: Option<PathBuf>,
    /// peers to stay connected to, besides those
    pub peers: Vec<String>,
    /// sync every state machine with my own nodes (those my key vouches for: docs/NODE-KEYS.md)
    pub everything: bool,
    /// state machines to sync, each with the keys (64 hex) of the people whose nodes it syncs with (besides mine)
    pub sync: Vec<(String, Vec<String>)>,
}

impl Options {
    /// Listen here, and sync everything with every node of mine on this machine
    pub fn local(listen: String) -> Self {
        Options { listen, peers_dir: Some(default_peers_dir()), peers: Vec::new(), everything: true, sync: Vec::new() }
    }
}

#[derive(Serialize)]
struct Tcp {
    allowed_listen: Vec<String>,
}

/// A running syncer. Dropping it takes it out of the peers folder
pub struct Syncer {
    handle: ActorHandle,
    key: String,
    _discovery: Discovery,
}

/// An actor that syncs, found by the others on this machine: its address is listed in a folder
/// while this lives, and every few seconds the actor is told of every address listed there
/// (`<interface>.add-peer`) and nudged to reconnect (`<interface>.tick`). The default syncer uses
/// it, and so can an app that syncs on its own (its own folder, so it only meets its own kind)
pub struct Discovery {
    listed: Option<PathBuf>,
    ticker: tokio::task::JoinHandle<()>,
}

/// List `listen` in `dir` (none: list nowhere, only tick), and keep the actor connected
pub fn discover(handle: ActorHandle, interface: &str, listen: String, dir: Option<PathBuf>) -> Result<Discovery, String> {
    let listed = match &dir {
        Some(dir) => {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let file = dir.join(listen.replace(':', "_"));
            std::fs::write(&file, &listen).map_err(|e| format!("{}: {e}", file.display()))?;
            Some(file)
        }
        None => None,
    };
    let interface = interface.to_string();
    let ticker = tokio::spawn(async move {
        loop {
            if let Some(dir) = &dir {
                for address in listed_peers(dir) {
                    if address != listen {
                        let _ = ntwk_host::call(&handle, &format!("{interface}.add-peer"), vec![Value::String(address)]).await;
                    }
                }
            }
            let _ = ntwk_host::call(&handle, &format!("{interface}.tick"), vec![]).await;
            tokio::time::sleep(TICK).await;
        }
    });
    Ok(Discovery { listed, ticker })
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.ticker.abort();
        if let Some(f) = &self.listed {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Spawn the syncer beside the host's node, and keep it connected
pub async fn start(host: &Host, opts: Options) -> Result<Syncer, String> {
    let node_key = host.node_key().await?;
    let (_, handle) = host
        .spawn_with(
            "ntwk-syncer",
            SYNCER_WASM,
            vec![
                HandlerConfig::unit("self"),
                HandlerConfig::unit("rpc"),
                HandlerConfig::new("tcp", Tcp { allowed_listen: vec![opts.listen.clone()] }),
                // the node's, to prove itself with; mine, to vouch for the node
                ntwk_host::keys(&[&node_key.name, "ntwk-me"]),
                HandlerConfig::unit("random"),
                HandlerConfig::unit("message-server"),
                // a dialer for each peer, and what they run with
                HandlerConfig::unit("runtime"),
                HandlerConfig::unit("lifecycle"),
            ],
            HandlerPermissionPolicy { runtime: HandlerInheritance::Restrict(ntwk_host::SPAWNS_DIALERS), ..Default::default() },
        )
        .await?;
    let key = match call(&handle, "setup", vec![Value::String(host.node().to_string()), Value::String(opts.listen.clone())]).await? {
        Value::String(k) => k,
        other => return Err(format!("syncer setup: {other:?}")),
    };
    call(&handle, "everything", vec![Value::Bool(opts.everything)]).await?;
    for (sm, keys) in &opts.sync {
        call(&handle, "sync", vec![Value::String(sm.clone()), strings(keys)]).await?;
    }
    for p in &opts.peers {
        call(&handle, "add-peer", vec![Value::String(p.clone())]).await?;
    }
    let discovery = discover(handle.clone(), "ntwk:sync/syncer", opts.listen.clone(), opts.peers_dir.clone())?;
    Ok(Syncer { handle, key, _discovery: discovery })
}

fn listed_peers(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok()).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|s| Value::String(s.clone())).collect() }
}

async fn call(h: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    ntwk_host::call(h, &format!("ntwk:sync/syncer.{f}"), args).await
}

impl Syncer {
    /// Whose node this is, by the person's key (64 hex): what someone else names to sync with it. The
    /// key it proves itself with is the node's own, [`Host::node_key`]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Stay connected to this peer. It answers before it's connected, and however long the peer takes
    pub async fn add_peer(&self, address: &str) -> Result<(), String> {
        call(&self.handle, "add-peer", vec![Value::String(address.to_string())]).await.map(|_| ())
    }

    /// Sync a state machine with the nodes of these people, by their keys (and with my own)
    pub async fn sync(&self, sm: &str, keys: &[String]) -> Result<(), String> {
        call(&self.handle, "sync", vec![Value::String(sm.to_string()), strings(keys)]).await.map(|_| ())
    }

    /// Sync every state machine with my own nodes, or stop
    pub async fn everything(&self, on: bool) -> Result<(), String> {
        call(&self.handle, "everything", vec![Value::Bool(on)]).await.map(|_| ())
    }

    /// A line per peer
    pub async fn status(&self) -> Result<String, String> {
        match call(&self.handle, "status", vec![]).await? {
            Value::String(s) => Ok(s),
            other => Err(format!("status: {other:?}")),
        }
    }
}
