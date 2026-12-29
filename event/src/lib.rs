//! The event of a ntwk, and its one encoding (docs/proposals/NTWKS.md):
//!
//! ```text
//! evt 1                      what it is, and its format's version
//! ntwk sha256:<64 hex>       the ntwk it's in (absent on a genesis)
//! author ed25519:<64 hex>
//! parent sha256:<64 hex>     one or more, sorted, none twice (none on a genesis)
//! body <len>
//! <len bytes>
//! ```
//!
//! Its id is the sha256 of the whole text. Its author signs [`to_sign`] of that id, outside the
//! text. This crate says whether a text is an event; checking the signature is the node's.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use sha2::{Digest, Sha256};

mod accept;
mod quorum;
mod vouch;
pub use accept::{accept, accepted, accepting, accepting_of};
pub use quorum::{members, quorum_rules, settle, settled, Members, Quorum};
pub use vouch::{vouch, vouched};

const ID: &str = "sha256";
const KEY: &str = "ed25519";

/// An event, as read from its text
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event<'a> {
    pub id: String,
    /// none on a genesis: its own id names the ntwk
    pub ntwk: Option<String>,
    pub author: String,
    pub parents: Vec<String>,
    pub body: &'a [u8],
}

impl Event<'_> {
    /// The ntwk it's in: the one it names, or, for a genesis, its own id
    pub fn network(&self) -> &str {
        self.ntwk.as_deref().unwrap_or(&self.id)
    }
}

/// Why a text isn't an event this code can take
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// not an event in any version: which line, and why
    Malformed(String),
    /// a version or an algorithm this code doesn't know: newer code may take it
    Unknown(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Refused::Malformed(why) => write!(f, "malformed: {}", why),
            Refused::Unknown(what) => write!(f, "unknown: {}", what),
        }
    }
}

fn malformed<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::Malformed(why.into()))
}

/// Read an event from its text, refusing any encoding but the one it has
pub fn parse(text: &[u8]) -> Result<Event<'_>, Refused> {
    let mut lines = Lines { rest: text, no: 0, line: &[] };

    lines.next()?;
    match lines.value("evt ") {
        Some("1") => {}
        // nothing after this line can be judged by version 1's rules
        Some(v) if is_decimal(v) => return Err(Refused::Unknown(format!("event version {}", short(v)))),
        _ => return malformed("line 1: wants `evt 1`"),
    }

    // An unknown algorithm is only the answer if nothing is malformed: the lines are version 1's
    // whatever the algorithm
    let mut unknown = None;

    lines.next()?;
    let mut ntwk = None;
    if lines.value("ntwk ").is_some() {
        ntwk = Some(lines.named("ntwk ", ID, &mut unknown)?);
        lines.next()?;
    }
    let author = lines.named("author ", KEY, &mut unknown)?;
    lines.next()?;
    let mut parents: Vec<String> = Vec::new();
    while lines.value("parent ").is_some() {
        let p = lines.named("parent ", ID, &mut unknown)?;
        match parents.last() {
            Some(last) if *last == p => return malformed(format!("line {}: a parent named twice", lines.no)),
            Some(last) if *last > p => return malformed(format!("line {}: parents out of order", lines.no)),
            _ => parents.push(p),
        }
        lines.next()?;
    }
    let Some(len) = lines.value("body ") else {
        return malformed(format!("line {}: wants `body <len>`: the lines are evt, ntwk, author, parents, body", lines.no));
    };
    if !is_decimal(len) {
        return malformed(format!("line {}: a length is decimal, with no leading zeros", lines.no));
    }
    let body = lines.rest;
    if len.parse() != Ok(body.len()) {
        return malformed(format!("body says {} bytes, {} follow", short(len), body.len()));
    }

    match (&ntwk, parents.is_empty()) {
        (None, false) => return malformed("parents but no ntwk line: only a genesis has none, and it has no parents"),
        (Some(_), true) => return malformed("a ntwk line but no parents: only a genesis has none, and it has no ntwk line"),
        _ => {}
    }
    match unknown {
        Some(what) => Err(Refused::Unknown(what)),
        None => Ok(Event { id: id_of(text), ntwk, author, parents, body }),
    }
}

