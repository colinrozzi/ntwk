//! The protocol between in-memory peers: each an app with a node of its own (a map of events,
//! checked as a node checks them) and a policy, joined by a network that carries bytes until it's
//! quiet. No Theater, no sockets.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use ntwk_sync::{App, Out, Sync};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn public(k: &SigningKey) -> String {
    hex(k.verifying_key().as_bytes())
}

/// The file of a person's vouch for a node's key
fn vouch(person: &SigningKey, node: &SigningKey) -> Vec<u8> {
    let text = ntwk_event::vouch(&ntwk_event::key_from_hex(&public(person)), &ntwk_event::key_from_hex(&public(node))).unwrap();
    let mut file = person.sign(ntwk_event::to_sign(&ntwk_event::id_of(&text)).as_bytes()).to_bytes().to_vec();
    file.extend_from_slice(&text);
    file
}

// ── events ──────────────────────────────────────────────────────────────────

/// An event file (signature, then text), and its id's hex: a genesis, or an event in a ntwk (by
/// its genesis's hex) with the genesis for its parent
fn event(k: &SigningKey, ntwk: Option<&str>, body: &str) -> (String, Vec<u8>) {
    let ntwk = ntwk.map(ntwk_event::id_from_hex);
    let author = ntwk_event::key_from_hex(&hex(k.verifying_key().as_bytes()));
    let text = ntwk_event::encode(ntwk.as_deref(), &author, ntwk.as_slice(), body.as_bytes()).unwrap();
    let id = ntwk_event::id_of(&text);
    let mut file = k.sign(ntwk_event::to_sign(&id).as_bytes()).to_bytes().to_vec();
    file.extend_from_slice(&text);
    (ntwk_event::hex_of_id(&id).unwrap().to_string(), file)
}

/// An event's machine: the ntwk it's in, by its hex
fn machine(text: &[u8]) -> Option<String> {
    Some(ntwk_event::hex_of_id(ntwk_event::parse(text).ok()?.network())?.to_string())
}

/// A chat with n posts: its genesis first
fn chat(k: &SigningKey, name: &str, n: usize) -> Vec<(String, Vec<u8>)> {
    let g = event(k, None, &format!("kind chat\nname {name}\n"));
    let mut out = vec![g.clone()];
    for i in 0..n {
        out.push(event(k, Some(&g.0), &format!("{name} {i}")));
    }
    out
}

// ── an app ──────────────────────────────────────────────────────────────────

struct Mem {
    /// the person's
    key: SigningKey,
    /// the node's, if it has one of its own: what it proves itself with
    node: Option<SigningKey>,
    /// a different key to claim than the one it signs with
    claims: Option<String>,
    events: BTreeMap<String, Vec<u8>>,
    machine_of: BTreeMap<String, String>,
    everything: bool,
    rules: BTreeMap<String, BTreeSet<String>>,
    /// stored since the network last told the protocol
    fresh: Vec<String>,
    nonces: u64,
    /// the last signature it made
    signed: Option<[u8; 64]>,
    /// a signature to give instead of making one
    borrowed: Option<[u8; 64]>,
}

impl Mem {
    fn new(seed: u8, everything: bool) -> Self {
        Mem {
            key: SigningKey::from_bytes(&[seed; 32]),
            node: None,
            claims: None,
            events: BTreeMap::new(),
            machine_of: BTreeMap::new(),
            everything,
            rules: BTreeMap::new(),
            fresh: Vec::new(),
            nonces: 0,
            signed: None,
            borrowed: None,
        }
    }

    fn me(&self) -> String {
        public(&self.key)
    }

    /// Store as a node does: an event, signed by its author
    fn store(&mut self, file: &[u8]) -> Result<String, String> {
        let (sig, text) = file.split_at(64);
        let ev = ntwk_event::parse(text).map_err(|e| format!("{e:?}"))?;
        let k = VerifyingKey::from_bytes(&ntwk_event::key_bytes(&ev.author).unwrap()).map_err(|_| "bad key")?;
        k.verify(ntwk_event::to_sign(&ev.id).as_bytes(), &ed25519_dalek::Signature::from_bytes(&<[u8; 64]>::try_from(sig).unwrap())).map_err(|_| "bad signature")?;
        let id = ntwk_event::hex_of_id(&ev.id).unwrap().to_string();
        if self.events.insert(id.clone(), file.to_vec()).is_none() {
            self.machine_of.insert(id.clone(), machine(text).ok_or("no machine")?);
            self.fresh.push(id.clone());
        }
        Ok(id)
    }

    fn holds(&self, ids: &[(String, Vec<u8>)]) -> bool {
        ids.iter().all(|(id, _)| self.events.contains_key(id))
    }

    fn machines(&self) -> BTreeSet<String> {
        self.machine_of.values().cloned().collect()
    }
}

