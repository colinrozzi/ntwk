//! The ntwk-causal package as an actor of its own on a real Theater runtime: that its values cross
//! as causal.pact says. What it answers, and why, is tested in ../causal.rs.
//!
//! Build it first: `cd causal/package && cargo build --release --target wasm32-unknown-unknown`.

use std::sync::Arc;
use std::time::Duration;

use theater::actor::ActorHandle;
use theater::config::actor_manifest::ManifestConfig;
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::HandlerRegistry;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);

async fn start() -> ActorHandle {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../package/target/wasm32-unknown-unknown/release/ntwk_causal_package.wasm");
    let wasm_bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}; build the package first"));
    let (tx, rx) = mpsc::unbounded_channel::<TheaterCommand>();
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        let cache = Arc::new(ResourceCache::new());
        let rt = theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, HandlerRegistry::new(), cache, theater_native::TokioSpawn);
        rt.await.expect("runtime").run().await
    });
    let manifest = ManifestConfig {
        name: "ntwk-causal".into(),
        version: "0.1.0".into(),
        package: "ntwk_causal_package.wasm".into(),
        description: None,
        long_description: None,
        initial_state: None,
        static_package: false,
        permission_policy: HandlerPermissionPolicy::default(),
        handlers: vec![],
    };
    let (s_tx, s_rx) = oneshot::channel();
    tx.send(TheaterCommand::SpawnActor {
        actor_id: None,
        wasm_bytes,
        name: Some("ntwk-causal".into()),
        manifest: Some(manifest),
        init_state: default_init_state(),
        wait: true,
        response_tx: s_tx,
        subscription_tx: None,
        parent_id: None,
    })
    .unwrap();
    let id = timeout(WAIT, s_rx).await.unwrap().unwrap().expect("it starts");
    let (h_tx, h_rx) = oneshot::channel();
    tx.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).unwrap();
    timeout(WAIT, h_rx).await.unwrap().unwrap().expect("handle")
}

async fn call(actor: &ActorHandle, f: &str, args: Vec<Value>) -> Value {
    actor.call_function(format!("ntwk:causal/delivery.{f}"), Value::Tuple(args)).await.unwrap_or_else(|e| panic!("{f}: {e:?}"))
}

fn s(x: &str) -> Value {
    Value::String(x.into())
}

fn strings(v: &[&str]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.into(), fields: fields.into_iter().map(|(n, v)| (n.into(), v)).collect() }
}

fn event(id: &str, ntwk: &str, parents: &[&str], waits_for: Option<&[&str]>) -> Value {
    let waits_for = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: waits_for.map(|w| Box::new(strings(w))) };
    rec("event", vec![("id", s(id)), ("ntwk", s(ntwk)), ("parents", strings(parents)), ("waits-for", waits_for)])
}

fn events(items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record("event".into()), items }
}

fn start_at(place: Option<(u32, &str)>) -> Value {
    let value = place.map(|(depth, id)| Box::new(rec("place", vec![("depth", Value::U32(depth)), ("id", s(id))])));
    Value::Option { inner_type: ValueType::Record("place".into()), value }
}

fn items(v: Value) -> Vec<Value> {
    match v {
        Value::List { items, .. } => items,
        v => panic!("not a list: {v:?}"),
    }
}

fn field(v: &Value, name: &str) -> Value {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}: {v:?}")).1.clone(),
        v => panic!("not a record: {v:?}"),
    }
}

fn text(v: Value) -> String {
    match v {
        Value::String(x) => x,
        v => panic!("not a string: {v:?}"),
    }
}

/// Places, as `<depth> <id>`
fn places(v: Value) -> Vec<String> {
    items(v)
        .iter()
        .map(|p| match field(p, "depth") {
            Value::U32(d) => format!("{d} {}", text(field(p, "id"))),
            v => panic!("depth: {v:?}"),
        })
        .collect()
}

fn texts(v: Value) -> Vec<String> {
    items(v).into_iter().map(text).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_package_delivers() {
    let actor = start().await;
    let take = |ntwk: &'static str, e: Vec<Value>| call(&actor, "take", vec![s(ntwk), events(e)]);

    // a ntwk it knows nothing of
    assert!(places(call(&actor, "delivered", vec![s("g"), start_at(None)]).await).is_empty());
    assert!(texts(call(&actor, "heads", vec![s("g")]).await).is_empty());

    // b waits for a, d for a parent that's elsewhere; c's rule leaves its citation out
    let e = vec![event("b", "g", &["a"], None), event("g", "g", &[], None), event("c", "g", &["cited", "g"], Some(&["g"])), event("d", "g", &["g", "x"], None)];
    assert_eq!(places(take("g", e).await), ["0 g", "1 c"]);
    let waiting: Vec<(String, Vec<String>)> = items(call(&actor, "waiting", vec![s("g")]).await).iter().map(|w| (text(field(w, "id")), texts(field(w, "parents")))).collect();
    assert_eq!(waiting, [("b".to_string(), vec!["a".to_string()]), ("d".to_string(), vec!["x".to_string()])]);
    assert_eq!(texts(call(&actor, "missing", vec![s("g")]).await), ["a", "x"]);

    assert_eq!(places(take("g", vec![event("a", "g", &["g"], None), event("x", "h", &["h"], None)]).await), ["1 a", "1 d", "2 b"]);
    assert_eq!(places(call(&actor, "delivered", vec![s("g"), start_at(None)]).await), ["0 g", "1 a", "1 c", "1 d", "2 b"]);
    assert_eq!(places(call(&actor, "delivered", vec![s("g"), start_at(Some((1, "c")))]).await), ["1 c", "1 d", "2 b"]);
    assert_eq!(texts(call(&actor, "heads", vec![s("g")]).await), ["b", "c", "d"]);
    assert!(texts(call(&actor, "missing", vec![s("g")]).await).is_empty());

    // another ntwk is apart
    assert_eq!(places(take("h", vec![event("h", "h", &[], None)]).await), ["0 h"]);
    assert_eq!(texts(call(&actor, "heads", vec![s("h")]).await), ["h"]);
}
