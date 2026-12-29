//! ntwk's sync protocol, as a library an app drives.
//!
//! Syncing is a role an app plays: the app knows what its state machines mean (which belong
//! together, who may have them, what to fetch now and what later), so it decides what to sync and
//! with whom, and this library does the rest, the same for every app, so any two nodes can sync a
//! machine their apps both allow.
//!
//! It does no I/O. The app owns the connections (a listener, an actor per connection, anything):
//! it hands [`Sync`] the bytes that arrive and sends the bytes it gets back. What the library needs
//! of the app is the [`App`] trait: its key, a signature, the ids in a scope, the events, admitting
//! one, and its policy.
//!
//! A **scope** is a set of events the app names: one state machine, or a project and every ticket
//! in it, or whatever it likes. Two peers reconcile a scope as one set, so a scope of a thousand
//! machines costs one exchange when it's in step.
//!
//! An **id** here is the 64 hex of an event's id, without its `sha256:`, and a **key** bare hex too:
//! the protocol splits ids by prefix and sums them. The app takes the name off and puts it back.
//!
//! Two peers sync a scope only if they call it the same, whatever apps they are. So a scope that's one
//! ntwk, or is named by one (a project's), is that ntwk's id as ids are here: its 64 hex, without the
//! `sha256:`. The library doesn't check: any other scope can have any name its apps agree on.
//!
//! With each peer:
//!
//! 1. **hello**: each side says its key and a fresh nonce, then signs the other's nonce, so each
//!    knows the other holds the key it claims. A node's hello can carry its person's vouch for that
//!    key (docs/NODE-KEYS.md): then the peer is the person's, and theirs is the key the app's policy
//!    is asked about. Without one, it's the key itself. A key the app doesn't [know](App::knows) is
//!    dropped.
//! 2. **subscribe**: each side names the scopes it [offers](App::offer) the other's key. A scope
//!    both named is active on the connection; nothing outside the active scopes is offered,
//!    fetched or accepted on it.
//! 3. **reconcile**, per active scope, started by the side that connected: the sum (mod 2^256) and
//!    count of the scope's ids under a hex prefix. Equal, and that range is done; different, and it
//!    splits by the next hex digit (16 ways), or, once a part holds 32 ids or fewer, sends the ids.
//!    Each side answers a list with the events the other lacks, and asks for the ones it lacks.
//! 4. **push**: the app tells it of each event its node stores ([`Sync::stored`]), and it goes at
//!    once to every peer one of its scopes is active with (not back to the one it came from).
//!
//! Both sides must agree on what belongs in a scope: an event one keeps and the other refuses is
//! offered again at every reconcile. A peer can't forge an event, only withhold one: the defence is
//! a second peer.
//!
//! Frames: `<len>\n<payload>`, the payload a word and its arguments:
//!
//! ```text
//! hello <key> <nonce>                then, if it has one, LF and its vouch: 64-byte signature, text
//! auth <signature hex>               over "ntwk-sync 1 <the other side's nonce>"
//! subscribe <scope>...
//! range <scope> <prefix|-> <sum> <count>
//! have <scope> <prefix|-> <id>...
//! want <id>...
//! event <64-byte signature><text>
//! ```
//!
//! Not yet: unsubscribing a live connection; encryption; binding the handshake to the connection
//! (a peer that relays both sides' hellos could pass as either).

#![no_std]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use ed25519_dalek::{Signature, VerifyingKey};
use ntwk_event::{hex_of_key, to_sign, vouched};

/// A range with this many ids or fewer is answered with the ids themselves
pub const LIST_AT: usize = 32;
/// The largest frame read: an event's text is at most 1 MiB
pub const MAX_FRAME: usize = 2 << 20;
/// The most scopes one subscribe names, and the most ids one want asks for
const MAX_NAMES: usize = 4096;

/// What the library needs of the app that drives it
pub trait App {
    /// The key this side proves itself with (64 hex)
    fn key(&self) -> String;
    /// An ed25519 signature by that key
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String>;
    /// A fresh random nonce, as hex
    fn nonce(&mut self) -> String;