impl App for Mem {
    fn key(&self) -> String {
        self.claims.clone().unwrap_or_else(|| public(self.node.as_ref().unwrap_or(&self.key)))
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        let sig = self.borrowed.unwrap_or_else(|| self.node.as_ref().unwrap_or(&self.key).sign(data).to_bytes());
        self.signed = Some(sig);
        Ok(sig)
    }
    fn nonce(&mut self) -> String {
        self.nonces += 1;
        format!("{:032x}", self.nonces)
    }
    fn random(&mut self) -> Result<[u8; 32], String> {
        self.nonces += 1;
        let mut r = self.node.as_ref().unwrap_or(&self.key).to_bytes();
        r[..8].copy_from_slice(&self.nonces.to_le_bytes());
        Ok(r)
    }
    fn knows(&self, key: &str) -> bool {
        key == self.me() || self.rules.values().any(|ks| ks.contains(key))
    }
    fn offer(&self, key: &str) -> Vec<String> {
        let mut out: BTreeSet<String> = self.rules.iter().filter(|(_, ks)| key == self.me() || ks.contains(key)).map(|(s, _)| s.clone()).collect();
        if key == self.me() && self.everything {
            out.extend(self.machines());
        }
        out.into_iter().collect()
    }
    fn take_up(&mut self, key: &str, scope: &str) -> bool {
        if key == self.me() && self.everything {
            self.rules.entry(scope.to_string()).or_default();
            return true;
        }
        false
    }
    fn ids(&self, scope: &str, prefix: &str) -> Vec<String> {
        self.machine_of.iter().filter(|(id, sm)| *sm == scope && id.starts_with(prefix)).map(|(id, _)| id.clone()).collect()
    }
    fn scopes_of(&self, text: &[u8]) -> Vec<String> {
        machine(text).into_iter().collect()
    }
    fn get(&mut self, ids: &[String]) -> Vec<(String, Vec<u8>)> {
        ids.iter().filter_map(|id| Some((id.clone(), self.events.get(id)?.clone()))).collect()
    }
    fn admit(&mut self, file: &[u8]) -> Result<String, String> {
        self.store(file)
    }
}

// ── a network ───────────────────────────────────────────────────────────────

struct Peer {
    app: Mem,
    sync: Sync,
}

#[derive(Default)]
struct Net {
    peers: Vec<Peer>,
    /// (peer, conn) -> (peer, conn) at the other end
    links: BTreeMap<(usize, String), (usize, String)>,
    queue: VecDeque<(usize, String, Vec<u8>)>,
    /// carry bytes one at a time
    split: bool,
    /// bytes carried, by the peer that sent them
    carried: BTreeMap<usize, usize>,
    closed: Vec<(usize, String, String)>,
    /// every byte carried, by the peer that sent it
    wire: BTreeMap<usize, Vec<u8>>,
    /// the apps' own frames, by who got them
    frames: Vec<(usize, ntwk_sync::Frame)>,
}

impl Net {
    fn add(&mut self, app: Mem) -> usize {
        self.peers.push(Peer { app, sync: Sync::new() });
        self.peers.len() - 1
    }

    /// A node with a key of its own, which its person vouches for
    fn add_node(&mut self, mut app: Mem, node: u8) -> usize {
        let node = SigningKey::from_bytes(&[node; 32]);
        let file = vouch(&app.key, &node);
        app.node = Some(node);
        let i = self.add(app);
        self.peers[i].sync.vouch(file).unwrap();
        i
    }

    fn take(&mut self, from: usize, out: Out) {
        self.frames.extend(out.frames.into_iter().map(|f| (from, f)));
        for (conn, bytes) in out.send {
            *self.carried.entry(from).or_default() += bytes.len();
            self.wire.entry(from).or_default().extend_from_slice(&bytes);
            if let Some((to, their)) = self.links.get(&(from, conn.clone())) {
                self.queue.push_back((*to, their.clone(), bytes));
            }
        }
        for (conn, why) in out.close {
            self.closed.push((from, conn.clone(), why));
            if let Some((to, their)) = self.links.remove(&(from, conn.clone())) {
                self.links.remove(&(to, their.clone()));
                self.peers[to].sync.closed(&their);
            }
        }
    }

    /// Peer a connects to peer b
    fn connect(&mut self, a: usize, b: usize) {
        self.connect_to(a, b, &[]);
    }

    /// Peer a connects to peer b, expecting one of these keys
    fn connect_to(&mut self, a: usize, b: usize, expect: &[String]) {
        let (ca, cb) = (format!("{a}->{b}"), format!("{a}<-{b}"));
        self.links.insert((a, ca.clone()), (b, cb.clone()));
        self.links.insert((b, cb.clone()), (a, ca.clone()));
        let p = &mut self.peers[a];
        let out = p.sync.open(&mut p.app, &ca, true, expect);
        self.take(a, out);
        let p = &mut self.peers[b];
        let out = p.sync.open(&mut p.app, &cb, false, &[]);
        self.take(b, out);
        self.run();
    }

    /// The node of a peer stored events: tell its protocol
    fn told(&mut self, i: usize) {
        let p = &mut self.peers[i];
        let fresh: Vec<(String, Vec<String>)> = p.app.fresh.drain(..).map(|id| {
            let sm = p.app.machine_of[&id].clone();
            (id, vec![sm])
        }).collect();
        if !fresh.is_empty() {
            let out = p.sync.stored(&mut p.app, &fresh);
            self.take(i, out);
        }
    }

    /// Carry bytes until nothing moves
    fn run(&mut self) {
        let mut steps = 0;
        loop {
            for i in 0..self.peers.len() {
                self.told(i);
            }
            let Some((to, conn, bytes)) = self.queue.pop_front() else { break };
            if !self.links.contains_key(&(to, conn.clone())) {
                continue;
            }
            for piece in bytes.chunks(if self.split { 1 } else { bytes.len() }) {
                let p = &mut self.peers[to];
                let out = p.sync.receive(&mut p.app, &conn, piece);
                self.take(to, out);
            }
            steps += 1;
            assert!(steps < 1_000_000, "the network never went quiet");
        }
    }

