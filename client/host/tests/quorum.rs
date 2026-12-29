//! ntwk-client's quorum rule (docs/proposals/QUORUM.md) over a node's store, on a real Theater runtime. The node is
//! one of three members, 2 of 3; the other two's accepts are written here, as if they had synced. The rule itself,
//! in every order, is tested in ../../event/tests.

mod host;

use std::collections::BTreeSet;
use std::path::Path;

use ed25519_dalek::{Signer, SigningKey};
use host::{log, s, start};
use ntwk_event::{accept, accepting, accepting_of, encode, id_from_hex, id_of, parse, quorum_rules, settled, to_sign};
use theater::actor::ActorHandle;
use theater::pack_bridge::{Value, ValueType};

const RULES: &str = "test 1";

fn id(c: char) -> String {
    id_from_hex(&c.to_string().repeat(64))
}

struct Who(SigningKey);

impl Who {
    fn new(seed: u8) -> Who {
        Who(SigningKey::from_bytes(&[seed; 32]))
    }

    fn key(&self) -> String {
        format!("ed25519:{}", self.0.verifying_key().as_bytes().iter().map(|x| format!("{x:02x}")).collect::<String>())
    }

    /// Sign a text, and have the node store it: its id
    async fn write(&self, client: &ActorHandle, text: Vec<u8>) -> String {
        let id = id_of(&text);
        let file = [self.0.sign(to_sign(&id).as_bytes()).to_bytes().as_slice(), &text].concat();
        call(client, "node.admit", vec![Value::Bytes(file)]).await.unwrap();
        id
    }

    /// Accept an event of this ntwk, in the output of `whose` key: its own, if it's honest
    async fn accept(&self, client: &ActorHandle, whose: &str, ntwk: &str, event: char) -> String {
        let output = id_of(&accepting(whose, ntwk, RULES).unwrap());
        self.write(client, accept(&self.key(), &output, &id(event), &[]).unwrap()).await
    }
}

/// The ok of what it answers, or its error
async fn call(client: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    match client.call_function(format!("ntwk:client/{f}"), Value::Tuple(args)).await {
        Ok(Value::Result { value: Ok(v), .. }) => Ok(*v),
        Ok(Value::Result { value: Err(e), .. }) => Err(format!("{e:?}")),
        Ok(v) => Ok(v),
        Err(e) => Err(format!("{e:?}")),
    }
}

/// The quorum's answer about a ntwk, in texts
async fn quorum(client: &ActorHandle, f: &str, ntwk: &str) -> Result<Vec<String>, String> {
    let text = |v: &Value| if let Value::String(x) = v { x.clone() } else { panic!("{v:?}") };
    Ok(match call(client, &format!("quorum.{f}"), vec![s(ntwk), s(RULES)]).await? {
        Value::List { items, .. } => items.iter().map(text).collect(),
        one => vec![text(&one)],
    })
}

async fn accept_here(client: &ActorHandle, ntwk: &str, events: &str) {
    let none = || Value::List { elem_type: ValueType::String, items: vec![] };
    let items = events.chars().map(|e| Value::Record { type_name: "accepted".into(), fields: vec![("event".into(), s(&id(e))), ("follows".into(), none())] }).collect();
    call(client, "accepting.accept", vec![s(ntwk), s(RULES), Value::List { elem_type: ValueType::Record("accepted".into()), items }]).await.unwrap();
}

async fn node_key(client: &ActorHandle) -> String {
    let Value::Record { fields, .. } = call(client, "identity.node-key", vec![]).await.unwrap() else { panic!("no node key") };
    fields.iter().find_map(|(n, v)| if let (true, Value::String(k)) = (n == "key", v) { Some(k.clone()) } else { None }).unwrap()
}

/// The consensus accepts in a store: the event of each, and its parents
fn consensus(root: &Path, ntwk: &str) -> Vec<(String, BTreeSet<String>)> {
    let files: Vec<Vec<u8>> = log(root).iter().map(|id| std::fs::read(root.join("events").join(id)).unwrap()).collect();
    let events: Vec<_> = files.iter().map(|f| parse(&f[64..]).unwrap()).collect();
    let of = events.iter().filter(|e| accepting_of(e) == Some((ntwk.to_string(), quorum_rules(RULES)))).collect::<Vec<_>>();
    assert!(of.len() <= 1);
    let of = of.first().map(|e| e.id.clone());
    events.iter().filter(|e| e.ntwk.is_some() && e.ntwk == of).map(|e| (settled(e).unwrap(), e.parents.iter().cloned().collect())).collect()
}

