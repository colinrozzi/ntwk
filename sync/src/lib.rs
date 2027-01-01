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
//! 1. **hello**: each side says its key, then signs for it, so each knows the other holds the key it
//!    claims. What it signs is below. A node's hello can carry its person's vouch for that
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
//! **What a peer takes.** One actor often drives every connection, and a send to a peer that isn't
//! reading would hold it, and so every other peer. So each side says how many bytes it takes (`want
//! +<bytes>`: [`WINDOW`] at first, then as many as it has dealt with, at least every 16 KiB of them), and is
//! sent no more than that: little enough that the sockets hold it, so a send never waits for the peer. The
//! rest waits here, events by their ids. A peer that never says so (from before this) is sent everything at
//! once, so an app bounds how long a send may take, and closes a connection a send failed on.
//!
//! Both sides must agree on what belongs in a scope: an event one keeps and the other refuses is
//! offered again at every reconcile. A peer can't forge an event, only withhold one: the defence is
//! a second peer.
//!
//! **Encrypted, or plain** (docs/encrypted-sync.md). The side that connects decides: told what keys to
//! expect, it encrypts (noise.rs), and never falls back to plain; told none, it speaks plain, as every ntwk
//! did. The other waits for its first bytes, and answers in kind.
//!
//! - *Encrypted*, each side signs the handshake's hash, which no other connection has, and which side it is.
//!   The one that accepted goes first; the one that connected says who it is only once that's a key it
//!   expected. And the one that accepted takes only a key it [allows](Sync::allow). Until a peer has signed, no
//!   other frame is taken from it.
//! - *Plain*, each signs a nonce the other made. That doesn't say which connection it's for, so a peer that
//!   relays both sides' hellos can pass as either. It's here until every ntwk speaks the other.
//!
//! A frame whose word isn't the protocol's is the app's: [`Out::frames`] hands it on, and [`Sync::seal`] makes
//! the app's own bytes fit to send.
//!
//! Frames: `<len>\n<payload>`, the payload a word and its arguments:
//!
//! ```text
//! hello <key>                        plain, then a space and a nonce. Then, if it has one, LF and its
//!                                    vouch: 64-byte signature, text
//! auth <signature hex>               over "ntwk-sync 2 <connects|accepts> <the handshake's hash>", by which
//!                                    side it is; plain, over "ntwk-sync 1 <the other side's nonce>"
//! subscribe <scope>...
//! range <scope> <prefix|-> <sum> <count>
//! have <scope> <prefix|-> <id>...
//! want <id>...
//! want +<bytes>                      this side takes this many more
//! event <64-byte signature><text>
//! part <bytes>, end <bytes>          an event frame too big to go at once: its pieces, in order
//! ```
//!
//! Not yet: unsubscribing a live connection.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use ed25519_dalek::{Signature, VerifyingKey};
use ntwk_event::{hex_of_key, to_sign, vouched};

mod noise;
use noise::Noise;

/// A range with this many ids or fewer is answered with the ids themselves
pub const LIST_AT: usize = 32;
/// The largest frame read: an event's text is at most 1 MiB
pub const MAX_FRAME: usize = 2 << 20;
/// The most scopes one subscribe names, and the most ids one want asks for
const MAX_NAMES: usize = 4096;
/// The largest frame taken on an encrypted connection from a peer that hasn't proved its key: room for a
/// hello with its vouch
const MAX_HELLO: usize = 4096;
/// How many bytes of frames a side takes before it has dealt with them. A connection's sockets have to
/// hold this and a [`PIECE`]: the smallest buffers in use, macOS's, are 128 KiB at each end
pub const WINDOW: usize = 64 << 10;
/// How many bytes dealt with before the peer is told. Part of the protocol: a side that waited for more
/// could leave one with a smaller window waiting for good
const TOLD_EVERY: usize = 16 << 10;
/// The largest frame sent whole to a peer that says what it takes: a larger one goes in pieces
const PIECE: usize = 16 << 10;
/// The most events read from the app at once to be sent. It starts from one, as each can be a MiB
const READ_AT_ONCE: usize = 32;

/// What the library needs of the app that drives it
pub trait App {
    /// The key this side proves itself with (64 hex)
    fn key(&self) -> String;
    /// An ed25519 signature by that key
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String>;
    /// A fresh random nonce, as hex: for a plain connection
    fn nonce(&mut self) -> String;
    /// 32 random bytes, fresh each time and told to nobody: an encrypted connection's key is made of them
    fn random(&mut self) -> Result<[u8; 32], String>;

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
    /// frames that aren't the protocol's, in the order they came. The app knows them, or drops who sent them
    pub frames: Vec<Frame>,
}