    /// May a peer holding this key connect at all?
    fn knows(&self, key: &str) -> bool;
    /// The scopes this side syncs with a peer holding this key
    fn offer(&self, key: &str) -> Vec<String>;
    /// A peer subscribed to a scope this side doesn't offer it: take the scope up? (Say yes, and
    /// [`App::offer`] must now include it.) Between my own nodes syncing everything, yes.
    fn take_up(&mut self, _key: &str, _scope: &str) -> bool {
        false
    }

    /// The ids in a scope under a hex prefix ("" for all), sorted
    fn ids(&self, scope: &str, prefix: &str) -> Vec<String>;
    /// For each prefix, the sum mod 2^256 of the scope's ids under it, as 64 hex, and how many. One
    /// call for many, as the protocol asks for 16 at once: an app with a cache overrides it
    fn fingerprints(&self, scope: &str, prefixes: &[String]) -> Vec<(String, usize)> {
        prefixes.iter().map(|p| fingerprint(&self.ids(scope, p))).collect()
    }
    /// Of these ids, the ones in any of these scopes
    fn in_scopes(&self, scopes: &[String], ids: &[String]) -> Vec<String> {
        let held: BTreeSet<String> = scopes.iter().flat_map(|s| self.ids(s, "")).collect();
        ids.iter().filter(|i| held.contains(*i)).cloned().collect()
    }
    /// The scopes an event belongs to, by its text: what may be accepted from a peer
    fn scopes_of(&self, text: &[u8]) -> Vec<String>;

    /// The event files (64-byte signature, then text) of the ids it holds
    fn get(&mut self, ids: &[String]) -> Vec<(String, Vec<u8>)>;
    /// Admit an event file into the node; answers its id
    fn admit(&mut self, file: &[u8]) -> Result<String, String>;
}

/// The sum mod 2^256 of ids, as 64 hex, and how many
pub fn fingerprint(ids: &[String]) -> (String, usize) {
    let mut sum = [0u64; 4];
    for id in ids {
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = id.get(limb * 16..limb * 16 + 16).and_then(|p| u64::from_str_radix(p, 16).ok()).unwrap_or(0);
            let t = sum[limb] as u128 + part as u128 + carry;
            sum[limb] = t as u64;
            carry = t >> 64;
        }
    }
    (sum.iter().map(|l| format!("{:016x}", l)).collect(), ids.len())
}

/// What to do after a call: bytes to send on connections, and connections to close
#[derive(Default, Debug)]
pub struct Out {
    pub send: Vec<(String, Vec<u8>)>,
    /// with why
    pub close: Vec<(String, String)>,
}

impl Out {
    fn frame(&mut self, conn: &str, payload: &[u8]) {
        let mut f = format!("{}\n", payload.len()).into_bytes();
        f.extend_from_slice(payload);
        match self.send.iter_mut().find(|(c, _)| c == conn) {
            Some((_, buf)) => buf.extend_from_slice(&f),
            None => self.send.push((conn.to_string(), f)),
        }
    }

    fn events(&mut self, conn: &str, files: &[(String, Vec<u8>)]) {
        for (_, file) in files {
            let mut p = b"event ".to_vec();
            p.extend_from_slice(file);
            self.frame(conn, &p);
        }
    }

    fn merge(&mut self, other: Out) {
        for (c, b) in other.send {
            match self.send.iter_mut().find(|(x, _)| *x == c) {
                Some((_, buf)) => buf.extend_from_slice(&b),
                None => self.send.push((c, b)),
            }
        }
        self.close.extend(other.close);
    }
}

struct Conn {
    buf: Vec<u8>,
    nonce: String,
    /// the key it claimed, which it proves by signing the nonce
    key: Option<String>,
    /// whose it is: the person who vouches for that key, or the key itself. What the app's policy
    /// is asked about
    whose: Option<String>,
    verified: bool,
    initiator: bool,
    ours: BTreeSet<String>,
    theirs: BTreeSet<String>,
    started: BTreeSet<String>,
}

impl Conn {
    fn active(&self) -> impl Iterator<Item = &String> {
        self.ours.iter().filter(|s| self.theirs.contains(*s))
    }

