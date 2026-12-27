//! Causal delivery of real events (ntwk-event's), given in every way they can arrive.

use std::collections::{BTreeMap, BTreeSet};

use ntwk_causal::{Causal, Event, Place};

// ── events ──────────────────────────────────────────────────────────────────

fn event(ntwk: Option<&Event>, parents: &[&Event], body: &str) -> Event {
    let author = ntwk_event::key_from_hex(&"a".repeat(64));
    let parents: Vec<String> = parents.iter().map(|p| p.id.clone()).collect();
    let text = ntwk_event::encode(ntwk.map(|n| n.id.as_str()), &author, &parents, body.as_bytes()).unwrap();
    let e = ntwk_event::parse(&text).unwrap();
    Event { id: e.id.clone(), ntwk: e.network().to_string(), parents: e.parents, waits_for: None }
}

fn genesis(name: &str) -> Event {
    event(None, &[], name)
}

fn ids(events: &[&Event]) -> Vec<String> {
    events.iter().map(|e| e.id.clone()).collect()
}

fn sorted(events: &[&Event]) -> Vec<String> {
    let mut v = ids(events);
    v.sort();
    v
}

fn took(c: &mut Causal, events: &[&Event]) -> Vec<String> {
    c.take(events.iter().map(|e| (*e).clone())).into_iter().map(|p| p.id).collect()
}

fn order(c: &Causal) -> Vec<String> {
    c.delivered(None).map(|p| p.id.clone()).collect()
}

fn heads(c: &Causal) -> Vec<String> {
    c.heads().map(String::from).collect()
}

fn missing(c: &Causal) -> Vec<String> {
    c.missing().map(String::from).collect()
}

/// Everything it answers
type Said = (Vec<Place>, Vec<String>, BTreeMap<String, Vec<String>>, Vec<String>);

fn said(c: &Causal) -> Said {
    let waiting = c.waiting().into_iter().map(|(e, on)| (e.to_string(), on.into_iter().map(String::from).collect())).collect();
    (c.delivered(None).cloned().collect(), heads(c), waiting, missing(c))
}

// ── one thing at a time ─────────────────────────────────────────────────────

#[test]
fn in_order_each_is_delivered_as_it_comes() {
    let g = genesis("n");
    let a = event(Some(&g), &[&g], "a");
    let b = event(Some(&g), &[&a], "b");
    let mut c = Causal::new(&g.id);
    for (depth, e) in [&g, &a, &b].into_iter().enumerate() {
        assert_eq!(c.take([e.clone()]), [Place { depth: depth as u32, id: e.id.clone() }]);
        assert_eq!(heads(&c), ids(&[e]));
        assert_eq!(c.depth(&e.id), Some(depth as u32));
    }
    assert!(c.waiting().is_empty());
}

#[test]
fn out_of_order_waits_for_parents() {
    let g = genesis("n");
    let a = event(Some(&g), &[&g], "a");
    let b = event(Some(&g), &[&a], "b");
    let mut c = Causal::new(&g.id);
    assert!(took(&mut c, &[&b]).is_empty());
    assert!(took(&mut c, &[&a]).is_empty());
    assert_eq!((order(&c), heads(&c), c.depth(&b.id)), (vec![], vec![], None));
    // b's parent is here, but waits itself: only the genesis is missing
    assert_eq!(c.waiting(), BTreeMap::from([(a.id.as_str(), vec![g.id.as_str()]), (b.id.as_str(), vec![a.id.as_str()])]));
    assert_eq!(missing(&c), ids(&[&g]));
    assert_eq!(took(&mut c, &[&g]), ids(&[&g, &a, &b]));
    assert!(c.waiting().is_empty());
}