/// A frame of the app's own
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub conn: String,
    /// whether the peer had proved its key when it said this. On an encrypted connection, always
    pub proved: bool,
    pub data: Vec<u8>,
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

}

/// What waits to be sent to a peer
enum Waiting {
    Frame(Vec<u8>),
    /// an event, by its id: read from the app when it goes
    Event(String),
    /// what's left of a frame, after this many bytes of it
    Rest(Vec<u8>, usize),
}

/// How a connection's bytes go
enum Link {
    /// the peer connected, and hasn't said anything yet
    Unknown,
    Plain,
    Encrypted(Box<Noise>),
}

struct Conn {
    link: Link,
    /// the keys it may have, if this side connected and was told
    expect: Vec<String>,
    buf: Vec<u8>,
    /// plain: what the peer signs
    nonce: String,
    /// the key it claimed, which it proves by signing
    key: Option<String>,
    /// whose it is: the person who vouches for that key, or the key itself. What the app's policy
    /// is asked about
    whose: Option<String>,
    verified: bool,
    initiator: bool,
    ours: BTreeSet<String>,
    theirs: BTreeSet<String>,
    started: BTreeSet<String>,
    waiting: VecDeque<Waiting>,
    /// the most it takes at once, if it says so
    takes: Option<usize>,
    /// bytes of frames sent that it hasn't said it dealt with
    unread: usize,
    /// bytes of its frames dealt with here, that it hasn't been told of
    read: usize,
    /// the pieces so far of a frame it's sending
    pieces: Vec<u8>,
}

impl Conn {
    fn encrypted(&self) -> bool {
        matches!(self.link, Link::Encrypted(_))
    }

    /// What a side signs to prove its key on this connection, if it's encrypted and the handshake is done
    fn bound(&self, initiator: bool) -> Option<String> {
        let Link::Encrypted(n) = &self.link else { return None };
        Some(format!("ntwk-sync 2 {} {}", if initiator { "connects" } else { "accepts" }, n.hash()?))
    }

    fn queue(&mut self, frame: String) {
        self.waiting.push_back(Waiting::Frame(frame.into_bytes()));
    }

    fn queue_events(&mut self, ids: impl IntoIterator<Item = String>) {
        self.waiting.extend(ids.into_iter().map(Waiting::Event));
    }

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
    pub encrypted: bool,
}

