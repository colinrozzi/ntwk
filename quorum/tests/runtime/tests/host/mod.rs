//! A node, and an actor beside it with ntwk-client, ntwk-accepting and ntwk-quorum linked behind it (../../actor),
//! on a real Theater runtime. Build them first: `./build.sh`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::HandlerRegistry;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::Value;
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_rpc::RpcHandler;
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(60);

fn wasm(path: &str) -> Vec<u8> {
    let path = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}; build it first"))
}

/// A node in this folder, and an app of it
pub async fn start(root: &Path) -> ActorHandle {
    let fs = FileSystemHandlerConfig { path: Some(root.to_path_buf()), new_dir: None, allowed_commands: None };
    let (tx, rx) = mpsc::unbounded_channel::<TheaterCommand>();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
    registry.register(FileSystemHandler::new(fs.clone(), None));
    registry.register(MessageServerHandler::new(None, MessageRouter::new()));
    registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(root.join("keys")) }));
    registry.register(RpcHandler::new(tx.clone()));
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        let rt = theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn);
        rt.await.expect("runtime").run().await
    });

    let keys = HandlerConfig::new("keys", BTreeMap::from([("keys", ["ntwk-me", "ntwk-node-*"])]));
    let node = vec![HandlerConfig::unit("self"), HandlerConfig::new("filesystem", fs), HandlerConfig::unit("message-server"), keys.clone()];
    let mut ids = Vec::new();
    for (name, wasm_bytes, handlers) in [("ntwk-node", wasm("../../../build/ntwk-node.wasm"), node), ("app", wasm("actor/target/app.wasm"), vec![HandlerConfig::unit("rpc"), keys])] {
        let manifest = ManifestConfig {
            name: name.into(),
            version: "0.1.0".into(),
            package: format!("{name}.wasm"),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: HandlerPermissionPolicy::default(),
            handlers,
        };
        let (s_tx, s_rx) = oneshot::channel();
        tx.send(TheaterCommand::SetupActor { wasm_bytes, name: Some(name.into()), manifest: Some(manifest), init_state: default_init_state(), response_tx: s_tx, subscription_tx: None, parent_id: None }).unwrap();
        ids.push(timeout(WAIT, s_rx).await.unwrap().unwrap().expect("setup"));
    }
    let mut handles = Vec::new();
    for id in &ids {
        let (h_tx, h_rx) = oneshot::channel();
        tx.send(TheaterCommand::GetActorHandle { actor_id: *id, response_tx: h_tx }).unwrap();
        handles.push(timeout(WAIT, h_rx).await.unwrap().unwrap().expect("handle"));
    }
    handles[0].call_function("theater:simple/actor.init".into(), Value::Tuple(vec![])).await.expect("init");
    let client = handles.pop().unwrap();
    call(&client, "node.use", vec![s(&ids[0].to_string())]).await.expect("use");
    client
}

/// What a package's function answers: the ok of a result, or its error
pub async fn call(app: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    match app.call_function("test:actor/all.call".into(), Value::Tuple(vec![s(f), Value::Tuple(args)])).await {
        Ok(Value::Result { value: Ok(v), .. }) => Ok(*v),
        Ok(Value::Result { value: Err(e), .. }) => Err(format!("{e:?}")),
        Ok(v) => Ok(v),
        Err(e) => Err(format!("{e:?}")),
    }
}

pub fn s(x: &str) -> Value {
    Value::String(x.into())
}

/// The ids in a node's log, in order
pub fn log(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("log")).unwrap_or_default().lines().map(|l| l.split(' ').next().unwrap().to_string()).collect()
}
