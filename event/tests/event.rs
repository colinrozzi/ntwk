//! Every rule of the event's encoding in docs/proposals/NTWKS.md, each with what it refuses. Texts
//! are written out by hand here, not by `encode`, so the two check each other.

use ntwk_event::{encode, id_of, is_id, key_bytes, parse, to_sign, Refused};

fn id(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

fn key() -> String {
    format!("ed25519:{}", "1".repeat(64))
}

fn genesis(body: &str) -> String {
    format!("evt 1\nauthor {}\nbody {}\n{body}", key(), body.len())
}

/// An event in ntwk a, with these lines for parents
fn child(parents: &str) -> String {
    format!("evt 1\nntwk {}\nauthor {}\n{parents}body 2\nhi", id('a'), key())
}

fn malformed(text: impl AsRef<[u8]>) {
    let text = text.as_ref();
    let shown = String::from_utf8_lossy(text);
    assert!(matches!(parse(text), Err(Refused::Malformed(_))), "{shown:?} gave {:?}", parse(text));
}

fn unknown(text: impl AsRef<[u8]>, what: &str) {
    let text = text.as_ref();
    let shown = String::from_utf8_lossy(text);
    match parse(text) {
        Err(Refused::Unknown(why)) => assert!(why.contains(what), "{shown:?}: {why}"),
        other => panic!("{shown:?} gave {other:?}"),
    }
}

// ── what an event is ────────────────────────────────────────────────────────

/// The encoding and the ids, pinned: the ids here are `sha256sum`'s, of texts `printf` wrote
#[test]
fn the_encoding_is_fixed() {
    let body = b"hi\n\0\xff";
    let text = encode(Some(&id('a')), &key(), &[id('b'), id('c')], body).unwrap();
    let mut by_hand = format!("evt 1\nntwk {}\nauthor {}\nparent {}\nparent {}\nbody 5\n", id('a'), key(), id('b'), id('c')).into_bytes();
    by_hand.extend_from_slice(body);
    assert_eq!(text, by_hand);
    let ev = parse(&text).unwrap();
    assert_eq!(ev.id, "sha256:86db4ead471136f4c188ba95093e2e8fc39c58d834d46aa3354ca3d7121355c0");
    assert_eq!((ev.ntwk.as_deref(), ev.author.as_str()), (Some(id('a').as_str()), key().as_str()));
    assert_eq!((ev.parents.as_slice(), ev.body), (&[id('b'), id('c')][..], &body[..]));
    assert_eq!(ev.network(), id('a'));

    let g = encode(None, &key(), &[], b"").unwrap();
    assert_eq!(g, genesis("").into_bytes());
    let g = parse(&g).unwrap();
    assert_eq!(g.id, "sha256:687386edd96b50fb41b79bac82709e15b9a5bb874129a911265b027bc0026090");
    assert_eq!((g.ntwk.as_deref(), g.parents.len()), (None, 0));
    assert_eq!(g.network(), g.id, "a genesis's id is its ntwk's");
}

#[test]
fn an_author_signs_evt_sig_and_the_id() {
    assert_eq!(to_sign(&id('a')), format!("evt-sig sha256:{}", "a".repeat(64)));
}

#[test]
fn encode_gives_parents_their_one_order() {
    let sorted = encode(Some(&id('a')), &key(), &[id('b'), id('c')], b"x").unwrap();
    assert_eq!(encode(Some(&id('a')), &key(), &[id('c'), id('b'), id('c')], b"x").unwrap(), sorted);
}

#[test]
fn encode_writes_only_events() {
    let refused = |r: Result<Vec<u8>, Refused>| assert!(matches!(r, Err(Refused::Malformed(_))), "{r:?}");
    refused(encode(Some(&id('a')), &key(), &[], b"x"));
    refused(encode(None, &key(), &[id('b')], b"x"));
    refused(encode(None, &"1".repeat(64), &[], b"x"));
    refused(encode(Some(&"a".repeat(64)), &key(), &[id('b')], b"x"));
    refused(encode(Some(&id('a')), &key(), &["b\nparent c".to_string()], b"x"));
}

// ── the first line ──────────────────────────────────────────────────────────

#[test]
fn another_version_is_unknown_not_malformed() {
    // whatever follows it: only that version's rules could say
    unknown("evt 2\n", "2");
    unknown(genesis("x").replace("evt 1", "evt 2"), "2");
    unknown(format!("evt {}\n", "9".repeat(50)), "999");
    for first in ["evt", "evt ", "evt x", "evt 01", "evt +1", "evt -1", "evt  1", "evt 1 ", " evt 1", "EVT 1", "evt 1\r", "evt\t1", "evt 1.0", "ntwk 1", ""] {
        malformed(genesis("x").replace("evt 1", first));
    }
}

// ── ids and keys ────────────────────────────────────────────────────────────

#[test]
fn ids_and_keys_are_named_64_lowercase_hex() {
    let hex = "a".repeat(64);
    for bad in [
        hex.clone(),
        format!("sha256:{}", "a".repeat(63)),
        format!("sha256:{}", "a".repeat(65)),
        format!("sha256:{}", "A".repeat(64)),
        format!("sha256:{}", "g".repeat(64)),
        format!("SHA256:{hex}"),
        format!("sha256 {hex}"),
        format!("sha256: {hex}"),
        format!("sha256:sha256:{hex}"),
        format!(":{hex}"),
        "sha256:".to_string(),
        "sha512:".to_string(),
        String::new(),
    ] {
        assert!(!is_id(&bad), "{bad}");
        malformed(child(&format!("parent {bad}\n")));
        malformed(child(&format!("parent {}\n", id('b'))).replace(&format!("ntwk {}", id('a')), &format!("ntwk {bad}")));
        let bad_key = bad.replace("sha256", "ed25519").replace("SHA256", "ED25519");
        assert!(key_bytes(&bad_key).is_none(), "{bad_key}");
        malformed(genesis("x").replace(&key(), &bad_key));
    }
    assert_eq!(key_bytes(&key()), Some([0x11; 32]));
    assert!(is_id(&id_of(b"")));
}

#[test]
fn another_algorithm_is_unknown_not_malformed() {
    let b = format!("parent {}\n", id('b'));
    unknown(child("parent blake3:abcd\n"), "blake3");
    unknown(child(&b).replace(&format!("ntwk {}", id('a')), "ntwk sha3-512:00"), "sha3-512");
    unknown(genesis("x").replace(&key(), "ml-dsa-65:AbC="), "ml-dsa-65");
    // an id's algorithm isn't a key's, nor the other way round
    unknown(genesis("x").replace(&key(), &id('a')), "sha256");
    unknown(child(&format!("parent {}\n", key())), "ed25519");
    // but malformed is malformed, whatever its algorithms
    malformed(child(&format!("{b}parent blake3:abcd\n")));
    malformed(child("parent blake3:abcd\n").replace("body 2", "body 3"));
    malformed(genesis("x").replace(&key(), "ml-dsa-65:AbC=").replace("author", "ntwk sha3-512:00\nauthor"));
}

// ── the lines ───────────────────────────────────────────────────────────────

#[test]
fn lines_come_in_order_once_and_no_others() {
    let (n, a, p) = (format!("ntwk {}\n", id('a')), format!("author {}\n", key()), format!("parent {}\n", id('b')));
    let good = format!("evt 1\n{n}{a}{p}body 0\n");
    assert!(parse(good.as_bytes()).is_ok());
    for lines in [
        format!("{a}{n}{p}body 0\n"),
        format!("{n}{p}{a}body 0\n"),
        format!("{p}{n}{a}body 0\n"),
        format!("{n}{n}{a}{p}body 0\n"),
        format!("{n}{a}{a}{p}body 0\n"),
        format!("{n}{p}body 0\n"),
        format!("{n}{a}{p}"),
        format!("{n}{a}kind chat\n{p}body 0\n"),
        format!("{n}{a}{p}\nbody 0\n"),
        format!("{n}{a}{p}body 0\n").replace("ntwk ", "sm "),
        format!("{n}{a}{p}body 0\n").replace("parent ", "parent  "),
        format!("{n}{a}{p}body 0\n").replace("author ", "author"),
        format!("{n}{a}{p}body 0\n").replace('\n', "\r\n"),
        format!("{n}{a}{p}body 0\n").replace("\nparent", " \nparent"),
    ] {
        malformed(format!("evt 1\n{lines}"));
    }
    let mut not_text = good.into_bytes();
    not_text[12] = 0xff;
    malformed(not_text);
}

#[test]
fn an_event_cut_off_anywhere_is_malformed() {
    let text = child(&format!("parent {}\n", id('b')));
    for n in 0..text.len() {
        malformed(&text[..n]);
    }
}

#[test]
fn parents_are_sorted_with_none_twice() {
    let p = |c| format!("parent {}\n", id(c));
    assert!(parse(child(&format!("{}{}{}", p('b'), p('c'), p('d'))).as_bytes()).is_ok());
    malformed(child(&format!("{}{}", p('c'), p('b'))));
    malformed(child(&format!("{}{}", p('b'), p('b'))));
    malformed(child(&format!("{}{}{}", p('b'), p('c'), p('b'))));
}

#[test]
fn the_body_is_raw_and_as_long_as_it_says() {
    for body in [&b""[..], b"\n", b"\0\xff\xfe", b"evt 1\nbody 0\n"] {
        let text = encode(None, &key(), &[], body).unwrap();
        assert_eq!(parse(&text).unwrap().body, body);
    }
    // ten bytes, so a length can have a zero in it
    let good = genesis("0123456789");
    assert!(parse(good.as_bytes()).is_ok());
    for len in ["9", "11", "010", "+10", "-10", "10 ", " 10", "0xa", "ten", "", "1e1", "18446744073709551626", &"9".repeat(60)] {
        malformed(good.replace("body 10", &format!("body {len}")));
    }
    malformed(format!("{good}\n"));
    malformed(genesis("").replace("body 0", "body 00"));
}

// ── the genesis ─────────────────────────────────────────────────────────────

#[test]
fn no_ntwk_line_if_and_only_if_no_parents() {
    let (n, p) = (format!("ntwk {}\n", id('a')), format!("parent {}\n", id('b')));
    let text = |n: &str, p: &str| format!("evt 1\n{n}author {}\n{p}body 2\nhi", key());
    assert!(parse(text("", "").as_bytes()).is_ok());
    assert!(parse(text(&n, &p).as_bytes()).is_ok());
    malformed(text(&n, ""));
    malformed(text("", &p));
}

/// A vouch reads back as one, is the same event each time, and nothing else reads as one
#[test]
fn a_vouch_names_a_node() {
    let (person, node) = (ntwk_event::key_from_hex(&"a".repeat(64)), ntwk_event::key_from_hex(&"b".repeat(64)));
    let text = ntwk_event::vouch(&person, &node).unwrap();
    assert_eq!(text, ntwk_event::vouch(&person, &node).unwrap());
    let e = ntwk_event::parse(&text).unwrap();
    assert_eq!((e.author.as_str(), ntwk_event::vouched(&e)), (person.as_str(), Some(node.clone())));

    assert!(ntwk_event::vouch(&person, &"b".repeat(64)).is_err(), "a key without its algorithm");
    let good = format!("kind node\nkey {node}\n");
    for body in [good.trim_end().to_string(), format!("{good}more\n"), good.replace("node\n", "chat\n"), "kind node\nkey me\n".to_string()] {
        let t = ntwk_event::encode(None, &person, &[], body.as_bytes()).unwrap();
        assert_eq!(ntwk_event::vouched(&ntwk_event::parse(&t).unwrap()), None, "{body:?}");
    }
    // the same words inside a ntwk are something said there
    let id = ntwk_event::id_from_hex(&"c".repeat(64));
    let t = ntwk_event::encode(Some(&id), &person, &[id.clone()], good.as_bytes()).unwrap();
    assert_eq!(ntwk_event::vouched(&ntwk_event::parse(&t).unwrap()), None);
}

/// An accepting ntwk's events read back, are the same each time, and nothing else reads as them
#[test]
fn an_accept_names_what_it_accepts() {
    let (node, input, rules) = (key(), id('a'), "tickets 1");
    let text = ntwk_event::accepting(&node, &input, rules).unwrap();
    assert_eq!(text, genesis(&format!("kind accepting\ninput {input}\nrules {rules}\n")).into_bytes());
    let g = parse(&text).unwrap();
    assert_eq!(ntwk_event::accepting_of(&g), Some((input.clone(), rules.to_string())));
    assert!(ntwk_event::accepting(&node, "a", rules).is_err());
    assert!(ntwk_event::accepting(&node, &input, "").is_err() && ntwk_event::accepting(&node, &input, "a\nb").is_err());

    // it follows what it accepts, and the accepts of what that follows, or the genesis if that's nothing
    let first = ntwk_event::accept(&node, &g.id, &input, &[]).unwrap();
    let first = parse(&first).unwrap();
    let mut parents = vec![g.id.clone(), input.clone()];
    parents.sort();
    assert_eq!((first.ntwk.as_ref(), &first.parents), (Some(&g.id), &parents));
    assert_eq!(ntwk_event::accepted(&first), Some(input));
    let follows = [id('f'), first.id.clone()];
    let next = ntwk_event::accept(&node, &g.id, &id('b'), &follows).unwrap();
    assert_eq!(next, ntwk_event::accept(&node, &g.id, &id('b'), &[follows[1].clone(), follows[0].clone()]).unwrap());
    let next = parse(&next).unwrap();
    assert_eq!((next.parents.len(), next.parents.contains(&g.id)), (3, false));
    assert_eq!(ntwk_event::accepted(&next), Some(id('b')));

    assert_eq!((ntwk_event::accepted(&g), ntwk_event::accepting_of(&next)), (None, None));
    // one that names an event it doesn't follow accepts nothing
    let body = format!("kind accept\nevent {}\n", id('c'));
    let t = encode(Some(&g.id), &node, &[id('b')], body.as_bytes()).unwrap();
    assert_eq!(ntwk_event::accepted(&parse(&t).unwrap()), None);
}
