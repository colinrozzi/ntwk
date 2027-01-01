//! `ntwk`: run a node and its first app, and use it from a terminal.
//!
//! `ntwk up` hosts a Theater runtime with two actors: the node and the cli app.
//! Only actors talk to the node. Every other command is a thin client: it hands its words to the
//! cli app through `up`'s socket and prints what comes back.
//!
//! Everything lives in `$NTWK_HOME`, or `~/.local/share/ntwk`:
//!   node/   the node's events and log, and the name of its key
//!   cli/    the cli app's names
//!   sock    `up`'s socket
//!
//! Keys are apart, in `$NTWK_KEYS` or `~/.local/share/ntwk/keys`: yours, `ntwk-me`, which the cli app
//! signs with, and each node's own (docs/NODE-KEYS.md).
//!
//! The socket: the client writes one line, a JSON array of its words. `up` answers `ok` or `err`
//! on a line, then text; for `follows`, it goes on writing until the client hangs up.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::config::actor_manifest::HandlerConfig;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::messages::ActorMessage;
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use ntwk_host::MessageRouter;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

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

struct App {
    node: ActorHandle,
    cli: ActorHandle,
    router: MessageRouter,
    syncer: ntwk_syncer::Syncer,
    /// the node's own, `ed25519:<64 hex>`
    key: String,
}

async fn up(home: &Path) -> Result<(), String> {
    let sock_path = home.join("sock");
    if UnixStream::connect(&sock_path).await.is_ok() {
        return Err(format!("ntwk is already up in {}", home.display()));
    }
    let _ = std::fs::remove_file(&sock_path);
    let listen = std::env::var("NTWK_SYNC_LISTEN").or_else(|_| ntwk_syncer::free_address())?;
    let host = ntwk_host::Builder::new(home).handler(ntwk_syncer::tcp_template(vec![listen.clone()])).start().await?;
    let syncer = ntwk_syncer::start(&host, ntwk_syncer::Options::local(listen.clone())).await?;
    let (_, cli) = host
        .spawn(
            "ntwk-cli",
            CLI_WASM,
            vec![
                HandlerConfig::unit("self"),
                host.fs("cli"),
                HandlerConfig::unit("rpc"),
                ntwk_host::keys(&["ntwk-me"]),
                HandlerConfig::unit("random"),
            ],
        )
        .await?;
    call(&cli, "setup", vec![Value::String(host.node().to_string())]).await?;
    let router = host.router().clone();

    let listener = UnixListener::bind(&sock_path).map_err(|e| format!("{}: {e}", sock_path.display()))?;
    println!("ntwk is up in {}", home.display());
    println!("syncing on {listen}, with every node of yours on this machine");
    println!("in another terminal: ntwk help");
    let key = host.node_key().await?.key;
    let app = Arc::new(App { key, node: host.node_handle().clone(), cli, router, syncer });
    let _host = host;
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

/// Call one of the cli app's exports; its err arrives as an error's text
async fn call(cli: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    ntwk_host::call(cli, &format!("ntwk:cli/cli.{f}"), args).await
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
    // syncing is the host's: the cli actor only ever talks to the node
    let words: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    let synced = match words.as_slice() {
        ["sync"] => Some(app.syncer.status().await),
        // just the line, to paste
        ["key"] => Some(Ok(format!("{}\n", app.key))),
        ["peer", address] if !address.starts_with("ed25519:") => Some(app.syncer.add_peer(address).await.map(|_| format!("syncing with {address} when it's up, in plain\n"))),
        ["peer", key] => Some(app.syncer.add_peer(key).await.map(|_| format!("{key} may connect here\n"))),
        ["peer", address, key] => Some(app.syncer.add_peer(&format!("{address} {key}")).await.map(|_| format!("syncing with {address} when it's up, encrypted\n"))),
        ["sync", sm, keys @ ..] => {
            let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
            let with = if keys.is_empty() { "your own nodes".to_string() } else { format!("your own nodes and {}", keys.join(", ")) };
            Some(app.syncer.sync(sm, &keys).await.map(|_| format!("syncing {sm} with {with}\n")))
        }
        _ => None,
    };
    if let Some(r) = synced {
        let reply = match r {
            Ok(t) => format!("ok\n{t}"),
            Err(e) => format!("err\n{e}\n"),
        };
        return write.write_all(reply.as_bytes()).await.map_err(|e| e.to_string());
    }
    let r = call(&app.cli, "run", vec![Value::List { elem_type: ValueType::String, items: args.into_iter().map(Value::String).collect() }]).await;
    let reply = match r {
        Ok(v) => format!("ok\n{}", text(v)),
        Err(e) => format!("err\n{e}\n"),
    };
    write.write_all(reply.as_bytes()).await.map_err(|e| e.to_string())
}

/// The ids in a page of a watch's news, and the position of its last one
fn ids(page: &Value, last: &mut Option<u64>) -> Vec<Value> {
    fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
        let Value::Record { fields, .. } = v else { return None };
        fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
    let Some(Value::List { items, .. }) = field(page, "entries") else { return Vec::new() };
    if let Some(Value::U64(pos)) = items.last().and_then(|e| field(e, "pos")) {
        *last = Some(*pos);
    }
    items.iter().filter_map(|e| field(field(e, "core")?, "id").cloned()).collect()
}

/// Ask the cli app to have the node tell a mailbox of ours about the chat, from its first event,
/// and print what's new each time, until the client hangs up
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
    let mut last = None;
    let mut scratch = [0u8; 64];
    let r = loop {
        tokio::select! {
            msg = m_rx.recv() => {
                let Some(ActorMessage::Send(_)) = msg else { continue };
                let after = Value::Option { inner_type: ValueType::U64, value: last.map(|p| Box::new(Value::U64(p))) };
                let ids = match ntwk_host::call(&app.node, "ntwk:core/ntwk-node.news", vec![Value::String(watch.clone()), after]).await {
                    Ok(page) => ids(&page, &mut last),
                    Err(e) => break Err(e),
                };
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