    /// Peer i's app changed its policy
    fn refresh(&mut self, i: usize) {
        let p = &mut self.peers[i];
        let out = p.sync.refresh(&mut p.app);
        self.take(i, out);
        self.run();
    }

    /// An event made at peer i's node
    fn post(&mut self, i: usize, ev: &(String, Vec<u8>)) {
        self.peers[i].app.store(&ev.1).unwrap();
        self.run();
    }

    fn quiet_bytes(&mut self) -> usize {
        std::mem::take(&mut self.carried).values().sum()
    }
}

// ── the tests ───────────────────────────────────────────────────────────────

/// Thousands of events, two thirds on each side: one connect, and both hold all of them
#[test]
fn reconcile_thousands_both_ways() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let all = chat(&k, "big", 4999);
    let (mut a, mut b) = (Mem::new(1, true), Mem::new(1, true));
    for (i, ev) in all.iter().enumerate() {
        if i < 3500 {
            a.store(&ev.1).unwrap();
        }
        if i == 0 || i >= 1500 {
            b.store(&ev.1).unwrap();
        }
    }
    a.fresh.clear();
    b.fresh.clear();
    let mut net = Net::default();
    let (a, b) = (net.add(a), net.add(b));
    net.connect(a, b);
    assert!(net.peers[a].app.holds(&all) && net.peers[b].app.holds(&all));
    assert_eq!(net.peers[a].app.events.len(), 5000);
    let bytes = net.quiet_bytes();
    let event_bytes: usize = all.iter().skip(1).map(|e| e.1.len()).sum::<usize>() * 2 / 3;
    println!("reconciled 3500 missing events: {bytes} bytes, events alone ~{event_bytes}");
}

/// Two peers in step: connecting again costs a handshake and one range, not the events
#[test]
fn in_step_costs_almost_nothing() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let all = chat(&k, "big", 2000);
    let mut net = Net::default();
    let (mut a, mut b) = (Mem::new(1, true), Mem::new(1, true));
    for ev in &all {
        a.store(&ev.1).unwrap();
        b.store(&ev.1).unwrap();
    }
    a.fresh.clear();
    b.fresh.clear();
    let (a, b) = (net.add(a), net.add(b));
    net.connect(a, b);
    let bytes = net.quiet_bytes();
    assert!(bytes < 1000, "{bytes} bytes for two peers in step");
}

/// Push: an event stored at one node reaches every connected peer, through one in between, and
/// isn't sent back to the peer it came from
#[test]
fn push_crosses_and_doesnt_echo() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let c = chat(&k, "line", 0);
    let mut net = Net::default();
    let (a, b, d) = (net.add(Mem::new(1, true)), net.add(Mem::new(1, true)), net.add(Mem::new(1, true)));
    net.post(a, &c[0]);
    net.connect(a, b);
    net.connect(d, b);
    assert!(net.peers[d].app.holds(&c));
    net.quiet_bytes();

    let ev = event(&k, Some(&c[0].0), "pushed");
    net.post(a, &ev);
    assert!(net.peers[b].app.holds(&[ev.clone()]) && net.peers[d].app.holds(&[ev.clone()]));
    // a sent it to b, b to d: nothing back to a
    assert_eq!(net.carried.get(&d).copied().unwrap_or(0), 0, "d sent nothing");
    let from_b = net.carried[&b];
    assert!(from_b < ev.1.len() + 32, "b sent it once (to d), {from_b} bytes");
}

/// Everything between my own nodes: a machine only one of them has is taken up by the other
#[test]
fn my_nodes_take_up_each_others_machines() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (x, y) = (chat(&k, "x", 5), chat(&k, "y", 5));
    let mut net = Net::default();
    let (a, b) = (net.add(Mem::new(1, true)), net.add(Mem::new(1, true)));
    for ev in &x {
        net.post(a, ev);
    }
    for ev in &y {
        net.post(b, ev);
    }
    net.connect(a, b);
    assert!(net.peers[a].app.holds(&y) && net.peers[b].app.holds(&x));
    // and a machine made later is taken up live
    let z = chat(&k, "z", 2);
    for ev in &z {
        net.post(b, ev);
    }
    assert!(net.peers[a].app.holds(&z));
}

/// Someone else's node gets only the machine both sides named for each other's key: not before,
/// not another machine, not later events of another machine
#[test]
fn another_key_gets_only_what_was_shared() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (shared, private) = (chat(&k, "shared", 40), chat(&k, "private", 40));
    let mut net = Net::default();
    let (a, o) = (net.add(Mem::new(1, true)), net.add(Mem::new(2, true)));
    for ev in shared.iter().chain(private.iter()) {
        net.post(a, ev);
    }
    net.connect(o, a);
    assert!(net.peers[o].app.events.is_empty());
    assert!(!net.links.contains_key(&(o, format!("{o}->{a}"))), "a key no rule names is dropped");

    let (ka, ko) = (net.peers[a].app.me(), net.peers[o].app.me());
    net.peers[a].app.rules.entry(shared[0].0.clone()).or_default().insert(ko);
    net.peers[o].app.rules.entry(shared[0].0.clone()).or_default().insert(ka);
    net.connect(o, a);
    assert!(net.peers[o].app.holds(&shared));
    assert_eq!(net.peers[o].app.events.len(), shared.len());

    net.post(a, &event(&k, Some(&private[0].0), "still private"));
    let live = event(&k, Some(&shared[0].0), "live");
    net.post(a, &live);
    assert!(net.peers[o].app.holds(&[live]));
    assert_eq!(net.peers[o].app.events.len(), shared.len() + 1);
}

