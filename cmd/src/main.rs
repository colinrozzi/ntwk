//! `ntwk`: run a node and its first app, and use it from a terminal.
//!
//! `ntwk up` hosts a Theater runtime with two actors: the node (docs/CORE.md 3.8) and the cli app.
//! Only actors talk to the node. Every other command is a thin client: it hands its words to the
//! cli app through `up`'s socket and prints what comes back.
//!
//! Everything lives in `$NTWK_HOME`, or `~/.local/share/ntwk`:
//!   node/   the node's events and log
//!   cli/    the cli app's names
//!   keys/   the keys handler's keys; the cli app may use `ntwk-*`
//!   sock    `up`'s socket
//!
//! The socket: the client writes one line, a JSON array of its words. `up` answers `ok` or `err`
//! on a line, then text; for `follows`, it goes on writing until the client hangs up.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use serde::Serialize;
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, ActorMessage, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

const NODE_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../node/target/wasm32-unknown-unknown/release/ntwk_node.wasm"));
const CLI_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../cli/target/wasm32-unknown-unknown/release/ntwk_cli.wasm"));

fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("NTWK_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk")
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let home = home();
    let r = match args.first().map(|a| a.as_str()) {
        Some("up") => up(&home).await,
        _ => client(&home, &args).await,
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ntwk: {e}");
            ExitCode::FAILURE
        }
    }
}

// ── the terminal side ───────────────────────────────────────────────────────

async fn client(home: &Path, args: &[String]) -> Result<(), String> {
    let mut sock = UnixStream::connect(home.join("sock")).await.map_err(|_| {
        if args.is_empty() || args[0] == "help" {
            // help needs no node
            return "nothing is up here: run `ntwk up` in another terminal (then `ntwk help`)".to_string();
        }
        "nothing is up here: run `ntwk up` in another terminal".to_string()
    })?;
    let mut line = serde_json::to_string(args).unwrap();
    line.push('\n');
    sock.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(sock);
    let mut status = String::new();
    reader.read_line(&mut status).await.map_err(|e| e.to_string())?;
    let mut out = tokio::io::stdout();
    let mut buf = [0u8; 8192];
    let mut rest = Vec::new();
    loop {
        let n = reader.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if status.trim() == "ok" {
            out.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
            out.flush().await.ok();
        } else {
            rest.extend_from_slice(&buf[..n]);
        }
    }
    match status.trim() {
        "ok" => Ok(()),
        "err" => Err(String::from_utf8_lossy(&rest).trim_end().to_string()),
        "" => Err("`ntwk up` hung up".to_string()),
        other => Err(format!("`ntwk up` said {other:?}")),
    }
}

// ── up ──────────────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct KeyGrant {
    keys: Vec<String>,
}

struct App {
    cli: ActorHandle,
    router: MessageRouter,
}

async fn up(home: &Path) -> Result<(), String> {
    for d in ["node", "cli", "keys"] {
        std::fs::create_dir_all(home.join(d)).map_err(|e| format!("{}: {e}", home.join(d).display()))?;
    }
    let sock_path = home.join("sock");
    if UnixStream::connect(&sock_path).await.is_ok() {
        return Err(format!("ntwk is already up in {}", home.display()));
    }
    let _ = std::fs::remove_file(&sock_path);

    let router = MessageRouter::new();
    let (tx, rx) = mpsc::unbounded_channel::<TheaterCommand>();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
    registry.register(FileSystemHandler::new(
        FileSystemHandlerConfig { path: Some(home.to_path_buf()), new_dir: None, allowed_commands: None },
        None,
    ));
    registry.register(MessageServerHandler::new(None, router.clone()));
    registry.register(RpcHandler::new(tx.clone()));
    registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(home.join("keys")) }));
    registry.register(RandomHandler::new(RandomHandlerConfig::default()));
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        match theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await {
            Ok(mut rt) => {
                let _ = rt.run().await;
            }
            Err(e) => eprintln!("ntwk: the runtime didn't start: {e}"),
        }
    });

    let fs = |dir: &str| HandlerConfig::new("filesystem", FileSystemHandlerConfig { path: Some(home.join(dir)), new_dir: None, allowed_commands: None });
    let (node_id, _node) = spawn(
        &tx,
        "ntwk-node",
        NODE_WASM,
        vec![HandlerConfig::unit("self"), fs("node"), HandlerConfig::unit("message-server")],
    )
    .await?;
    let (_, cli) = spawn(
        &tx,
        "ntwk-cli",
        CLI_WASM,
        vec![
            HandlerConfig::unit("self"),
            fs("cli"),
            HandlerConfig::unit("rpc"),
            HandlerConfig::new("keys", KeyGrant { keys: vec!["ntwk-*".to_string()] }),
            HandlerConfig::unit("random"),
        ],
    )
    .await?;
    call(&cli, "setup", vec![Value::String(node_id.to_string())]).await?;

    let listener = UnixListener::bind(&sock_path).map_err(|e| format!("{}: {e}", sock_path.display()))?;
    println!("ntwk is up in {}", home.display());
    println!("in another terminal: ntwk help");
    let app = Arc::new(App { cli, router });
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok((stream, _)) = conn else { continue };
                let app = app.clone();
                tokio::spawn(async move {
                    if let Err(e) = serve(app, stream).await {
                        eprintln!("ntwk: a client: {e}");
                    }
                });
            }
            _ = tokio::signal::ctrl_c() => {
                let _ = std::fs::remove_file(&sock_path);
                println!("\nntwk is down");
                return Ok(());
            }
        }
    }
}