/// The protocol's state: every connection an app has open to a peer
#[derive(Default)]
pub struct Sync {
    conns: BTreeMap<String, Conn>,
    /// events a peer sent, by the connection they came on: not pushed back to it
    came_from: BTreeMap<String, String>,
    /// this side's vouch, an event file: every hello carries it
    vouch: Option<Vec<u8>>,
    /// the keys nodes may connect here with, encrypted
    allowed: BTreeSet<String>,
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

/// How many more bytes a frame says its sender takes, if that's what it says
fn more_wanted(frame: &[u8]) -> Option<usize> {
    core::str::from_utf8(frame.strip_prefix(b"want +")?).ok()?.parse().ok()
}

/// Whether a frame is the protocol's, by its word
fn is_ours(frame: &[u8]) -> bool {
    let word = frame.split(|&b| b == b' ').next().unwrap_or_default();
    [&b"hello"[..], b"auth", b"subscribe", b"range", b"have", b"want", b"part", b"end", b"event"].contains(&word)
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

    /// The keys of the nodes that may connect here, encrypted: these and no others, from now on. One that's
    /// connected so with another key is dropped, whichever side connected. A plain connection isn't held to it
    pub fn allow(&mut self, keys: impl IntoIterator<Item = String>) -> Out {
        self.allowed = keys.into_iter().collect();
        let gone: Vec<(String, String)> = self
            .conns
            .iter()
            .filter(|(_, c)| c.encrypted() && c.verified)
            .filter_map(|(id, c)| Some((id.clone(), c.key.clone().filter(|k| !self.allowed.contains(k))?)))
            .collect();
        let mut out = Out::default();
        for (conn, key) in gone {
            self.fail(&mut out, &conn, format!("ed25519:{} isn't listed any more", key));
        }
        out
    }

    /// A connection opened: this side connected (`initiator`) or accepted it. Connecting, `expect` has the keys
    /// the node there may have, and the connection is encrypted; with none, it's plain. Accepting, the peer's
    /// first bytes say which
    pub fn open(&mut self, app: &mut impl App, conn: &str, initiator: bool, expect: &[String]) -> Out {
        self.conns.insert(
            conn.to_string(),
            Conn {
                link: Link::Unknown,
                expect: expect.to_vec(),
                buf: Vec::new(),
                nonce: String::new(),
                key: None,
                whose: None,
                verified: false,
                initiator,
                ours: BTreeSet::new(),
                theirs: BTreeSet::new(),
                started: BTreeSet::new(),
                waiting: VecDeque::new(),
                takes: None,
                unread: 0,
                read: 0,
                pieces: Vec::new(),
            },
        );
        let mut out = Out::default();
        if initiator {
            if let Err(why) = self.begin(app, conn, !expect.is_empty(), &mut out) {
                self.fail(&mut out, conn, why);
            }
        }
        self.sealed(out)
    }

    /// Start speaking on a connection
    fn begin(&mut self, app: &mut impl App, conn: &str, encrypt: bool, out: &mut Out) -> Result<(), String> {
        let c = self.conns.get_mut(conn).ok_or("no such connection")?;
        if encrypt {
            c.link = Link::Encrypted(Box::new(Noise::new(app.random()?, c.initiator)?));
            return Ok(());
        }
        c.link = Link::Plain;
        c.nonce = app.nonce();
        let nonce = format!(" {}", c.nonce);
        out.frame(conn, &self.hello(app, &nonce));
        Ok(())
    }

    fn hello(&self, app: &impl App, nonce: &str) -> Vec<u8> {
        let mut hello = format!("hello {}{}", app.key(), nonce).into_bytes();
        if let Some(file) = &self.vouch {
            hello.push(b'\n');
            hello.extend_from_slice(file);
        }
        hello
    }

    /// Say who this side is on an encrypted connection, and sign for it
    fn prove(&self, app: &mut impl App, conn: &str, out: &mut Out) -> Result<(), String> {
        let c = self.conns.get(conn).ok_or("no such connection")?;
        let sig = app.sign(c.bound(c.initiator).ok_or("a handshake that isn't done")?.as_bytes())?;
        out.frame(conn, &self.hello(app, ""));
        out.frame(conn, format!("auth {}", hex(&sig)).as_bytes());
        Ok(())
    }

    /// Bytes came on a connection: keep what they say
    fn hear(&mut self, app: &mut impl App, conn: &str, data: &[u8], out: &mut Out) -> Result<(), String> {
        let c = self.conns.get(conn).ok_or("no such connection")?;
        if let (Link::Unknown, Some(first)) = (&c.link, data.first()) {
            self.begin(app, conn, !first.is_ascii_digit(), out)?;
        }
        let c = self.conns.get_mut(conn).ok_or("no such connection")?;
        let Link::Encrypted(n) = &mut c.link else {
            c.buf.extend_from_slice(data);
            return Ok(());
        };
        let shaking = n.hash().is_none();
        c.buf.extend_from_slice(&n.receive(data)?);
        if shaking && n.hash().is_some() && !c.initiator {
            self.prove(app, conn, out)?;
        }
        Ok(())
    }

    /// Make what's to be sent fit for the wire: the last thing each call does
    fn sealed(&mut self, mut out: Out) -> Out {
        let mut said: BTreeMap<String, Vec<u8>> = core::mem::take(&mut out.send).into_iter().collect();
        let mut broke = Vec::new();
        for (conn, c) in &mut self.conns {
            let mut bytes = said.remove(conn).unwrap_or_default();
            if let Link::Encrypted(n) = &mut c.link {
                let mut all = n.first();
                if !bytes.is_empty() {
                    match n.seal(&bytes) {
                        Ok(b) => all.extend_from_slice(&b),
                        Err(why) => {
                            broke.push((conn.clone(), why));
                            continue;
                        }
                    }
                }
                bytes = all;
            }
            if !bytes.is_empty() {
                out.send.push((conn.clone(), bytes));
            }
        }
        for (conn, why) in broke {
            self.fail(&mut out, &conn, why);
        }
        out
    }

    /// Bytes the app has to say on a connection itself, frames of its own (`<len>\n<payload>`), as they go on the
    /// wire: send them at once, in the order they were sealed. Encrypted, it's an error until the peer has proved
    /// its key
    pub fn seal(&mut self, conn: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        let c = self.conns.get_mut(conn).ok_or("no such connection")?;
        match &mut c.link {
            Link::Unknown => Err("the peer hasn't said anything yet".to_string()),
            Link::Plain => Ok(data.to_vec()),
            Link::Encrypted(_) if !c.verified => Err("the peer hasn't proved its key yet".to_string()),
            Link::Encrypted(n) => n.seal(data),
        }
    }

    /// A connection closed
    pub fn closed(&mut self, conn: &str) {
        self.conns.remove(conn);
        self.came_from.retain(|_, c| c != conn);
    }

    /// Bytes arrived on a connection
    pub fn receive(&mut self, app: &mut impl App, conn: &str, data: &[u8]) -> Out {
        let mut out = Out::default();
        if !self.conns.contains_key(conn) {
            return out;
        }
        if let Err(why) = self.hear(app, conn, data, &mut out) {
            self.fail(&mut out, conn, why);
            return self.sealed(out);
        }
        loop {
            let frame = match self.take_frame(conn) {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(why) => {
                    self.fail(&mut out, conn, why);
                    break;
                }
            };
            if !is_ours(&frame) {
                // it doesn't count towards what this side takes: who sent it didn't count it either
                let Some(c) = self.conns.get(conn) else { break };
                if c.encrypted() && !c.verified {
                    self.fail(&mut out, conn, "a frame before the handshake".to_string());
                    break;
                }
                out.frames.push(Frame { conn: conn.to_string(), proved: c.verified, data: frame });
                continue;
            }
            if let Err(why) = self.handle(app, conn, &frame, &mut out) {
                self.fail(&mut out, conn, why);
                break;
            }
            if let Some(c) = self.conns.get_mut(conn).filter(|_| more_wanted(&frame).is_none()) {
                c.read += frame.len();
            }
        }
        if let Some(c) = self.conns.get_mut(conn).filter(|c| c.verified && c.read >= TOLD_EVERY) {
            out.frame(conn, format!("want +{}", c.read).as_bytes());
            c.read = 0;
        }
        self.release(app, &mut out);
        self.sealed(out)
    }

    /// The app's policy changed: subscribe each connection to what it should now sync, and start
    /// what became active
    pub fn refresh(&mut self, app: &mut impl App) -> Out {
        let mut out = Out::default();
        self.subscribe_all(app);
        self.release(app, &mut out);
        self.sealed(out)
    }

    /// The app's node stored these events, each with its scopes: push them. An event of a scope a
    /// connection isn't subscribed to yet (a new machine) offers it first
    pub fn stored(&mut self, app: &mut impl App, events: &[(String, Vec<String>)]) -> Out {
        let mut out = Out::default();
        let unheard = self.conns.values().any(|c| c.verified && events.iter().any(|(_, scopes)| scopes.iter().any(|s| !c.ours.contains(s))));
        if unheard {
            self.subscribe_all(app);
        }
        for (id, c) in self.conns.iter_mut().filter(|(_, c)| c.verified) {
            let these: Vec<String> = events.iter().filter(|(ev, scopes)| scopes.iter().any(|s| c.is_active(s)) && self.came_from.get(ev) != Some(id)).map(|(ev, _)| ev.clone()).collect();
            c.queue_events(these);
        }
        for (id, _) in events {
            self.came_from.remove(id);
        }
        self.release(app, &mut out);
        self.sealed(out)
    }

    /// Every connection: whose it is and its active scopes
    pub fn peers(&self) -> Vec<PeerState> {
        self.conns
            .iter()
            .map(|(id, c)| PeerState { conn: id.clone(), key: c.whose.clone().filter(|_| c.verified), initiator: c.initiator, scopes: c.active().cloned().collect(), encrypted: c.encrypted() })
            .collect()
    }

    // ── inside ──────────────────────────────────────────────────────────────

    fn fail(&mut self, out: &mut Out, conn: &str, why: String) {
        out.close.push((conn.to_string(), why));
        // nothing more goes to it: not what it was about to be told, least of all unsealed
        out.send.retain(|(c, _)| c != conn);
        self.closed(conn);
    }

    fn take_frame(&mut self, conn: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(c) = self.conns.get_mut(conn) else { return Ok(None) };
        let Some(nl) = c.buf.iter().take(12).position(|&b| b == b'\n') else {
            return if c.buf.len() >= 12 { Err("a frame without a length".to_string()) } else { Ok(None) };
        };
        let len: usize = core::str::from_utf8(&c.buf[..nl]).ok().and_then(|n| n.parse().ok()).ok_or("a bad frame length")?;
        if len > if c.encrypted() && !c.verified { MAX_HELLO } else { MAX_FRAME } {
            return Err(format!("a frame of {} bytes", len));
        }
        if c.buf.len() < nl + 1 + len {
            return Ok(None);
        }
        let frame = c.buf[nl + 1..nl + 1 + len].to_vec();
        c.buf.drain(..nl + 1 + len);
        Ok(Some(frame))
    }

    /// Send each peer what waits for it, as far as it takes it
    fn release(&mut self, app: &mut impl App, out: &mut Out) {
        // an event is often sent to every peer: read it once
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut at_once = 1;
        for (conn, c) in &mut self.conns {
            while c.takes.map_or(true, |most| c.unread < most) {
                let Some(next) = c.waiting.pop_front() else { break };
                let (frame, at) = match next {
                    Waiting::Frame(f) => (f, 0),
                    Waiting::Rest(f, at) => (f, at),
                    Waiting::Event(id) => {
                        if !files.contains_key(&id) {
                            files.clear();
                            let mut ids = Vec::from([id.clone()]);
                            ids.extend(c.waiting.iter().map_while(|w| if let Waiting::Event(id) = w { Some(id.clone()) } else { None }).take(at_once - 1));
                            files.extend(app.get(&ids));
                            at_once = if files.values().any(|f| f.len() > PIECE) { 1 } else { (at_once * 2).min(READ_AT_ONCE) };
                        }
                        // none: the app no longer has it
                        let Some(file) = files.get(&id) else { continue };
                        ([b"event ", file.as_slice()].concat(), 0)
                    }
                };
                let left = &frame[at..];
                if c.takes.is_none() || (at == 0 && left.len() <= PIECE) {
                    c.unread += left.len();
                    out.frame(conn, left);
                    continue;
                }
                let (word, n) = if left.len() > PIECE { ("part ", PIECE) } else { ("end ", left.len()) };
                c.unread += word.len() + n;
                out.frame(conn, &[word.as_bytes(), &left[..n]].concat());
                if n < left.len() {
                    c.waiting.push_front(Waiting::Rest(frame, at + n));
                }
            }
        }
    }

    fn subscribe_all(&mut self, app: &mut impl App) {
        let conns: Vec<String> = self.conns.keys().cloned().collect();
        for c in conns {
            self.subscribe(app, &c);
        }
    }

    fn subscribe(&mut self, app: &mut impl App, conn: &str) {
        let Some(c) = self.conns.get_mut(conn) else { return };
        let Some(key) = c.whose.clone().filter(|_| c.verified) else { return };
        let new: Vec<String> = app.offer(&key).into_iter().filter(|s| is_scope(s) && !c.ours.contains(s)).collect();
        c.ours.extend(new.iter().cloned());
        for batch in new.chunks(64) {
            c.queue(format!("subscribe {}", batch.join(" ")));
        }
        // the side that connected starts each newly active scope's reconcile
        if c.initiator {
            let todo: Vec<String> = c.active().filter(|s| !c.started.contains(*s)).cloned().collect();
            c.started.extend(todo.iter().cloned());
            for scope in todo {
                let (sum, count) = app.fingerprints(&scope, &[String::new()]).pop().unwrap_or_default();
                c.queue(format!("range {} - {} {}", scope, sum, count));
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

        if let Some(n) = more_wanted(frame).filter(|_| verified) {
            if let Some(c) = self.conns.get_mut(conn) {
                match c.takes {
                    // the first says how much it takes at once
                    None => (c.takes, c.unread) = (Some(n.clamp(1, WINDOW)), 0),
                    Some(_) => c.unread = c.unread.saturating_sub(n),
                }
            }
            return Ok(());
        }
        match word {
            "hello" => {
                // the vouch is an event file, not text
                let (line, vouch) = match rest.iter().position(|&b| b == b'\n') {
                    Some(nl) => (&rest[..nl], Some(&rest[nl + 1..])),
                    None => (rest, None),
                };
                let line = core::str::from_utf8(line).map_err(|_| "hello: not text")?;
                let encrypted = self.conns.get(conn).map_or(false, |c| c.encrypted());
                let (key, nonce) = if encrypted { (line, "") } else { line.split_once(' ').ok_or("hello: wants a key and a nonce")? };
                if !is_id(key) || nonce.is_empty() != encrypted || nonce.len() > 64 || !is_hex(nonce) {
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
                if encrypted {
                    return Ok(());
                }
                let sig = app.sign(format!("ntwk-sync 1 {}", nonce).as_bytes())?;
                out.frame(conn, format!("auth {}", hex(&sig)).as_bytes());
                Ok(())
            }
            "auth" => {
                let sig = unhex(text()?).filter(|b| b.len() == 64).ok_or("auth: not a signature")?;
                let c = self.conns.get(conn).ok_or("no such connection")?;
                if c.verified {
                    return Err("auth: a second one".to_string());
                }
                let (key, encrypted, initiator) = (c.key.clone().ok_or("auth before hello")?, c.encrypted(), c.initiator);
                let signed = if encrypted { c.bound(!initiator).ok_or("auth before the handshake")? } else { format!("ntwk-sync 1 {}", c.nonce) };
                if !verify(&key, signed.as_bytes(), &sig) {
                    return Err("auth: a signature that doesn't verify".to_string());
                }
                if encrypted && initiator && !c.expect.contains(&key) {
                    return Err(format!("the node there is ed25519:{}, not ed25519:{}", key, c.expect.join(" or ed25519:")));
                }
                if encrypted && !initiator && !self.allowed.contains(&key) {
                    return Err(format!("ed25519:{} isn't listed here", key));
                }
                let whose = c.whose.clone().ok_or("auth before hello")?;
                if !app.knows(&whose) {
                    return Err(format!("{}: a key this side doesn't sync with", &whose[..8]));
                }
                if encrypted && initiator {
                    self.prove(app, conn, out)?;
                }
                self.conns.get_mut(conn).unwrap().verified = true;
                // before anything that has it send much
                out.frame(conn, format!("want +{}", WINDOW).as_bytes());
                self.subscribe(app, conn);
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
                    self.subscribe_all(app);
                } else {
                    self.subscribe(app, conn);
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
                let c = self.conns.get_mut(conn).ok_or("no such connection")?;
                if n <= LIST_AT || prefix.len() == 64 {
                    let ids = app.ids(scope, prefix);
                    c.queue(format!("have {} {} {}", scope, wire(prefix), ids.join(" ")).trim_end().to_string());
                } else {
                    let subs: Vec<String> = "0123456789abcdef".chars().map(|d| format!("{}{}", prefix, d)).collect();
                    for (sub, (sum, count)) in subs.iter().zip(app.fingerprints(scope, &subs)) {
                        c.queue(format!("range {} {} {} {}", scope, sub, sum, count));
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
                let i_lack: Vec<String> = theirs.difference(&mine).cloned().collect();
                let c = self.conns.get_mut(conn).ok_or("no such connection")?;
                // asking is short, so it goes first: a lot of events don't hold it up
                if !i_lack.is_empty() {
                    c.queue(format!("want {}", i_lack.join(" ")));
                }
                c.queue_events(mine.difference(&theirs).cloned());
                Ok(())
            }
            "want" => {
                // only ids in a scope active here
                let active: Vec<String> = self.conns.get(conn).map(|c| c.active().cloned().collect()).unwrap_or_default();
                let asked: Vec<String> = text()?.split(' ').filter(|i| is_id(i)).take(MAX_NAMES).map(|i| i.to_string()).collect();
                let ids = if asked.is_empty() { asked } else { app.in_scopes(&active, &asked) };
                if let Some(c) = self.conns.get_mut(conn) {
                    c.queue_events(ids);
                }
                Ok(())
            }
            "part" | "end" => {
                let c = self.conns.get_mut(conn).ok_or("no such connection")?;
                if c.pieces.len() + rest.len() > MAX_FRAME {
                    return Err("a frame in pieces that's too big".to_string());
                }
                c.pieces.extend_from_slice(rest);
                if word == "part" {
                    return Ok(());
                }
                let whole = core::mem::take(&mut c.pieces);
                if !whole.starts_with(b"event ") {
                    return Err("a frame in pieces that isn't an event".to_string());
                }
                self.handle(app, conn, &whole, out)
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