/// A scope named later, on a connection already open, starts syncing then
#[test]
fn a_scope_named_later_syncs_on_the_open_connection() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let x = chat(&k, "x", 10);
    let mut net = Net::default();
    let (a, b) = (net.add(Mem::new(1, false)), net.add(Mem::new(1, false)));
    for ev in &x {
        net.post(a, ev);
    }
    net.connect(a, b);
    assert!(net.peers[b].app.events.is_empty(), "nothing named, nothing synced");
    net.peers[a].app.rules.entry(x[0].0.clone()).or_default();
    net.refresh(a);
    assert!(net.peers[b].app.events.is_empty(), "named on one side only");
    net.peers[b].app.rules.entry(x[0].0.clone()).or_default();
    net.refresh(b);
    assert!(net.peers[b].app.holds(&x));
}

/// A peer that claims a key it can't sign for is dropped
#[test]
fn a_claimed_key_must_sign() {
    let mut net = Net::default();
    let mut liar = Mem::new(2, true);
    liar.claims = Some(hex(SigningKey::from_bytes(&[1; 32]).verifying_key().as_bytes()));
    let k = SigningKey::from_bytes(&[9; 32]);
    let x = chat(&k, "x", 3);
    let a = net.add(Mem::new(1, true));
    for ev in &x {
        net.post(a, ev);
    }
    // the liar would sync x with a, so it's a that has to catch it
    liar.rules.entry(x[0].0.clone()).or_default().insert(net.peers[a].app.me());
    let l = net.add(liar);
    net.connect(l, a);
    assert!(net.peers[l].app.events.is_empty());
    assert!(net.closed.iter().any(|(p, _, why)| *p == a && why.contains("doesn't verify")), "{:?}", net.closed);
}

/// An event of a machine not synced on a connection is dropped, not admitted
#[test]
fn an_event_outside_the_scopes_is_dropped() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (x, y) = (chat(&k, "x", 1), chat(&k, "y", 1));
    let mut net = Net::default();
    let (a, b) = (net.add(Mem::new(1, false)), net.add(Mem::new(1, false)));
    net.peers[a].app.rules.entry(x[0].0.clone()).or_default();
    net.peers[b].app.rules.entry(x[0].0.clone()).or_default();
    net.connect(a, b);
    // a's side sends b an event of y, which they don't sync
    let mut frame = format!("{}\nevent ", 6 + y[1].1.len()).into_bytes();
    frame.extend_from_slice(&y[1].1);
    let conn = format!("{a}<-{b}");
    let p = &mut net.peers[b];
    let out = p.sync.receive(&mut p.app, &conn, &frame);
    assert!(out.close.is_empty());
    assert!(net.peers[b].app.events.is_empty());
}

/// Two nodes of one person, each with its own key: each proves its own, and the vouch says whose it
/// is, so they sync as one person's nodes do
#[test]
fn a_persons_nodes_know_each_other_by_their_vouches() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (x, y) = (chat(&k, "x", 5), chat(&k, "y", 5));
    let mut net = Net::default();
    let (a, b) = (net.add_node(Mem::new(1, true), 11), net.add_node(Mem::new(1, true), 12));
    x.iter().for_each(|ev| net.post(a, ev));
    y.iter().for_each(|ev| net.post(b, ev));
    net.connect(a, b);
    assert!(net.closed.is_empty(), "{:?}", net.closed);
    assert!(net.peers[a].app.holds(&y) && net.peers[b].app.holds(&x));
    // the app is told whose the peer is
    let me = net.peers[a].app.me();
    assert_eq!(net.peers[a].sync.peers()[0].key, Some(me));
}

/// Someone else's node: a rule that names the person covers any node of theirs, and only what it
/// names. One whose key nobody vouches for is just that key
#[test]
fn a_rule_names_a_person_not_their_node() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (x, y) = (chat(&k, "x", 5), chat(&k, "y", 5));
    let mut net = Net::default();
    let (a, tova) = (net.add_node(Mem::new(1, true), 11), net.add_node(Mem::new(2, true), 12));
    x.iter().chain(&y).for_each(|ev| net.post(a, ev));
    let (me, her) = (net.peers[a].app.me(), net.peers[tova].app.me());
    let mine = me.clone();
    net.peers[a].app.rules.entry(x[0].0.clone()).or_default().insert(her);
    net.peers[tova].app.rules.entry(x[0].0.clone()).or_default().insert(me);
    net.connect(tova, a);
    assert!(net.peers[tova].app.holds(&x));
    assert_eq!(net.peers[tova].app.events.len(), x.len(), "nothing of y");

    // her node's key with no vouch
    let mut stray = Mem::new(2, true);
    stray.node = Some(SigningKey::from_bytes(&[12; 32]));
    // it would sync with me, so it's a that has to catch it
    stray.rules.entry(x[0].0.clone()).or_default().insert(mine);
    let stray = net.add(stray);
    net.connect(stray, a);
    assert!(net.peers[stray].app.events.is_empty());
    assert!(net.closed.iter().any(|(p, _, why)| *p == a && why.contains("doesn't sync with")), "{:?}", net.closed);
}

