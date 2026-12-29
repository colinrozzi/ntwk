//! The events of an accepting ntwk (../README.md). What a package writes to a node is tested in ../../quorum/tests/runtime.

use ntwk_accepting::{accept, accepted, accepting, accepting_of};
use ntwk_event::{encode, parse};

fn id(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

fn key() -> String {
    format!("ed25519:{}", "1".repeat(64))
}

/// An accepting ntwk's events read back, are the same each time, and nothing else reads as them
#[test]
fn an_accept_names_what_it_accepts() {
    let (node, input, rules) = (key(), id('a'), "tickets 1");
    let text = accepting(&node, &input, rules).unwrap();
    assert_eq!(text, encode(None, &node, &[], format!("kind accepting\ninput {input}\nrules {rules}\n").as_bytes()).unwrap());
    let g = parse(&text).unwrap();
    assert_eq!(accepting_of(&g), Some((input.clone(), rules.to_string())));
    assert!(accepting(&node, "a", rules).is_err());
    assert!(accepting(&node, &input, "").is_err() && accepting(&node, &input, "a\nb").is_err());

    // it follows what it accepts, and the accepts of what that follows, or the genesis if that's nothing
    let first = accept(&node, &g.id, &input, &[]).unwrap();
    let first = parse(&first).unwrap();
    let mut parents = vec![g.id.clone(), input.clone()];
    parents.sort();
    assert_eq!((first.ntwk.as_ref(), &first.parents), (Some(&g.id), &parents));
    assert_eq!(accepted(&first), Some(input));
    let follows = [id('f'), first.id.clone()];
    let next = accept(&node, &g.id, &id('b'), &follows).unwrap();
    assert_eq!(next, accept(&node, &g.id, &id('b'), &[follows[1].clone(), follows[0].clone()]).unwrap());
    let next = parse(&next).unwrap();
    assert_eq!((next.parents.len(), next.parents.contains(&g.id)), (3, false));
    assert_eq!(accepted(&next), Some(id('b')));

    assert_eq!((accepted(&g), accepting_of(&next)), (None, None));
    // one that names an event it doesn't follow accepts nothing
    let body = format!("kind accept\nevent {}\n", id('c'));
    let t = encode(Some(&g.id), &node, &[id('b')], body.as_bytes()).unwrap();
    assert_eq!(accepted(&parse(&t).unwrap()), None);
}
