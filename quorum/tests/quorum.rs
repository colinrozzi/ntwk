//! The quorum rule (docs/proposals/QUORUM.md): what a genesis names, which accepts count, and when an event is
//! final, in every order they can come in.

use ntwk_accepting::{accept, accepted, accepting, accepting_of};
use ntwk_event::{id_of, parse};
use ntwk_quorum::{members, quorum_rules, settle, settled, Members, Quorum};

const RULES: &str = "tags 1";

fn id(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

fn key(n: u8) -> String {
    format!("ed25519:{}", format!("{n:02x}").repeat(32))
}

/// Three members, 2 of 3
fn three() -> Members {
    Members { threshold: 2, nodes: vec![key(1), key(2), key(3)] }
}

fn output(node: u8, rules: &str) -> String {
    id_of(&accepting(&key(node), &id('0'), rules).unwrap())
}

/// A node's accept of an event, the first in its output
fn by(node: u8, event: char) -> Vec<u8> {
    accept(&key(node), &output(node, RULES), &id(event), &[]).unwrap()
}

/// What becomes final, in turn, as these come in
fn finals(accepts: &[&Vec<u8>]) -> Vec<String> {
    let mut q = Quorum::new(&three(), &id('0'), RULES).unwrap();
    accepts.iter().filter_map(|a| q.take(&parse(a).unwrap())).collect()
}

fn orders<T: Clone>(all: &[T]) -> Vec<Vec<T>> {
    if all.is_empty() {
        return vec![vec![]];
    }
    (0..all.len())
        .flat_map(|i| {
            let mut rest = all.to_vec();
            let first = rest.remove(i);
            orders(&rest).into_iter().map(move |o| [vec![first.clone()], o].concat())
        })
        .collect()
}

#[test]
fn a_genesis_names_its_members_or_none() {
    let lines = |k: &str, n: &[u8]| format!("kind x\nquorum {k}\n{}", n.iter().map(|n| format!("member {}\n", key(*n))).collect::<String>());
    assert_eq!(members(lines("2", &[1, 2, 3]).as_bytes()), Ok(Some(three())));
    assert_eq!(members(lines("1", &[1]).as_bytes()).unwrap().unwrap().threshold, 1);
    assert_eq!(members(b"kind x\nname quorum 2\n"), Ok(None));
    assert_eq!(members(b"\xff"), Ok(None), "not text, so it names none");
    // after a blank line it's content
    assert_eq!(members(b"kind x\n\nquorum 9\n"), Ok(None));
    for bad in [
        lines("1", &[1, 2]),
        lines("1", &[1, 2, 3]),
        lines("4", &[1, 2, 3]),
        lines("0", &[]),
        lines("2", &[]),
        lines("+2", &[1, 2, 3]),
        lines("02", &[1, 2, 3]),
        lines("2", &[1, 2, 2]),
        lines("2", &[1, 2, 3]).replace("ed25519:", ""),
        format!("{}quorum 2\n", lines("2", &[1, 2, 3])),
        format!("kind x\nmember {}\n", key(1)),
    ] {
        assert!(members(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn final_at_the_threshold_once_in_any_order() {
    // two rivals, a on 2 of 3 members
    let accepts = [by(1, 'a'), by(2, 'a'), by(3, 'b')];
    for o in orders(&accepts.iter().collect::<Vec<_>>()) {
        assert_eq!(finals(&o), [id('a')]);
    }
    // all three members on one, and one of them twice
    for o in orders(&[&by(1, 'a'), &by(2, 'a'), &by(3, 'a'), &by(1, 'a')]) {
        assert_eq!(finals(&o), [id('a')]);
    }
    // one member, however often, is one
    let again = accept(&key(1), &output(1, RULES), &id('a'), &[id('f')]).unwrap();
    assert!(finals(&[&by(1, 'a'), &again, &by(1, 'a')]).is_empty());
}

#[test]
fn a_split_settles_with_the_next() {
    let split = [by(1, 'a'), by(2, 'b'), by(3, 'c')];
    let next = [by(1, 'd'), by(2, 'd'), by(3, 'd')];
    for o in orders(&split.iter().collect::<Vec<_>>()) {
        assert!(finals(&o).is_empty());
        for n in orders(&next.iter().collect::<Vec<_>>()) {
            assert_eq!(finals(&[o.clone(), n].concat()), [id('d')]);
        }
    }
}

/// Anyone can write in any ntwk, so what counts is a member's own word, in its own output by these rules
#[test]
fn only_a_members_word_in_its_own_output_counts() {
    let outsider = by(4, 'a');
    let forged = accept(&key(4), &output(2, RULES), &id('a'), &[]).unwrap();
    let elsewhere = accept(&key(2), &output(3, RULES), &id('a'), &[]).unwrap();
    let other_rules = accept(&key(2), &output(2, "tags 2"), &id('a'), &[]).unwrap();
    let genesis = accepting(&key(2), &id('0'), RULES).unwrap();
    assert!(finals(&[&by(1, 'a'), &outsider, &forged, &elsewhere, &other_rules, &genesis]).is_empty());
}

#[test]
fn a_consensus_accept_is_proved_by_its_parents() {
    let mut q = Quorum::new(&three(), &id('0'), RULES).unwrap();
    assert_eq!(q.outputs().map(String::from).collect::<Vec<_>>(), [output(1, RULES), output(2, RULES), output(3, RULES)]);
    let (one, two, three) = (by(1, 'a'), by(2, 'a'), by(3, 'a'));
    q.take(&parse(&three).unwrap());
    assert_eq!(q.proof(&id('a')), None);
    q.take(&parse(&one).unwrap());
    let mut want = vec![id_of(&one), id_of(&three)];
    assert_eq!(q.proof(&id('a')), Some(want.clone()));
    q.take(&parse(&two).unwrap());
    assert_eq!(q.proof(&id('a')).unwrap().len(), 2, "the threshold, and no more");
    assert_eq!(q.finals().collect::<Vec<_>>(), [&id('a')]);

    let genesis = accepting(&key(9), &id('0'), &quorum_rules(RULES)).unwrap();
    assert_eq!(accepting_of(&parse(&genesis).unwrap()), Some((id('0'), quorum_rules(RULES))));
    let text = settle(&key(9), &id_of(&genesis), &id('a'), &want).unwrap();
    let e = parse(&text).unwrap();
    want.sort();
    assert_eq!((e.parents.clone(), settled(&e)), (want, Some(id('a'))), "its parents are exactly the member accepts");
    // it's no accept of one node's, and the other way round
    assert_eq!((accepted(&e), settled(&parse(&one).unwrap())), (None, None));
    assert!(settle(&key(9), &id_of(&genesis), &id('a'), &[]).is_err());
}