/// What a peer sends by hand on a connection it opened, and why the other side hung up, if it did
fn says(net: &mut Net, to: usize, payloads: &[Vec<u8>]) -> Option<String> {
    let conn = format!("hand{}", net.closed.len());
    let p = &mut net.peers[to];
    p.sync.open(&mut p.app, &conn, false, &[]);
    for payload in payloads {
        let mut frame = format!("{}\n", payload.len()).into_bytes();
        frame.extend_from_slice(payload);
        let out = p.sync.receive(&mut p.app, &conn, &frame);
        if let Some((_, why)) = out.close.into_iter().next() {
            return Some(why);
        }
    }
    None
}

fn hello(key: &SigningKey, vouch: &[u8]) -> Vec<u8> {
    let mut h = format!("hello {} aa\n", public(key)).into_bytes();
    h.extend_from_slice(vouch);
    h
}

/// A vouch is public, so having one isn't enough: it counts only for the key it names, which the
/// peer must still prove, and only if the person signed it
#[test]
fn a_vouch_cant_be_borrowed_or_made_up() {
    let [me, node, thief] = [1, 11, 66].map(|n| SigningKey::from_bytes(&[n; 32]));
    let mut net = Net::default();
    let a = net.add_node(Mem::new(1, true), 10);
    let mine = vouch(&me, &node);

    // my node's vouch, beside the thief's key
    assert!(says(&mut net, a, &[hello(&thief, &mine)]).unwrap().contains("for another key"));
    // my node's key and its vouch, without the key to sign with
    let nonce = |net: &Net| format!("{:032x}", net.peers[a].app.nonces + 1);
    let auth = |k: &SigningKey, nonce: String| format!("auth {}", hex(&k.sign(format!("ntwk-sync 1 {nonce}").as_bytes()).to_bytes())).into_bytes();
    let forged = auth(&thief, nonce(&net));
    assert!(says(&mut net, a, &[hello(&node, &mine), forged]).unwrap().contains("doesn't verify"));
    // a vouch in my name that the thief signed
    let mut made_up = vouch(&me, &thief);
    let id = ntwk_event::id_of(&made_up[64..]);
    made_up[..64].copy_from_slice(&thief.sign(ntwk_event::to_sign(&id).as_bytes()).to_bytes());
    assert!(says(&mut net, a, &[hello(&thief, &made_up)]).unwrap().contains("didn't sign"));
    // the real thing, by hand: these frames do work
    let real = auth(&node, nonce(&net));
    assert_eq!(says(&mut net, a, &[hello(&node, &mine), real]), None);
}

/// A peer that proved its own key can't then claim to be someone else
#[test]
fn a_peer_says_who_it_is_once() {
    let [me, node, tova] = [1, 11, 2].map(|n| SigningKey::from_bytes(&[n; 32]));
    let mut net = Net::default();
    let a = net.add_node(Mem::new(1, true), 10);
    net.peers[a].app.rules.entry("shared".to_string()).or_default().insert(public(&tova));
    let nonce = format!("{:032x}", net.peers[a].app.nonces + 1);
    let auth = format!("auth {}", hex(&tova.sign(format!("ntwk-sync 1 {nonce}").as_bytes()).to_bytes())).into_bytes();
    let plain = format!("hello {} aa", public(&tova)).into_bytes();
    let why = says(&mut net, a, &[plain, auth, hello(&node, &vouch(&me, &node))]);
    assert!(why.as_deref().unwrap_or("").contains("a second one"), "{why:?}");
}

/// The frames in these bytes, whole
fn frames(bytes: &[u8]) -> Vec<Vec<u8>> {
    let (mut rest, mut out) = (bytes, Vec::new());
    while !rest.is_empty() {
        let nl = rest.iter().position(|&b| b == b'\n').unwrap();
        let end = nl + 1 + std::str::from_utf8(&rest[..nl]).unwrap().parse::<usize>().unwrap();
        out.push(rest[nl + 1..end].to_vec());
        rest = &rest[end..];
    }
    out
}

/// Bytes sent in an [`Out`]
fn sent(out: &Out) -> Vec<u8> {
    out.send.iter().flat_map(|(_, b)| b.clone()).collect()
}

/// Two peers, by hand: b connects to a, and everything a sends is kept until b reads it. Answers what
/// a sent once b has asked for all it has and stopped reading, and both
fn asked_for_everything(events: &[(String, Vec<u8>)], older: bool) -> (Peer, Peer, Vec<u8>) {
    let peer = || Peer { app: Mem::new(1, true), sync: Sync::new() };
    let (mut a, mut b) = (peer(), peer());
    events.iter().for_each(|ev| drop(a.app.store(&ev.1).unwrap()));
    // an older peer says nothing of what it takes
    let says = |out: Out| -> Vec<u8> {
        let all = frames(&sent(&out));
        let kept = all.into_iter().filter(|f| !older || !f.starts_with(b"want +"));
        kept.flat_map(|f| [format!("{}\n", f.len()).into_bytes(), f].concat()).collect()
    };
    let mut to_b = sent(&a.sync.open(&mut a.app, "b", false, &[]));
    let mut to_a = says(b.sync.open(&mut b.app, "a", true, &[]));
    loop {
        let asks = frames(&to_a).iter().any(|f| f.starts_with(b"want ") && !f.starts_with(b"want +"));
        to_b.extend(sent(&a.sync.receive(&mut a.app, "b", &to_a)));
        if asks {
            return (a, b, to_b);
        }
        to_a = says(b.sync.receive(&mut b.app, "a", &std::mem::take(&mut to_b)));
    }
}

