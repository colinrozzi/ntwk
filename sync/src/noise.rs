//! A connection's encryption: Noise's NN handshake, and the messages after it (docs/encrypted-sync.md).
//!
//! It hides what's said, and proves nobody: both keys are made for this one connection. Who the peer is, its
//! node's key proves by signing [`Noise::hash`], which covers both (lib.rs). So nothing a peer says here counts
//! until it has.
//!
//! On the wire: the side that connects starts with [`MAGIC`], and then each message is its length, as two bytes,
//! and itself. What's inside, end to end, are the protocol's frames, cut wherever a message ends.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use snow::params::{CipherChoice, DHChoice, HashChoice, NoiseParams};
use snow::resolvers::{CryptoResolver, DefaultResolver};
use snow::types::{Cipher, Dh, Hash, Random};
use snow::{Builder, Error, HandshakeState, TransportState};

/// What a connection to be encrypted starts with. A plain one starts with a digit, its first frame's length
pub const MAGIC: &[u8] = b"ntwk-sync 2\n";
const SUITE: &str = "Noise_NN_25519_ChaChaPoly_SHA256";
/// The largest message Noise has, and what its tag takes of it
const MOST: usize = 65535;
const TAG: usize = 16;
/// The handshake's two messages: a key, and a key and a tag
const FIRST: usize = 32;
const SECOND: usize = 32 + TAG;

/// The 32 random bytes the app gave, for the one key this side makes. A second use is an error: a guest has no
/// randomness of its own, and two connections with one key would be no secret
struct Once(Option<[u8; 32]>);

impl Random for Once {
    fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Error> {
        match self.0.take() {
            Some(r) if out.len() == r.len() => {
                out.copy_from_slice(&r);
                Ok(())
            }
            _ => Err(Error::Rng),
        }
    }
}

struct Given([u8; 32]);

impl CryptoResolver for Given {
    fn resolve_rng(&self) -> Option<Box<dyn Random>> {
        Some(Box::new(Once(Some(self.0))))
    }
    fn resolve_dh(&self, c: &DHChoice) -> Option<Box<dyn Dh>> {
        DefaultResolver.resolve_dh(c)
    }
    fn resolve_hash(&self, c: &HashChoice) -> Option<Box<dyn Hash>> {
        DefaultResolver.resolve_hash(c)
    }
    fn resolve_cipher(&self, c: &CipherChoice) -> Option<Box<dyn Cipher>> {
        DefaultResolver.resolve_cipher(c)
    }
}

enum State {
    Shaking(Box<HandshakeState>),
    Up(Box<TransportState>),
    /// a message didn't check out: nothing more is said or heard
    Broken,
}

pub struct Noise {
    state: State,
    initiator: bool,
    /// the handshake's, as hex, once it's done: no other connection has it
    hash: String,
    /// what came that isn't a whole message yet
    came: Vec<u8>,
    /// whether [`MAGIC`] is still to come
    magic: bool,
    /// the handshake's bytes to send, which go before anything sealed
    first: Vec<u8>,
}

fn broke(e: Error) -> String {
    format!("encryption: {:?}", e)
}

fn message(out: &mut Vec<u8>, m: &[u8]) {
    out.extend_from_slice(&(m.len() as u16).to_be_bytes());
    out.extend_from_slice(m);
}

impl Noise {
    pub fn new(random: [u8; 32], initiator: bool) -> Result<Self, String> {
        let params: NoiseParams = SUITE.parse().map_err(broke)?;
        let b = Builder::with_resolver(params, Box::new(Given(random))).prologue(MAGIC).map_err(broke)?;
        let mut shaking = if initiator { b.build_initiator() } else { b.build_responder() }.map_err(broke)?;
        let mut first = Vec::new();
        if initiator {
            first.extend_from_slice(MAGIC);
            let mut m = vec![0; FIRST];
            let n = shaking.write_message(&[], &mut m).map_err(broke)?;
            message(&mut first, &m[..n]);
        }
        Ok(Noise { state: State::Shaking(Box::new(shaking)), initiator, hash: String::new(), came: Vec::new(), magic: !initiator, first })
    }

    /// The handshake's hash, as hex: none until it's done
    pub fn hash(&self) -> Option<&str> {
        Some(self.hash.as_str()).filter(|h| !h.is_empty())
    }

    /// The handshake's bytes that are to go now
    pub fn first(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.first)
    }

    /// Bytes came: what they say, as far as they're whole messages
    pub fn receive(&mut self, data: &[u8]) -> Result<Vec<u8>, String> {
        self.came.extend_from_slice(data);
        let mut at = 0;
        if self.magic {
            let n = MAGIC.len().min(self.came.len());
            if self.came[..n] != MAGIC[..n] {
                return Err("neither a frame nor the start of an encrypted connection".to_string());
            }
            if n < MAGIC.len() {
                return Ok(Vec::new());
            }
            (self.magic, at) = (false, n);
        }
        let mut said = Vec::new();
        while let Some(&[a, b]) = self.came.get(at..at + 2) {
            let len = u16::from_be_bytes([a, b]) as usize;
            if let State::Shaking(_) = self.state {
                if len != if self.initiator { SECOND } else { FIRST } {
                    return Err(if a.is_ascii_digit() { "it answers in plain: an older ntwk, or something else".to_string() } else { "not a handshake".to_string() });
                }
            }
            let Some(m) = self.came.get(at + 2..at + 2 + len) else { break };
            at += 2 + len;
            self.state = match core::mem::replace(&mut self.state, State::Broken) {
                State::Shaking(mut h) => {
                    h.read_message(m, &mut [0; 0]).map_err(broke)?;
                    if !self.initiator {
                        let mut m = vec![0; SECOND];
                        let n = h.write_message(&[], &mut m).map_err(broke)?;
                        message(&mut self.first, &m[..n]);
                    }
                    self.hash = crate::hex(h.get_handshake_hash());
                    State::Up(Box::new(h.into_transport_mode().map_err(broke)?))
                }
                State::Up(mut t) => {
                    let start = said.len();
                    said.resize(start + len, 0);
                    let n = t.read_message(m, &mut said[start..]).map_err(|_| "a message that doesn't decrypt: changed on the way, or not from the peer".to_string())?;
                    said.truncate(start + n);
                    State::Up(t)
                }
                State::Broken => return Err("encryption: broken before".to_string()),
            };
        }
        self.came.drain(..at);
        Ok(said)
    }

    /// Bytes to say, as they go on the wire
    pub fn seal(&mut self, said: &[u8]) -> Result<Vec<u8>, String> {
        let State::Up(t) = &mut self.state else { return Err("encryption: said before the handshake".to_string()) };
        let mut out = Vec::with_capacity(said.len() + (said.len() / (MOST - TAG) + 1) * (2 + TAG));
        for piece in said.chunks(MOST - TAG) {
            let at = out.len();
            out.extend_from_slice(&((piece.len() + TAG) as u16).to_be_bytes());
            out.resize(at + 2 + piece.len() + TAG, 0);
            t.write_message(piece, &mut out[at + 2..]).map_err(broke)?;
        }
        Ok(out)
    }
}