/// The text of an event. Parents are a set: given in any order, written in the one they have
pub fn encode(ntwk: Option<&str>, author: &str, parents: &[String], body: &[u8]) -> Result<Vec<u8>, Refused> {
    let mut parents: Vec<&String> = parents.iter().collect();
    parents.sort();
    parents.dedup();
    let mut head = "evt 1\n".to_string();
    if let Some(n) = ntwk {
        head.push_str(&format!("ntwk {}\n", n));
    }
    head.push_str(&format!("author {}\n", author));
    for p in parents {
        head.push_str(&format!("parent {}\n", p));
    }
    head.push_str(&format!("body {}\n", body.len()));
    let mut text = head.into_bytes();
    text.extend_from_slice(body);
    parse(&text)?;
    Ok(text)
}

/// The id of an event with this text
pub fn id_of(text: &[u8]) -> String {
    format!("{}:{}", ID, hex(&Sha256::digest(text)))
}

/// What an event's author signs, by its id. Not the bare id, which looks like any other sha256 ref
pub fn to_sign(id: &str) -> String {
    format!("evt-sig {}", id)
}

/// `sha256:` and 64 lowercase hex
pub fn is_id(s: &str) -> bool {
    hex_of_id(s).is_some()
}

/// An id's 64 hex, without the name of its algorithm
pub fn hex_of_id(id: &str) -> Option<&str> {
    hex64(id, ID)
}

/// The id with this hex
pub fn id_from_hex(hex: &str) -> String {
    format!("{}:{}", ID, hex)
}

/// A key's 64 hex, without the name of its algorithm
pub fn hex_of_key(key: &str) -> Option<&str> {
    hex64(key, KEY)
}

/// The key with this hex
pub fn key_from_hex(hex: &str) -> String {
    format!("{}:{}", KEY, hex)
}

/// An ed25519 key's bytes
pub fn key_bytes(key: &str) -> Option<[u8; 32]> {
    let h = hex_of_key(key)?.as_bytes();
    let n = |c: u8| if c.is_ascii_digit() { c - b'0' } else { c - b'a' + 10 };
    let mut out = [0u8; 32];
    for (b, p) in out.iter_mut().zip(h.chunks(2)) {
        *b = n(p[0]) << 4 | n(p[1]);
    }
    Some(out)
}

// ── inside ──────────────────────────────────────────────────────────────────

/// The lines before the body, one at a time
struct Lines<'a> {
    rest: &'a [u8],
    no: usize,
    line: &'a [u8],
}

impl<'a> Lines<'a> {
    fn next(&mut self) -> Result<(), Refused> {
        self.no += 1;
        let Some(end) = self.rest.iter().position(|&b| b == b'\n') else {
            return malformed(format!("line {}: no LF: an event cut off before its body", self.no));
        };
        self.line = &self.rest[..end];
        self.rest = &self.rest[end + 1..];
        Ok(())
    }

    /// What follows `word` on this line, if the line starts with it
    fn value(&self, word: &str) -> Option<&'a str> {
        core::str::from_utf8(self.line.strip_prefix(word.as_bytes())?).ok()
    }

    /// The id or key on this line, which `algorithm` must have made. Another algorithm's is noted
    /// in `unknown`, the first one there is
    fn named(&self, word: &str, algorithm: &str, unknown: &mut Option<String>) -> Result<String, Refused> {
        let v = self.value(word).unwrap_or("");
        if hex64(v, algorithm).is_none() {
            match v.split_once(':') {
                Some((name, value)) if name != algorithm && is_name(name) && !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic()) => {
                    unknown.get_or_insert_with(|| format!("line {}: algorithm {}", self.no, short(name)));
                }
                _ => return malformed(format!("line {}: wants `{}{}:<64 lowercase hex>`", self.no, word, algorithm)),
            }
        }
        Ok(v.to_string())
    }
}

/// The hex of `<algorithm>:<64 lowercase hex>`
fn hex64<'a>(s: &'a str, algorithm: &str) -> Option<&'a str> {
    let h = s.strip_prefix(algorithm)?.strip_prefix(':')?;
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(h)
}

/// Could this name an algorithm? Lowercase letters, digits and dashes
fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_decimal(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

/// Enough of an ASCII word for an error to name it
fn short(s: &str) -> &str {
    &s[..s.len().min(32)]
}

fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}