#[test]
fn duplicates_are_delivered_once() {
    let g = genesis("n");
    let a = event(Some(&g), &[&g], "a");
    let b = event(Some(&g), &[&a], "b");
    let mut c = Causal::new(&g.id);
    // of a delivered event, of a waiting one, and within one call
    assert_eq!(took(&mut c, &[&g, &g]), ids(&[&g]));
    assert!(took(&mut c, &[&b, &b]).is_empty());
    assert!(took(&mut c, &[&g, &b]).is_empty());
    assert_eq!(took(&mut c, &[&a, &a, &b]), ids(&[&a, &b]));
    assert!(took(&mut c, &[&g, &a, &b]).is_empty());
    assert_eq!(order(&c), ids(&[&g, &a, &b]));
    assert_eq!(heads(&c), ids(&[&b]));
}

#[test]
fn a_late_parent_lets_its_children_through() {
    let g = genesis("n");
    let late = event(Some(&g), &[&g], "late");
    let here = event(Some(&g), &[&g], "here");
    let both = event(Some(&g), &[&late, &here], "both");
    let after = event(Some(&g), &[&both], "after");
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&g, &after, &both, &here]), ids(&[&g, &here]));
    assert_eq!(missing(&c), ids(&[&late]));
    assert_eq!(heads(&c), ids(&[&here]));

    let new = c.take([late.clone()]);
    assert_eq!(new.iter().map(|p| p.id.clone()).collect::<Vec<_>>(), ids(&[&late, &both, &after]));
    let mut whole = vec![g.id.clone()];
    whole.extend(sorted(&[&late, &here]));
    whole.extend(ids(&[&both, &after]));
    assert_eq!(order(&c), whole);
    assert_eq!(heads(&c), ids(&[&after]));
    // from the first new place: what an app that reads the order computes again
    let again: Vec<String> = c.delivered(Some(&new[0])).map(|p| p.id.clone()).collect();
    let at = whole.iter().position(|id| *id == late.id).unwrap();
    assert_eq!(again, whole[at..]);
}

#[test]
fn a_parent_that_never_comes_holds_back_only_what_follows_it() {
    let g = genesis("n");
    let never = event(Some(&g), &[&g], "never");
    let child = event(Some(&g), &[&never], "child");
    let grandchild = event(Some(&g), &[&child, &g], "grandchild");
    let a = event(Some(&g), &[&g], "a");
    let b = event(Some(&g), &[&a], "b");
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&g, &child, &grandchild, &a, &b]), ids(&[&g, &a, &b]));
    assert_eq!(heads(&c), ids(&[&b]));
    assert_eq!(missing(&c), ids(&[&never]));
    assert_eq!(c.waiting(), BTreeMap::from([(child.id.as_str(), vec![never.id.as_str()]), (grandchild.id.as_str(), vec![child.id.as_str()])]));
}

#[test]
fn concurrent_events_are_all_heads_by_id() {
    let g = genesis("n");
    let a = event(Some(&g), &[&g], "a");
    let b = event(Some(&g), &[&g], "b");
    let both = event(Some(&g), &[&a, &b], "both");
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&b, &a, &g])[1..], sorted(&[&a, &b]));
    assert_eq!(heads(&c), sorted(&[&a, &b]));
    took(&mut c, &[&both]);
    assert_eq!(heads(&c), ids(&[&both]));
}

// ── parents in other ntwks ──────────────────────────────────────────────────

#[test]
fn a_parent_shown_to_be_elsewhere_holds_nothing_back() {
    let (g, other) = (genesis("n"), genesis("other"));
    let cited = event(Some(&other), &[&other], "cited");
    let a = event(Some(&g), &[&g, &cited], "a");

    // shown before
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&cited, &g, &a]), ids(&[&g, &a]));
    // or after: until then nothing says it isn't late
    let mut d = Causal::new(&g.id);
    assert_eq!(took(&mut d, &[&g, &a]), ids(&[&g]));
    assert_eq!(missing(&d), ids(&[&cited]));
    assert_eq!(took(&mut d, &[&cited]), ids(&[&a]));
    assert_eq!(said(&c), said(&d));
    // it's in neither the order nor the heads, and adds no depth
    assert_eq!((heads(&c), c.depth(&a.id)), (ids(&[&a]), Some(1)));
}

