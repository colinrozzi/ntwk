//! Run a Theater runtime with an ntwk node in it.
//!
//! Only actors in the node's runtime can call it, so wherever apps run, a node runs beside them:
//! `ntwk up` is one such host, an app's own binary is another. Nodes reach each other by syncing,
//! never by calls.
//!
//! ```ignore
//! let host = ntwk_host::Builder::new(home).handler(my_tcp_handler).start().await?;
//! let (app, handle) = host.spawn("my-app", wasm, handlers).await?;
//! host.call(&handle, "my:app/app.setup", vec![Value::String(host.node().to_string())]).await?;
//! ```
//!
//! Under `home`: `node/`, the node's events and log. Each actor gets the filesystem it's granted
//! under `home`, and nothing above it. Keys are one folder per person, not per node, so every host
//! of mine signs as me: `$NTWK_KEYS`, or `~/.local/share/ntwk/keys` (see [`default_keys`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use theater;
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::{Handler, HandlerRegistry};
use theater::id::TheaterId;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::Value;
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
pub use theater_handler_message_server::MessageRouter;
use theater_handler_message_server::MessageServerHandler;
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::sync::{mpsc, oneshot};

/// The node, built from ../node
pub const NODE_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../node/target/wasm32-unknown-unknown/release/ntwk_node.wasm"));

/// What a node runs with, for an app that spawns its node as a child: node/manifest.toml, its
/// `{store}` to fill in. The runtime handler must hold [`NODE_WASM`] as the built-in `ntwk-node`
pub const NODE_MANIFEST: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../node/manifest.toml"));

/// The key folder every host of mine shares: `$NTWK_KEYS`, or `~/.local/share/ntwk/keys`
pub fn default_keys() -> PathBuf {
    if let Some(k) = std::env::var_os("NTWK_KEYS") {
        return PathBuf::from(k);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk/keys")
}

/// A host to start: the handlers every ntwk host has, and any more an app needs
pub struct Builder {
    home: PathBuf,
    keys: PathBuf,
    tx: mpsc::UnboundedSender<TheaterCommand>,
    rx: mpsc::UnboundedReceiver<TheaterCommand>,
    registry: HandlerRegistry,
    router: MessageRouter,
}

impl Builder {
    /// self, filesystem (rooted at `home`), message-server, rpc, keys ([`default_keys`]) and random
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self::with_keys(home, default_keys())
    }

    /// [`Builder::new`], with another key folder
    pub fn with_keys(home: impl Into<PathBuf>, keys: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let keys = keys.into();
        let (tx, rx) = mpsc::unbounded_channel();
        let router = MessageRouter::new();
        let mut registry = HandlerRegistry::new();
        registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
        registry.register(FileSystemHandler::new(
            FileSystemHandlerConfig { path: Some(home.clone()), new_dir: None, allowed_commands: None },
            None,
        ));
        registry.register(MessageServerHandler::new(None, router.clone()));
        registry.register(RpcHandler::new(tx.clone()));
        registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.clone()) }));
        registry.register(RandomHandler::new(RandomHandlerConfig::default()));
        Builder { home, keys, tx, rx, registry, router }
    }

    /// Another handler, for the actors that ask for it (tcp, runtime, ...)
    pub fn handler<H: Handler>(mut self, h: H) -> Self {
        self.registry.register(h);
        self
    }

    /// The sender a handler that commands the runtime (rpc, runtime, self) is made with
    pub fn commands(&self) -> mpsc::UnboundedSender<TheaterCommand> {
        self.tx.clone()
    }

    /// Start the runtime, and the node in it
    pub async fn start(self) -> Result<Host, String> {
        for p in [self.home.join("node"), self.keys.clone()] {
            std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        let Builder { home, tx, rx, registry, router, .. } = self;
        let tx_rt = tx.clone();
        tokio::spawn(async move {
            match theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await {
                Ok(mut rt) => {
                    let _ = rt.run().await;
                }
                Err(e) => eprintln!("ntwk: the runtime didn't start: {e}"),
            }
        });
        let mut host = Host { home, tx, router, node: TheaterId::generate(), node_handle: None };
        let handlers = vec![HandlerConfig::unit("self"), host.fs("node"), HandlerConfig::unit("message-server")];
        let (node, handle) = host.spawn("ntwk-node", NODE_WASM, handlers).await?;
        host.node = node;
        host.node_handle = Some(handle);
        Ok(host)
    }
}