    fn is_active(&self, scope: &str) -> bool {
        self.ours.contains(scope) && self.theirs.contains(scope)
    }
}

/// One connection, as [`Sync::peers`] reports it
#[derive(Debug, Clone)]
pub struct PeerState {
    pub conn: String,
    /// whose it is, once it proved its key: the person who vouches for it, or the key itself
    pub key: Option<String>,
    pub initiator: bool,
    /// the scopes active on it
    pub scopes: Vec<String>,
}

/// The protocol's state: every connection an app has open to a peer
#[derive(Default)]
pub struct Sync {
    conns: BTreeMap<String, Conn>,
    /// events a peer sent, by the connection they came on: not pushed back to it
    came_from: BTreeMap<String, String>,
    /// this side's vouch, an event file: every hello carries it
    vouch: Option<Vec<u8>>,
}

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_id(s: &str) -> bool {
    s.len() == 64 && is_hex(s)
}

/// A scope's name: 1 to 128 printable bytes, no spaces
fn is_scope(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_graphic())
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !is_hex(s) {
        return None;
    }
    let n = |c: u8| if c.is_ascii_digit() { c - b'0' } else { c - b'a' + 10 };
    Some(s.as_bytes().chunks(2).map(|p| n(p[0]) << 4 | n(p[1])).collect())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

fn wire(prefix: &str) -> &str {
    if prefix.is_empty() {
        "-"
    } else {
        prefix
    }
}

fn verify(key: &str, msg: &[u8], sig: &[u8]) -> bool {
    let (Some(k), Ok(sig)) = (unhex(key), <[u8; 64]>::try_from(sig)) else { return false };
    let Ok(k) = <[u8; 32]>::try_from(k.as_slice()) else { return false };
    VerifyingKey::from_bytes(&k).map_or(false, |k| k.verify_strict(msg, &Signature::from_bytes(&sig)).is_ok())
}

/// The person and the node a vouch (an event file) ties together, by their keys' hex. Its signature
/// must be the person's
fn read_vouch(file: &[u8]) -> Result<(String, String), String> {
    let (sig, text) = file.split_at_checked(64).ok_or("a vouch cut short")?;
    let event = ntwk_event::parse(text).map_err(|e| format!("a vouch that isn't an event: {}", e))?;
    let node = vouched(&event).ok_or("an event that isn't a vouch")?;
    let (Some(person), Some(node)) = (hex_of_key(&event.author), hex_of_key(&node)) else {
        return Err("a vouch of an unknown key".to_string());
    };
    if !verify(person, to_sign(&event.id).as_bytes(), sig) {
        return Err("a vouch its person didn't sign".to_string());
    }
    Ok((person.to_string(), node.to_string()))
}

impl Sync {
    pub fn new() -> Self {
        Self::default()
    }

    /// Carry this vouch (an event file) in every hello from now on: a person's, for the key this side
    /// proves itself with
    pub fn vouch(&mut self, file: Vec<u8>) -> Result<(), String> {
        read_vouch(&file)?;
        self.vouch = Some(file);
        Ok(())
    }

    /// A connection opened: this side connected (`initiator`) or accepted it. Answers its hello
    pub fn open(&mut self, app: &mut impl App, conn: &str, initiator: bool) -> Out {
        let nonce = app.nonce();
        self.conns.insert(
            conn.to_string(),
            Conn {
                buf: Vec::new(),
                nonce: nonce.clone(),
                key: None,
                whose: None,
                verified: false,
                initiator,
                ours: BTreeSet::new(),
                theirs: BTreeSet::new(),
                started: BTreeSet::new(),
            },
        );
        let mut out = Out::default();
        let mut hello = format!("hello {} {}", app.key(), nonce).into_bytes();
        if let Some(file) = &self.vouch {
            hello.push(b'\n');
            hello.extend_from_slice(file);
        }
        out.frame(conn, &hello);
        out
    }

    /// A connection closed
    pub fn closed(&mut self, conn: &str) {
        self.conns.remove(conn);
        self.came_from.retain(|_, c| c != conn);
    }