#[test]
fn a_ntwk_is_a_parent_elsewhere_like_any_event() {
    let (g, other) = (genesis("n"), genesis("other"));
    let a = event(Some(&g), &[&g, &other], "a");
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&g, &a, &other]), ids(&[&g, &a]));
}

#[test]
fn the_apps_rule_says_which_parents_to_wait_for() {
    let (g, other) = (genesis("n"), genesis("other"));
    let cited = event(Some(&other), &[&other], "cited");
    let late = event(Some(&g), &[&g], "late");
    let mut a = event(Some(&g), &[&late, &cited], "a");
    // also an id that's no parent of it: that's no part of its past, so it isn't waited for
    a.waits_for = Some(vec![late.id.clone(), "nothing".into()]);
    let mut c = Causal::new(&g.id);
    assert_eq!(took(&mut c, &[&g, &a]), ids(&[&g]));
    assert_eq!(missing(&c), ids(&[&late]));
    // cited never comes, and holds nothing back
    assert_eq!(took(&mut c, &[&late]), ids(&[&late, &a]));
    // the default is all of them, and what's elsewhere is, whatever the rule says
    a.waits_for = Some(a.parents.clone());
    let mut d = Causal::new(&g.id);
    assert_eq!(took(&mut d, &[&g, &a, &late]), ids(&[&g, &late]));
    assert_eq!(took(&mut d, &[&cited]), ids(&[&a]));
    assert_eq!(order(&c), order(&d));
}

#[test]
fn with_every_parent_elsewhere_it_follows_the_genesis() {
    let (g, other) = (genesis("n"), genesis("other"));
    let mut a = event(Some(&g), &[&other], "a");
    a.waits_for = Some(vec![]);
    let mut c = Causal::new(&g.id);
    assert!(took(&mut c, &[&a]).is_empty());
    assert_eq!(missing(&c), ids(&[&g]));
    assert_eq!(took(&mut c, &[&g]), ids(&[&g, &a]));
    assert_eq!((c.depth(&a.id), heads(&c)), (Some(1), ids(&[&a])));
}

#[test]
fn a_parent_the_rule_leaves_out_is_no_head_whenever_it_comes() {
    let g = genesis("n");
    let left_out = event(Some(&g), &[&g], "left out");
    let mut a = event(Some(&g), &[&g, &left_out], "a");
    a.waits_for = Some(vec![g.id.clone()]);
    let (mut c, mut d) = (Causal::new(&g.id), Causal::new(&g.id));
    took(&mut c, &[&g, &a, &left_out]);
    took(&mut d, &[&g, &left_out, &a]);
    assert_eq!(heads(&c), ids(&[&a]));
    assert_eq!(said(&c), said(&d));
}

// ── only the events given count ─────────────────────────────────────────────

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// What it should say of these events, the slow way: go over them all until nothing changes
fn by_hand(ntwk: &str, given: &[Event]) -> Said {
    let here: BTreeMap<&str, &Event> = given.iter().filter(|e| e.ntwk == ntwk).map(|e| (e.id.as_str(), e)).collect();
    let elsewhere: BTreeSet<&str> = given.iter().filter(|e| e.ntwk != ntwk).map(|e| e.id.as_str()).collect();
    let waits = |e: &Event| -> Vec<String> {
        let mut w: Vec<String> = e.parents.iter().filter(|p| !elsewhere.contains(p.as_str()) && e.waits_for.as_ref().is_none_or(|r| r.contains(p))).cloned().collect();
        if w.is_empty() && e.id != ntwk {
            w.push(ntwk.to_string());
        }
        w
    };
    let mut depth: BTreeMap<String, u32> = BTreeMap::new();
    loop {
        let before = depth.len();
        for (id, e) in &here {
            let w = waits(e);
            if w.iter().all(|p| depth.contains_key(p)) {
                depth.insert(id.to_string(), w.iter().map(|p| depth[p] + 1).max().unwrap_or(0));
            }
        }
        if depth.len() == before {
            break;
        }
    }
    let mut order: Vec<Place> = depth.iter().map(|(id, d)| Place { depth: *d, id: id.clone() }).collect();
    order.sort_by_key(|p| (p.depth, p.id.clone()));
    let followed: BTreeSet<String> = depth.keys().flat_map(|id| waits(here[id.as_str()]).into_iter().chain(here[id.as_str()].parents.clone())).collect();
    let heads = depth.keys().filter(|id| !followed.contains(*id)).cloned().collect();
    let waiting: BTreeMap<String, Vec<String>> =
        here.iter().filter(|(id, _)| !depth.contains_key(**id)).map(|(id, e)| (id.to_string(), waits(e).into_iter().filter(|p| !depth.contains_key(p)).collect())).collect();
    let missing: BTreeSet<String> = waiting.values().flatten().filter(|p| !here.contains_key(p.as_str())).cloned().collect();
    (order, heads, waiting, missing.into_iter().collect())
}