/// However much a peer asked for, it's sent no more than it said it takes until it has read that. Then
/// it gets it all, a little at a time, with an event larger than that too
#[test]
fn a_peer_is_sent_only_what_it_takes() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let mut all = chat(&k, "x", 20);
    all.push(event(&k, Some(&all[0].0), &"big".repeat(300_000)));
    for i in 0..9 {
        all.push(event(&k, Some(&all[0].0), &format!("{i} {}", "x".repeat(60_000))));
    }
    // what a socket has to hold: the window, one piece over, and frames' lengths
    let most = ntwk_sync::WINDOW + (20 << 10);
    let (mut a, mut b, mut to_b) = asked_for_everything(&all, false);
    assert!(to_b.len() > ntwk_sync::WINDOW / 2 && to_b.len() < most, "{} bytes", to_b.len());
    // and nothing more, whatever comes
    let late = event(&k, Some(&all[0].0), "late");
    a.app.store(&late.1).unwrap();
    assert!(sent(&a.sync.stored(&mut a.app, &[(late.0.clone(), vec![all[0].0.clone()])])).is_empty());
    all.push(late);

    while !to_b.is_empty() {
        assert!(to_b.len() < most, "{} bytes at once", to_b.len());
        let out = b.sync.receive(&mut b.app, "a", &to_b);
        assert!(out.close.is_empty(), "{:?}", out.close);
        let out = a.sync.receive(&mut a.app, "b", &sent(&out));
        assert!(out.close.is_empty(), "{:?}", out.close);
        to_b = sent(&out);
    }
    assert!(b.app.holds(&all));
}

/// A peer from before peers said what they take is sent everything at once, as it was
#[test]
fn an_older_peer_is_sent_everything_at_once() {
    let k = SigningKey::from_bytes(&[9; 32]);
    let g = event(&k, None, "kind chat\nname old\n");
    let all: Vec<_> = std::iter::once(g.clone()).chain((0..5).map(|i| event(&k, Some(&g.0), &format!("{i} {}", "x".repeat(60_000))))).collect();
    let (_, mut b, to_b) = asked_for_everything(&all, true);
    assert!(to_b.len() > 300_000 && !frames(&to_b).iter().any(|f| f.starts_with(b"part ")));
    b.sync.receive(&mut b.app, "a", &to_b);
    assert!(b.app.holds(&all));
}

/// Only an event goes in pieces: a peer can't hide another frame in them, or go on forever
#[test]
fn only_an_event_goes_in_pieces() {
    let k = SigningKey::from_bytes(&[1; 32]);
    let mut net = Net::default();
    let a = net.add(Mem::new(1, true));
    let mut says_then = |payloads: &[Vec<u8>]| {
        let nonce = format!("{:032x}", net.peers[a].app.nonces + 1);
        let auth = format!("auth {}", hex(&k.sign(format!("ntwk-sync 1 {nonce}").as_bytes()).to_bytes())).into_bytes();
        let start = [format!("hello {} aa", public(&k)).into_bytes(), auth];
        says(&mut net, a, &[&start[..], payloads].concat())
    };
    assert!(says_then(&[b"end end end want x".to_vec()]).unwrap().contains("isn't an event"));
    let piece = [b"part ".to_vec(), vec![b'x'; 1 << 20]].concat();
    assert!(says_then(&[piece.clone(), piece.clone(), piece]).unwrap().contains("too big"));
}

// ── encrypted ───────────────────────────────────────────────────────────────

fn has(bytes: &[u8], what: &str) -> bool {
    bytes.windows(what.len()).any(|w| w == what.as_bytes())
}

fn why(net: &Net, who: usize) -> String {
    net.closed.iter().filter(|(p, _, _)| *p == who).map(|(_, _, w)| w.as_str()).collect::<Vec<_>>().join("; ")
}

/// Two nodes of one person, each with its own key, a holding x and b holding y
fn two_nodes() -> (Net, usize, usize, Vec<(String, Vec<u8>)>, Vec<(String, Vec<u8>)>) {
    let k = SigningKey::from_bytes(&[9; 32]);
    let (x, y) = (chat(&k, "x", 40), chat(&k, "y", 40));
    let mut net = Net::default();
    let (a, b) = (net.add_node(Mem::new(1, true), 11), net.add_node(Mem::new(1, true), 12));
    x.iter().for_each(|ev| net.post(a, ev));
    y.iter().for_each(|ev| net.post(b, ev));
    (net, a, b, x, y)
}

fn allow(net: &mut Net, who: usize, keys: &[String]) {
    let out = net.peers[who].sync.allow(keys.iter().cloned());
    net.take(who, out);
    net.run();
}