/// A running runtime with a node in it
pub struct Host {
    home: PathBuf,
    tx: mpsc::UnboundedSender<TheaterCommand>,
    router: MessageRouter,
    node: TheaterId,
    node_handle: Option<ActorHandle>,
}

impl Host {
    /// The node's handle, for a host that calls it itself (a test, a debugging tool)
    pub fn node_handle(&self) -> &ActorHandle {
        self.node_handle.as_ref().expect("the node runs once the host has started")
    }

    /// The node's actor id: what an app calls `ntwk:core/ntwk-node.*` on
    pub fn node(&self) -> TheaterId {
        self.node
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The message router, to give the host a mailbox of its own (a watch's sink)
    pub fn router(&self) -> &MessageRouter {
        &self.router
    }

    /// A filesystem grant: `home/dir`, made if it isn't there
    pub fn fs(&self, dir: &str) -> HandlerConfig {
        let path = self.home.join(dir);
        let _ = std::fs::create_dir_all(&path);
        HandlerConfig::new("filesystem", FileSystemHandlerConfig { path: Some(path), new_dir: None, allowed_commands: None })
    }

    /// Spawn an actor with these handlers and run its init
    pub async fn spawn(&self, name: &str, wasm: &[u8], handlers: Vec<HandlerConfig>) -> Result<(TheaterId, ActorHandle), String> {
        self.spawn_with(name, wasm, handlers, HandlerPermissionPolicy::default()).await
    }

    /// [`Host::spawn`], with a permission policy: what a grant needs beyond its handler block, as
    /// the runtime handler's, which is refused unless the policy grants it
    pub async fn spawn_with(&self, name: &str, wasm: &[u8], handlers: Vec<HandlerConfig>, policy: HandlerPermissionPolicy) -> Result<(TheaterId, ActorHandle), String> {
        let manifest = ManifestConfig {
            name: name.to_string(),
            version: "0.1.0".to_string(),
            package: format!("{name}.wasm"),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: policy,
            handlers,
        };
        let (s_tx, s_rx) = oneshot::channel();
        self.tx
            .send(TheaterCommand::SetupActor {
                wasm_bytes: wasm.to_vec(),
                name: Some(name.to_string()),
                manifest: Some(manifest),
                init_state: default_init_state(),
                response_tx: s_tx,
                subscription_tx: None,
                parent_id: None,
            })
            .map_err(|e| e.to_string())?;
        let id = s_rx.await.map_err(|e| e.to_string())?.map_err(|e| format!("{name}: {e:?}"))?;
        let (h_tx, h_rx) = oneshot::channel();
        self.tx.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).map_err(|e| e.to_string())?;
        let handle = h_rx.await.map_err(|e| e.to_string())?.ok_or(format!("{name}: no handle"))?;
        handle
            .call_function("theater:simple/actor.init".to_string(), Value::Tuple(vec![]))
            .await
            .map_err(|e| format!("{name} didn't start: {e:?}"))?;
        Ok((id, handle))
    }

    /// Call an actor's export. Its ok comes back as the value; its err as an error carrying the
    /// err's text (a string err as itself)
    pub async fn call(&self, actor: &ActorHandle, function: &str, args: Vec<Value>) -> Result<Value, String> {
        call(actor, function, args).await
    }
}

/// [`Host::call`], for a task that holds only the handle
pub async fn call(actor: &ActorHandle, function: &str, args: Vec<Value>) -> Result<Value, String> {
    actor.call_function(function.to_string(), Value::Tuple(args)).await.map_err(|e| {
        let m = format!("{e:?}");
        // Returned("…") → …
        match (m.find("(\""), m.rfind("\")")) {
            (Some(a), Some(b)) if b > a => m[a + 2..b].replace("\\n", "\n").replace("\\\"", "\""),
            _ => m,
        }
    })
}