#[test]
fn whatever_the_order_the_same_events_give_the_same_answers() {
    let (mut held_back, mut let_through) = (0, 0);
    for seed in 0..60 {
        let mut rng = Rng(seed);
        // a graph over two ntwks, whose events name parents in either
        let (g, other) = (genesis("n"), genesis("other"));
        let mut all = vec![g.clone(), other.clone()];
        for i in 0..40 {
            let home = if rng.below(4) == 0 { &other } else { &g };
            let named: BTreeSet<usize> = (0..1 + rng.below(3)).map(|_| all.len() - 1 - rng.below(all.len().min(8))).collect();
            let parents: Vec<&Event> = named.iter().map(|&i| &all[i]).collect();
            let mut e = event(Some(home), &parents, &format!("{i}"));
            // the app can tell, of some
            if rng.below(3) == 0 {
                e.waits_for = Some(parents.iter().filter(|p| p.ntwk == home.id).map(|p| p.id.clone()).collect());
            }
            all.push(e);
        }
        // some never come
        all.retain(|e| e.id == g.id || rng.below(12) != 0);

        for _ in 0..6 {
            let mut coming = all.clone();
            coming.extend((0..10).map(|_| all[rng.below(all.len())].clone()));
            rng.shuffle(&mut coming);
            let mut c = Causal::new(&g.id);
            let (mut given, mut handed) = (Vec::new(), BTreeSet::new());
            while !coming.is_empty() {
                let batch: Vec<Event> = coming.drain(..(1 + rng.below(5)).min(coming.len())).collect();
                given.extend(batch.clone());
                let new = c.take(batch);
                assert!(new.windows(2).all(|w| w[0] < w[1]), "in order");
                for p in new {
                    let e = given.iter().find(|e| e.id == p.id).unwrap();
                    for parent in &e.parents {
                        assert!(handed.contains(parent) || !all.iter().any(|x| x.id == *parent && x.ntwk == g.id), "before its parent");
                    }
                    assert!(handed.insert(p.id), "twice");
                }
                // after every step, not only at the end
                assert_eq!(said(&c), by_hand(&g.id, &given), "seed {seed}");
            }
            assert_eq!(handed, order(&c).into_iter().collect(), "all that's delivered was handed out");
            held_back += c.waiting().len();
            let_through += handed.len();
        }
    }
    assert!(held_back > 100 && let_through > 1000, "both happen: {held_back}, {let_through}");
}

#[test]
fn a_long_chain_backwards() {
    let g = genesis("n");
    let mut chain = vec![g.clone()];
    for i in 0..20_000 {
        chain.push(event(Some(&g), &[&chain[i]], ""));
    }
    let mut c = Causal::new(&g.id);
    let forwards = chain.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    let new = c.take(chain.into_iter().rev());
    assert_eq!(new.into_iter().map(|p| p.id).collect::<Vec<_>>(), forwards);
}