    /// Bytes arrived on a connection
    pub fn receive(&mut self, app: &mut impl App, conn: &str, data: &[u8]) -> Out {
        let mut out = Out::default();
        let Some(c) = self.conns.get_mut(conn) else { return out };
        c.buf.extend_from_slice(data);
        loop {
            let frame = match self.take_frame(conn) {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(why) => {
                    self.fail(&mut out, conn, why);
                    break;
                }
            };
            if let Err(why) = self.handle(app, conn, &frame, &mut out) {
                self.fail(&mut out, conn, why);
                break;
            }
        }
        out
    }

    /// The app's policy changed: subscribe each connection to what it should now sync, and start
    /// what became active
    pub fn refresh(&mut self, app: &mut impl App) -> Out {
        let mut out = Out::default();
        let conns: Vec<String> = self.conns.keys().cloned().collect();
        for c in conns {
            self.subscribe(app, &c, &mut out);
        }
        out
    }

    /// The app's node stored these events, each with its scopes: push them. An event of a scope a
    /// connection isn't subscribed to yet (a new machine) offers it first
    pub fn stored(&mut self, app: &mut impl App, events: &[(String, Vec<String>)]) -> Out {
        let mut out = Out::default();
        let unheard = self.conns.values().any(|c| c.verified && events.iter().any(|(_, scopes)| scopes.iter().any(|s| !c.ours.contains(s))));
        if unheard {
            out.merge(self.refresh(app));
        }
        let targets: Vec<(String, Vec<String>)> = self
            .conns
            .iter()
            .filter(|(_, c)| c.verified)
            .map(|(id, c)| (id.clone(), events.iter().filter(|(ev, scopes)| scopes.iter().any(|s| c.is_active(s)) && self.came_from.get(ev) != Some(id)).map(|(ev, _)| ev.clone()).collect()))
            .filter(|(_, ids): &(String, Vec<String>)| !ids.is_empty())
            .collect();
        if !targets.is_empty() {
            let mut wanted: Vec<String> = targets.iter().flat_map(|(_, ids)| ids.iter().cloned()).collect();
            wanted.sort();
            wanted.dedup();
            let files = app.get(&wanted);
            for (conn, ids) in targets {
                let these: Vec<(String, Vec<u8>)> = files.iter().filter(|(id, _)| ids.contains(id)).cloned().collect();
                out.events(&conn, &these);
            }
        }
        for (id, _) in events {
            self.came_from.remove(id);
        }
        out
    }

    /// Every connection: whose it is and its active scopes
    pub fn peers(&self) -> Vec<PeerState> {
        self.conns
            .iter()
            .map(|(id, c)| PeerState { conn: id.clone(), key: c.whose.clone().filter(|_| c.verified), initiator: c.initiator, scopes: c.active().cloned().collect() })
            .collect()
    }

    // ── inside ──────────────────────────────────────────────────────────────

    fn fail(&mut self, out: &mut Out, conn: &str, why: String) {
        out.close.push((conn.to_string(), why));
        self.closed(conn);
    }

    fn take_frame(&mut self, conn: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(c) = self.conns.get_mut(conn) else { return Ok(None) };
        let Some(nl) = c.buf.iter().take(12).position(|&b| b == b'\n') else {
            return if c.buf.len() >= 12 { Err("a frame without a length".to_string()) } else { Ok(None) };
        };
        let len: usize = core::str::from_utf8(&c.buf[..nl]).ok().and_then(|n| n.parse().ok()).ok_or("a bad frame length")?;
        if len > MAX_FRAME {
            return Err(format!("a frame of {} bytes", len));
        }
        if c.buf.len() < nl + 1 + len {
            return Ok(None);
        }
        let frame = c.buf[nl + 1..nl + 1 + len].to_vec();
        c.buf.drain(..nl + 1 + len);
        Ok(Some(frame))
    }