async fn spawn(tx: &mpsc::UnboundedSender<TheaterCommand>, name: &str, wasm: &[u8], handlers: Vec<HandlerConfig>) -> Result<(TheaterId, ActorHandle), String> {
    let manifest = ManifestConfig {
        name: name.to_string(),
        version: "0.1.0".to_string(),
        package: format!("{name}.wasm"),
        description: None,
        long_description: None,
        initial_state: None,
        static_package: false,
        permission_policy: HandlerPermissionPolicy::default(),
        handlers,
    };
    let (s_tx, s_rx) = oneshot::channel();
    tx.send(TheaterCommand::SetupActor {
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
    tx.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).map_err(|e| e.to_string())?;
    let handle = h_rx.await.map_err(|e| e.to_string())?.ok_or(format!("{name}: no handle"))?;
    handle
        .call_function("theater:simple/actor.init".to_string(), Value::Tuple(vec![]))
        .await
        .map_err(|e| format!("{name} didn't start: {e:?}"))?;
    Ok((id, handle))
}

/// Call one of the cli app's exports; its err arrives as an error's text
async fn call(cli: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    cli.call_function(format!("ntwk:cli/cli.{f}"), Value::Tuple(args)).await.map_err(|e| {
        let m = format!("{e:?}");
        // Returned("…") → …
        match (m.find("(\""), m.rfind("\")")) {
            (Some(a), Some(b)) if b > a => m[a + 2..b].replace("\\n", "\n").replace("\\\"", "\""),
            _ => m,
        }
    })
}

fn text(v: Value) -> String {
    match v {
        Value::String(s) => s,
        other => format!("{other:?}\n"),
    }
}

async fn serve(app: Arc<App>, stream: UnixStream) -> Result<(), String> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    reader.read_line(&mut line).await.map_err(|e| e.to_string())?;
    let args: Vec<String> = serde_json::from_str(&line).map_err(|e| e.to_string())?;

    if let [cmd, name] = args.as_slice() {
        if cmd == "follows" {
            return follows(&app, name, reader, write).await;
        }
    }
    let r = call(&app.cli, "run", vec![Value::List { elem_type: ValueType::String, items: args.into_iter().map(Value::String).collect() }]).await;
    let reply = match r {
        Ok(v) => format!("ok\n{}", text(v)),
        Err(e) => format!("err\n{e}\n"),
    };
    write.write_all(reply.as_bytes()).await.map_err(|e| e.to_string())
}

/// Ask the cli app to have the node tell a mailbox of ours about the chat, from its first event,
/// and print each batch until the client hangs up
async fn follows(app: &App, name: &str, mut reader: BufReader<tokio::net::unix::OwnedReadHalf>, mut write: tokio::net::unix::OwnedWriteHalf) -> Result<(), String> {
    let sink = TheaterId::generate();
    let (m_tx, mut m_rx) = mpsc::channel::<ActorMessage>(256);
    app.router.register_actor(sink, m_tx).await.map_err(|e| e.to_string())?;
    let watch = match call(&app.cli, "follow", vec![Value::String(name.to_string()), Value::String(sink.to_string())]).await {
        Ok(v) => text(v),
        Err(e) => {
            app.router.unregister_actor(sink).await;
            return write.write_all(format!("err\n{e}\n").as_bytes()).await.map_err(|e| e.to_string());
        }
    };
    write.write_all(b"ok\n").await.map_err(|e| e.to_string())?;
    let mut scratch = [0u8; 64];
    let r = loop {
        tokio::select! {
            msg = m_rx.recv() => {
                let Some(ActorMessage::Send(send)) = msg else { continue };
                let ids: Vec<Value> = String::from_utf8_lossy(&send.data)
                    .lines()
                    .skip(1)
                    .filter_map(|l| l.split(' ').nth(1).map(|id| Value::String(id.to_string())))
                    .collect();
                let out = match call(&app.cli, "render", vec![Value::List { elem_type: ValueType::String, items: ids }]).await {
                    Ok(v) => text(v),
                    Err(e) => format!("(couldn't show it: {e})\n"),
                };
                if let Err(e) = write.write_all(out.as_bytes()).await {
                    break Err(e.to_string());
                }
            }
            n = reader.read(&mut scratch) => {
                if matches!(n, Ok(0) | Err(_)) {
                    break Ok(());
                }
            }
        }
    };
    let _ = call(&app.cli, "unfollow", vec![Value::String(watch)]).await;
    app.router.unregister_actor(sink).await;
    r.or(Ok(()))
}