/// A connection told what key to expect is encrypted: both sync as ever, and nothing said can be read on the way
#[test]
fn encrypted_peers_sync_and_nothing_can_be_read() {
    let (mut net, a, b, x, y) = two_nodes();
    let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
    allow(&mut net, b, &[ka.clone()]);
    net.connect_to(a, b, &[kb.clone()]);
    assert!(net.closed.is_empty(), "{:?}", net.closed);
    assert!(net.peers[a].app.holds(&y) && net.peers[b].app.holds(&x));
    // pushes, and an event that goes in pieces
    let k = SigningKey::from_bytes(&[9; 32]);
    let late = [event(&k, Some(&x[0].0), "late"), event(&k, Some(&x[0].0), &"big".repeat(300_000))];
    late.iter().for_each(|ev| net.post(b, ev));
    assert!(net.peers[a].app.holds(&late));
    assert!(net.peers[a].sync.peers()[0].encrypted && net.peers[b].sync.peers()[0].encrypted);
    assert_eq!(net.peers[a].sync.peers()[0].key, Some(net.peers[b].app.me()), "whose it is, as ever");
    for wire in net.wire.values() {
        for what in ["hello", "auth", "subscribe", "evt 1", "bigbig", &ka, &kb, &x[0].0] {
            assert!(!has(wire, what), "{what} can be read");
        }
    }
    // told nothing, they speak plain, and the same can be
    let (mut net, a, b, x, _) = two_nodes();
    net.connect(a, b);
    assert!(net.peers[b].app.holds(&x) && has(&net.wire[&a], "evt 1") && !net.peers[a].sync.peers()[0].encrypted);
}

/// However the bytes are cut on their way, they say the same
#[test]
fn encrypted_bytes_can_come_one_at_a_time() {
    for encrypt in [true, false] {
        let (mut net, a, b, x, y) = two_nodes();
        let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
        allow(&mut net, b, &[ka]);
        net.split = true;
        net.connect_to(a, b, if encrypt { std::slice::from_ref(&kb) } else { &[] });
        assert!(net.closed.is_empty(), "{:?}", net.closed);
        assert!(net.peers[a].app.holds(&y) && net.peers[b].app.holds(&x));
    }
}

/// A node that isn't the one expected isn't told who called, nor anything else
#[test]
fn another_node_than_expected_learns_nothing() {
    let (mut net, a, b, ..) = two_nodes();
    let ka = net.peers[a].app.key();
    allow(&mut net, b, &[ka]);
    let other = public(&SigningKey::from_bytes(&[13; 32]));
    net.connect_to(a, b, &[other.clone()]);
    let said = why(&net, a);
    assert!(said.contains(&net.peers[b].app.key()) && said.contains(&other), "{said}");
    assert_eq!(net.wire[&a].len(), 12 + 2 + 32, "the handshake's first message, and that's all");
    // one of several is enough
    let kb = net.peers[b].app.key();
    net.connect_to(a, b, &[other, kb]);
    assert!(net.peers[a].sync.peers()[0].key.is_some());
}

/// A node that isn't listed is refused, though my person vouches for it. Listed, it's let in; taken out again,
/// what's open closes
#[test]
fn only_listed_nodes_may_connect() {
    let (mut net, a, b, x, _) = two_nodes();
    let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
    net.connect_to(a, b, &[kb.clone()]);
    assert!(why(&net, b).contains(&format!("ed25519:{ka} isn't listed here")), "{}", why(&net, b));
    assert!(!net.peers[b].app.holds(&x));

    allow(&mut net, b, &[ka.clone()]);
    net.connect_to(a, b, &[kb.clone()]);
    assert!(net.peers[b].app.holds(&x));
    net.closed.clear();
    allow(&mut net, b, &[ka, kb.clone()]);
    assert!(net.closed.is_empty(), "another one listed closes nothing");
    allow(&mut net, b, &[kb]);
    assert!(why(&net, b).contains("isn't listed any more"), "{}", why(&net, b));
    assert!(net.peers[a].sync.peers().is_empty() && net.peers[b].sync.peers().is_empty());
}

/// Listed isn't all: the app still says who it syncs with
#[test]
fn a_listed_node_is_still_up_to_the_app() {
    let mut net = Net::default();
    let (a, tova) = (net.add_node(Mem::new(1, true), 11), net.add_node(Mem::new(2, true), 12));
    let (ka, kt) = (net.peers[a].app.key(), net.peers[tova].app.key());
    allow(&mut net, a, &[kt]);
    let me = net.peers[a].app.me();
    net.peers[tova].app.rules.entry("shared".to_string()).or_default().insert(me);
    net.connect_to(tova, a, &[ka]);
    assert!(why(&net, a).contains("doesn't sync with"), "{}", why(&net, a));
}