    fn subscribe(&mut self, app: &mut impl App, conn: &str, out: &mut Out) {
        let Some(c) = self.conns.get_mut(conn) else { return };
        let Some(key) = c.whose.clone().filter(|_| c.verified) else { return };
        let new: Vec<String> = app.offer(&key).into_iter().filter(|s| is_scope(s) && !c.ours.contains(s)).collect();
        c.ours.extend(new.iter().cloned());
        for batch in new.chunks(64) {
            out.frame(conn, format!("subscribe {}", batch.join(" ")).as_bytes());
        }
        // the side that connected starts each newly active scope's reconcile
        if c.initiator {
            let todo: Vec<String> = c.active().filter(|s| !c.started.contains(*s)).cloned().collect();
            c.started.extend(todo.iter().cloned());
            for scope in todo {
                let (sum, count) = app.fingerprints(&scope, &[String::new()]).pop().unwrap_or_default();
                out.frame(conn, format!("range {} - {} {}", scope, sum, count).as_bytes());
            }
        }
    }

    fn active(&self, conn: &str, scope: &str) -> bool {
        self.conns.get(conn).map_or(false, |c| c.is_active(scope))
    }

    fn handle(&mut self, app: &mut impl App, conn: &str, frame: &[u8], out: &mut Out) -> Result<(), String> {
        let sp = frame.iter().position(|&b| b == b' ').unwrap_or(frame.len());
        let word = core::str::from_utf8(&frame[..sp]).map_err(|_| "a frame that isn't text")?;
        let rest = if sp < frame.len() { &frame[sp + 1..] } else { &[][..] };
        let text = || core::str::from_utf8(rest).map_err(|_| format!("{}: not text", word));
        let verified = self.conns.get(conn).map_or(false, |c| c.verified);

        match word {
            "hello" => {
                // the vouch is an event file, not text
                let (line, vouch) = match rest.iter().position(|&b| b == b'\n') {
                    Some(nl) => (&rest[..nl], Some(&rest[nl + 1..])),
                    None => (rest, None),
                };
                let line = core::str::from_utf8(line).map_err(|_| "hello: not text")?;
                let (key, nonce) = line.split_once(' ').ok_or("hello: wants a key and a nonce")?;
                if !is_id(key) || nonce.is_empty() || nonce.len() > 64 || !is_hex(nonce) {
                    return Err("hello: a bad key or nonce".to_string());
                }
                let whose = match vouch {
                    Some(file) => {
                        let (person, node) = read_vouch(file).map_err(|e| format!("hello: {}", e))?;
                        if node != key {
                            return Err("hello: a vouch for another key".to_string());
                        }
                        person
                    }
                    None => key.to_string(),
                };
                if let Some(c) = self.conns.get_mut(conn) {
                    // who it is, it says once: a later hello would claim a key it never proved
                    if c.key.is_some() {
                        return Err("hello: a second one".to_string());
                    }
                    c.key = Some(key.to_string());
                    c.whose = Some(whose);
                }
                let sig = app.sign(format!("ntwk-sync 1 {}", nonce).as_bytes())?;
                out.frame(conn, format!("auth {}", hex(&sig)).as_bytes());
                Ok(())
            }
            "auth" => {
                let sig = unhex(text()?).filter(|b| b.len() == 64).ok_or("auth: not a signature")?;
                let c = self.conns.get(conn).ok_or("no such connection")?;
                let key = c.key.clone().ok_or("auth before hello")?;
                if !verify(&key, format!("ntwk-sync 1 {}", c.nonce).as_bytes(), &sig) {
                    return Err("auth: a signature that doesn't verify".to_string());
                }
                let whose = c.whose.clone().ok_or("auth before hello")?;
                if !app.knows(&whose) {
                    return Err(format!("{}: a key this side doesn't sync with", &whose[..8]));
                }
                self.conns.get_mut(conn).unwrap().verified = true;
                self.subscribe(app, conn, out);
                Ok(())
            }
            _ if !verified => Err(format!("{} before the handshake", word)),
            "subscribe" => {
                let key = self.conns.get(conn).and_then(|c| c.whose.clone()).unwrap_or_default();
                let scopes: Vec<String> = text()?.split(' ').filter(|s| is_scope(s)).take(MAX_NAMES).map(|s| s.to_string()).collect();
                let offered: BTreeSet<String> = app.offer(&key).into_iter().collect();
                let mut took_up = false;
                for s in &scopes {
                    if !offered.contains(s) && app.take_up(&key, s) {
                        took_up = true;
                    }
                }
                if let Some(c) = self.conns.get_mut(conn) {
                    c.theirs.extend(scopes);
                }
                if took_up {
                    // a scope new to this side: offer it on every connection it may go to
                    out.merge(self.refresh(app));
                } else {
                    self.subscribe(app, conn, out);
                }
                Ok(())
            }
            "range" => {
                let f: Vec<&str> = text()?.split(' ').collect();
                let [scope, prefix, sum, count] = f.as_slice() else { return Err("range: wants a scope, a prefix, a sum and a count".to_string()) };
                let prefix = if *prefix == "-" { "" } else { prefix };
                if prefix.len() > 64 || !is_hex(prefix) {
                    return Err("range: a bad prefix".to_string());
                }
                if !self.active(conn, scope) {
                    return Err(format!("range: {} isn't synced here", scope));
                }
                let (mine, n) = app.fingerprints(scope, &[prefix.to_string()]).pop().unwrap_or_default();
                if mine == *sum && n.to_string() == *count {
                    return Ok(());
                }
                if n <= LIST_AT || prefix.len() == 64 {
                    let ids = app.ids(scope, prefix);
                    out.frame(conn, format!("have {} {} {}", scope, wire(prefix), ids.join(" ")).trim_end().as_bytes());
                } else {
                    let subs: Vec<String> = "0123456789abcdef".chars().map(|d| format!("{}{}", prefix, d)).collect();
                    for (sub, (sum, count)) in subs.iter().zip(app.fingerprints(scope, &subs)) {
                        out.frame(conn, format!("range {} {} {} {}", scope, sub, sum, count).as_bytes());
                    }
                }
                Ok(())
            }
            "have" => {
                let t = text()?;
                let mut f = t.split(' ');
                let scope = f.next().unwrap_or("");
                let prefix = f.next().unwrap_or("-");
                let prefix = if prefix == "-" { "" } else { prefix };
                if !self.active(conn, scope) {
                    return Err(format!("have: {} isn't synced here", scope));
                }
                let theirs: BTreeSet<String> = f.filter(|i| is_id(i) && i.starts_with(prefix)).take(MAX_NAMES).map(|i| i.to_string()).collect();
                let mine: BTreeSet<String> = app.ids(scope, prefix).into_iter().collect();
                let they_lack: Vec<String> = mine.difference(&theirs).cloned().collect();
                let i_lack: Vec<String> = theirs.difference(&mine).cloned().collect();
                if !they_lack.is_empty() {
                    let files = app.get(&they_lack);
                    out.events(conn, &files);
                }
                if !i_lack.is_empty() {
                    out.frame(conn, format!("want {}", i_lack.join(" ")).as_bytes());
                }
                Ok(())
            }
            "want" => {
                // only ids in a scope active here
                let active: Vec<String> = self.conns.get(conn).map(|c| c.active().cloned().collect()).unwrap_or_default();
                let asked: Vec<String> = text()?.split(' ').filter(|i| is_id(i)).take(MAX_NAMES).map(|i| i.to_string()).collect();
                let ids = if asked.is_empty() { asked } else { app.in_scopes(&active, &asked) };
                if !ids.is_empty() {
                    let files = app.get(&ids);
                    out.events(conn, &files);
                }
                Ok(())
            }
            "event" => {
                if rest.len() < 64 {
                    return Err("event: too short".to_string());
                }
                if !app.scopes_of(&rest[64..]).iter().any(|s| self.active(conn, s)) {
                    // not this connection's to send: drop it, not the peer
                    return Ok(());
                }
                // the node may refuse it (a bad signature): that's its call, not a reason to hang up
                if let Ok(id) = app.admit(rest) {
                    self.came_from.insert(id, conn.to_string());
                }
                Ok(())
            }
            other => Err(format!("{}: not a frame this side knows", other)),
        }
    }
}
