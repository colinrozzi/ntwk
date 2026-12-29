//! ntwk-client writing an accepting ntwk (docs/ACCEPTING.md) to a node, on a real Theater runtime: the
//! package runs as an actor of its own. The events' format is tested in ../../event/tests.
//!
//! Build both first: `cargo build --release --target wasm32-unknown-unknown`, in `node` and `client`.

mod host;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use host::{log, s, start};
use ntwk_event::{accepted, accepting_of, id_from_hex, parse};
use theater::actor::ActorHandle;
use theater::pack_bridge::{Value, ValueType};

const RULES: &str = "test 1";

fn id(c: char) -> String {
    id_from_hex(&c.to_string().repeat(64))
}

async fn call(client: &ActorHandle, f: &str, mut args: Vec<Value>) -> Result<String, String> {
    args.splice(0..0, [s(&id('0')), s(RULES)]);
    match client.call_function(format!("ntwk:client/accepting.{f}"), Value::Tuple(args)).await {
        Ok(Value::String(x)) => Ok(x),
        Ok(Value::Result { value: Ok(v), .. }) if matches!(*v, Value::String(_)) => Ok(format!("{v:?}")),
        Ok(v) => Err(format!("{v:?}")),
        Err(e) => Err(format!("{e:?}")),
    }
}

/// Events by the letter of their ids, and what each follows
async fn accept(client: &ActorHandle, events: &[(char, &str)]) -> Result<String, String> {
    let strings = |ids: &str| Value::List { elem_type: ValueType::String, items: ids.chars().map(|c| s(&id(c))).collect() };
    let items = events.iter().map(|(e, follows)| Value::Record { type_name: "accepted".into(), fields: vec![("event".into(), s(&id(*e))), ("follows".into(), strings(follows))] }).collect();
    call(client, "accept", vec![Value::List { elem_type: ValueType::Record("accepted".into()), items }]).await
}

/// What a store's accepts say: the letter of each event, and of the ones its accept's parents accept (`.`:
/// the output's genesis)
fn said(root: &Path) -> BTreeMap<char, BTreeSet<char>> {
    let files: Vec<Vec<u8>> = log(root).iter().map(|id| std::fs::read(root.join("events").join(id)).unwrap()).collect();
    let events: Vec<_> = files.iter().map(|f| parse(&f[64..]).unwrap()).collect();
    let letter = |id: &str| id.chars().last().unwrap();
    let mut by_id = BTreeMap::new();
    for e in &events {
        by_id.insert(e.id.clone(), if accepting_of(e) == Some((id('0'), RULES.into())) { '.' } else { letter(&accepted(e).unwrap()) });
    }
    let accepts = events.iter().filter(|e| e.ntwk.is_some());
    accepts.map(|e| (by_id[&e.id], e.parents.iter().filter(|p| Some(*p) != accepted(e).as_ref()).map(|p| by_id[p]).collect())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_output_is_written_once_whatever_came_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let client = start(dir.path()).await;
    let output = call(&client, "output", vec![]).await.unwrap();
    assert!(log(dir.path()).is_empty(), "asking for its id writes nothing");
    assert_eq!(accept(&client, &[('0', ""), ('a', "0"), ('b', "0")]).await.unwrap(), output);
    accept(&client, &[('a', "0"), ('c', "ab")]).await.unwrap();
    let set = |x: &str| x.chars().collect::<BTreeSet<char>>();
    let want = BTreeMap::from([('0', set(".")), ('a', set("0")), ('b', set("0")), ('c', set("ab"))]);
    assert_eq!(said(dir.path()), want);
    assert!(accept(&client, &[('d', "e")]).await.unwrap_err().contains("wasn't accepted"));
    let whole = log(dir.path());
    assert_eq!((whole.len(), &whole[0]), (5, &output));

    // the app starts again, with a store that has all of it, or some, and is told in another order
    drop(client);
    let client = start(dir.path()).await;
    let again = [('0', ""), ('b', "0"), ('a', "0"), ('c', "ba")];
    accept(&client, &again).await.unwrap();
    assert_eq!(log(dir.path()), whole, "nothing new");
    drop(client);
    let lines = std::fs::read_to_string(dir.path().join("log")).unwrap();
    std::fs::write(dir.path().join("log"), lines.lines().take(2).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let client = start(dir.path()).await;
    accept(&client, &again).await.unwrap();
    assert_eq!((said(dir.path()), log(dir.path()).into_iter().collect::<BTreeSet<_>>()), (want, whole.into_iter().collect()), "the same events");
}

/// What a node couldn't take is written with the next call
#[tokio::test(flavor = "multi_thread")]
async fn what_could_not_be_written_is_later() {
    let dir = tempfile::tempdir().unwrap();
    let client = start(dir.path()).await;
    // no folder to store events in
    std::fs::remove_dir(dir.path().join("events")).unwrap();
    std::fs::write(dir.path().join("events"), "").unwrap();
    accept(&client, &[('0', "")]).await.unwrap_err();
    assert!(log(dir.path()).is_empty());
    std::fs::remove_file(dir.path().join("events")).unwrap();
    std::fs::create_dir(dir.path().join("events")).unwrap();
    accept(&client, &[('a', "0")]).await.unwrap();
    assert_eq!(said(dir.path()).keys().collect::<String>(), "0a");
}