/// A signature a node made for one connection is no good on another: someone in between can't pass it on. Nor can
/// a side that hasn't the key make one
#[test]
fn a_signature_is_good_for_one_connection() {
    let (mut net, a, b, ..) = two_nodes();
    let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
    let m = net.add(Mem::new(66, true));
    // it takes them for who they are, to get as far as it can
    let me = net.peers[a].app.me();
    net.peers[m].app.rules.entry("x".to_string()).or_default().insert(me);
    let km = net.peers[m].app.key();
    for who in [a, b, m] {
        allow(&mut net, who, &[ka.clone(), kb.clone(), km.clone()]);
    }
    // b signs to m, which says it's b to a
    net.connect_to(m, b, &[kb.clone()]);
    net.peers[m].app.claims = Some(kb.clone());
    net.peers[m].app.borrowed = Some(net.peers[b].app.signed.unwrap());
    net.connect_to(a, m, &[kb.clone()]);
    assert!(why(&net, a).contains("doesn't verify"), "{}", why(&net, a));
    // and its own signature, for b's key
    net.closed.clear();
    net.peers[m].app.borrowed = None;
    net.connect_to(a, m, &[kb]);
    assert!(why(&net, a).contains("doesn't verify"), "{}", why(&net, a));
    // the other way round: m connects, as a
    net.closed.clear();
    net.peers[m].app.claims = Some(ka);
    let kb = net.peers[b].app.key();
    net.connect_to(m, b, &[kb]);
    assert!(why(&net, b).contains("doesn't verify"), "{}", why(&net, b));
}

/// Told a key, it never speaks plain, whatever the other side does: nobody in between can talk it down
#[test]
fn a_key_is_never_answered_in_plain() {
    let mut app = Mem::new(1, true);
    let node = SigningKey::from_bytes(&[12; 32]);
    let mut sync = Sync::new();
    let out = sync.open(&mut app, "c", true, &[public(&node)]);
    assert!(out.send[0].1.starts_with(b"ntwk-sync 2\n"));
    let plain = [hello(&node, b""), format!("auth {}", "0".repeat(128)).into_bytes()];
    let bytes: Vec<u8> = plain.iter().flat_map(|f| [format!("{}\n", f.len()).into_bytes(), f.clone()].concat()).collect();
    let out = sync.receive(&mut app, "c", &bytes);
    assert!(out.send.is_empty() && out.close[0].1.contains("plain"), "{out:?}");
}

/// A byte changed on the way, or a message left out, ends the connection
#[test]
fn a_changed_message_ends_it() {
    for cut in [false, true] {
        let (mut net, a, b, ..) = two_nodes();
        let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
        allow(&mut net, b, &[ka]);
        net.connect_to(a, b, &[kb]);
        let conn = net.peers[b].sync.peers()[0].conn.clone();
        let theirs = net.peers[a].sync.peers()[0].conn.clone();
        let mut bytes = net.peers[a].sync.seal(&theirs, b"3\nask").unwrap();
        if cut {
            bytes = net.peers[a].sync.seal(&theirs, b"3\nask").unwrap();
        } else {
            *bytes.last_mut().unwrap() ^= 1;
        }
        let p = &mut net.peers[b];
        let out = p.sync.receive(&mut p.app, &conn, &bytes);
        assert!(out.frames.is_empty() && out.close[0].1.contains("doesn't decrypt"), "{out:?}");
    }
}

/// Frames that aren't the protocol's are the app's, encrypted or not, and say whether the peer had proved its
/// key. Encrypted, one that hasn't can say nothing
#[test]
fn an_apps_own_frames_are_handed_on() {
    for encrypt in [true, false] {
        let (mut net, a, b, ..) = two_nodes();
        let (ka, kb) = (net.peers[a].app.key(), net.peers[b].app.key());
        allow(&mut net, b, &[ka]);
        net.connect_to(a, b, if encrypt { std::slice::from_ref(&kb) } else { &[] });
        let conn = net.peers[a].sync.peers()[0].conn.clone();
        // more than one of Noise's messages
        let big = [b"bytes ".to_vec(), vec![b'x'; 200_000]].concat();
        for f in [&b"ask abc 1"[..], &big] {
            let bytes = net.peers[a].sync.seal(&conn, &[format!("{}\n", f.len()).as_bytes(), f].concat()).unwrap();
            net.take(a, Out { send: vec![(conn.clone(), bytes)], ..Out::default() });
        }
        net.run();
        assert!(net.closed.is_empty(), "{:?}", net.closed);
        let got: Vec<_> = net.frames.iter().map(|(who, f)| (*who, f.proved, f.data.clone())).collect();
        assert_eq!(got, [(b, true, b"ask abc 1".to_vec()), (b, true, big)]);
    }
    // plain, before the handshake: the app is told so
    let mut app = Mem::new(1, true);
    let mut sync = Sync::new();
    sync.open(&mut app, "c", false, &[]);
    assert!(sync.seal("c", b"3\nask").is_err());
    let out = sync.receive(&mut app, "c", b"5\nput x");
    assert!(out.close.is_empty() && !out.frames[0].proved);
}

/// On an encrypted connection, one that hasn't proved its key can neither be told nor say anything
#[test]
fn nothing_is_said_before_the_keys_are_proved() {
    let (mut a, mut b) = (Mem::new(1, true), Mem::new(1, true));
    let (mut sa, mut sb) = (Sync::new(), Sync::new());
    let hi = sa.open(&mut a, "b", true, &[b.key()]);
    sb.open(&mut b, "a", false, &[]);
    assert!(sa.seal("b", b"3\nask").is_err());
    let out = sb.receive(&mut b, "a", &hi.send[0].1);
    assert!(!out.send.is_empty() && sb.seal("a", b"3\nask").is_err());
    assert!(sb.peers()[0].key.is_none());
    assert!(sb.receive(&mut b, "a", b"rubbish, not a message of a hundred bytes or so").close.is_empty(), "it waits for the rest");
}