/// A ntwk whose genesis names this node and these as its members
async fn ntwk_of(client: &ActorHandle, others: &[&Who], quorum: u32) -> String {
    let mut body = format!("kind test\nquorum {quorum}\nmember {}\n", node_key(client).await);
    others.iter().for_each(|w| body.push_str(&format!("member {}\n", w.key())));
    let me = Who::new(1);
    me.write(client, encode(None, &me.key(), &[], body.as_bytes()).unwrap()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_threshold_accepted_is_final_and_written_once() {
    let dir = tempfile::tempdir().unwrap();
    let client = start(dir.path()).await;
    let (b, c) = (Who::new(2), Who::new(3));
    let n = ntwk_of(&client, &[&b, &c], 2).await;
    let outputs = quorum(&client, "outputs", &n).await.unwrap();
    assert_eq!(outputs, [node_key(&client).await, b.key(), c.key()].map(|k| id_of(&accepting(&k, &n, RULES).unwrap())));
    assert!(quorum(&client, "accepted", &n).await.unwrap().is_empty());

    // a and b are rivals: this node took a. One word for each, and one that's forged
    accept_here(&client, &n, "a").await;
    let other = b.accept(&client, &b.key(), &n, 'b').await;
    b.accept(&client, &c.key(), &n, 'b').await;
    assert!(quorum(&client, "final", &n).await.unwrap().is_empty());
    quorum(&client, "write", &n).await.unwrap();
    assert!(consensus(dir.path(), &n).is_empty());

    c.accept(&client, &c.key(), &n, 'b').await;
    assert_eq!(quorum(&client, "final", &n).await.unwrap(), [id('b')]);
    assert!(quorum(&client, "final", &n).await.unwrap().is_empty(), "said once");
    let output = quorum(&client, "write", &n).await.unwrap();
    assert_eq!(output, [id_of(&accepting(&node_key(&client).await, &n, &quorum_rules(RULES)).unwrap())]);
    let wrote = consensus(dir.path(), &n);
    assert!(wrote.len() == 1 && wrote[0].0 == id('b') && wrote[0].1.len() == 2 && wrote[0].1.contains(&other), "{wrote:?}");
    let whole = log(dir.path());

    // started again, with one more member's word: this node knows what it accepted, and writes nothing twice
    drop(client);
    let client = start(dir.path()).await;
    assert_eq!(quorum(&client, "accepted", &n).await.unwrap(), [id('a')], "its own, not what others said");
    accept_here(&client, &n, "ab").await;
    quorum(&client, "write", &n).await.unwrap();
    assert_eq!(quorum(&client, "final", &n).await.unwrap(), [id('b')], "writing takes no news from who asks");
    assert_eq!(consensus(dir.path(), &n), wrote);
    assert_eq!(log(dir.path()).len(), whole.len() + 1, "only the accept of b");
}

/// More than a page of the node's, and of files
#[tokio::test(flavor = "multi_thread")]
async fn a_long_output_is_read_whole() {
    let dir = tempfile::tempdir().unwrap();
    let client = start(dir.path()).await;
    let n = ntwk_of(&client, &[], 1).await;
    let events: Vec<String> = (0..1100).map(|i| id_from_hex(&format!("{i:064x}"))).collect();
    let none = || Value::List { elem_type: ValueType::String, items: vec![] };
    let items = events.iter().map(|e| Value::Record { type_name: "accepted".into(), fields: vec![("event".into(), s(e)), ("follows".into(), none())] }).collect();
    call(&client, "accepting.accept", vec![s(&n), s(RULES), Value::List { elem_type: ValueType::Record("accepted".into()), items }]).await.unwrap();
    let all: BTreeSet<String> = events.into_iter().collect();
    for f in ["accepted", "final"] {
        assert_eq!(quorum(&client, f, &n).await.unwrap().into_iter().collect::<BTreeSet<_>>(), all, "{f}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ntwk_without_members_has_no_quorum() {
    let dir = tempfile::tempdir().unwrap();
    let client = start(dir.path()).await;
    let me = Who::new(1);
    let n = me.write(&client, encode(None, &me.key(), &[], b"kind test\n").unwrap()).await;
    for f in ["outputs", "final", "write"] {
        assert!(quorum(&client, f, &n).await.unwrap_err().contains("names no members"), "{f}");
        assert!(quorum(&client, f, &id('0')).await.unwrap_err().contains("isn't here"), "{f}");
    }
    let named = |body: String| call(&client, "quorum.named", vec![Value::Bytes(body.into_bytes())]);
    assert!(matches!(named("kind test\n".into()).await, Ok(Value::Option { value: None, .. })));
    assert!(matches!(named(format!("quorum 1\nmember {}\n", me.key())).await, Ok(Value::Option { value: Some(_), .. })));
    assert!(named("quorum 2\n".into()).await.unwrap_err().contains("more than half"));
}
