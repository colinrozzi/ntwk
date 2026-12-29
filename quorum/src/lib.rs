//! The quorum rule: an event is final once a threshold of member nodes have accepted it
//! (../docs/proposals/QUORUM.md).
//!
//! The app's ntwk names the members in its genesis, by their nodes' keys, among its body's first lines:
//!
//! ```text
//! quorum 2
//! member ed25519:<64 hex>
//! member ed25519:<64 hex>
//! member ed25519:<64 hex>
//! ```
//!
//! Each member writes an accepting ntwk of the app's ntwk (ntwk-accepting). [`Quorum`] takes those accepts, in any
//! order, and says what's final. Which of them a member writes is the app's rules' to say. What's final is
//! written as an accepting ntwk too, by whoever works it out, with rules named [`quorum_rules`] and
//! an accept for each final event:
//!
//! ```text
//! evt 1
//! ntwk <that genesis>
//! author <the node's key>
//! parent <a member's accept>       exactly as many as the threshold
//! body <len>
//! kind accept
//! event <the event>
//! ```
//!
//! No I/O here: `package/` is this as a packr package, which reads the accepts from a node and writes the rest.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use ntwk_accepting::{accepted, accepting};
use ntwk_event::{encode, hex_of_key, id_of, is_id, Event, Refused};

/// Who has to agree, as a genesis names them
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Members {
    /// how many: more than half, or two rivals could both be final
    pub threshold: usize,
    /// their nodes' keys
    pub nodes: Vec<String>,
}

/// The members a genesis's body names, up to its first blank line, if it names any. Ones that couldn't be a
/// quorum are refused
pub fn members(body: &[u8]) -> Result<Option<Members>, Refused> {
    let Ok(body) = core::str::from_utf8(body) else { return Ok(None) };
    let refused = |why: &str| Err(Refused::Malformed(why.to_string()));
    let (mut threshold, mut nodes) = (None, Vec::new());
    for line in body.split('\n').take_while(|l| !l.is_empty()) {
        if let Some(k) = line.strip_prefix("quorum ") {
            let Some(k) = k.parse::<usize>().ok().filter(|n| n.to_string() == k) else { return refused("a quorum is a number of members") };
            if threshold.replace(k).is_some() {
                return refused("a quorum is said once");
            }
        } else if let Some(node) = line.strip_prefix("member ") {
            if hex_of_key(node).is_none() {
                return refused("a member is a node's key: `ed25519:<64 lowercase hex>`");
            }
            if nodes.iter().any(|n| n == node) {
                return refused("a member is named once");
            }
            nodes.push(node.to_string());
        }
    }
    match threshold {
        None if nodes.is_empty() => Ok(None),
        None => refused("members, but no quorum: how many of them have to agree?"),
        Some(k) if k > nodes.len() || k <= nodes.len() / 2 => Err(Refused::Malformed(format!("a quorum is more than half of its members, and at most all: {} of {} isn't", k, nodes.len()))),
        Some(threshold) => Ok(Some(Members { threshold, nodes })),
    }
}

/// What the members' accepts, by one app's rules, come to. It depends on which it was given, never on the order,
/// but for which of them [`Quorum::proof`] answers
pub struct Quorum {
    threshold: usize,
    /// each member's key, and its accepting ntwk
    members: Vec<(String, String)>,
    /// by event: each member that accepted it, by its place among them, and its accept
    accepts: BTreeMap<String, BTreeMap<usize, String>>,
}

impl Quorum {
    /// These members, of this ntwk, by the app's rules: their name says which accepting ntwks are read
    pub fn new(members: &Members, input: &str, rules: &str) -> Result<Quorum, Refused> {
        let output = |node: &String| Ok((node.clone(), id_of(&accepting(node, input, rules)?)));
        Ok(Quorum { threshold: members.threshold, members: members.nodes.iter().map(output).collect::<Result<_, _>>()?, accepts: BTreeMap::new() })
    }

    /// The members' accepting ntwks, in the members' order: what has to be here for this to say anything
    pub fn outputs(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|(_, o)| o.as_str())
    }

    /// Take in an event of one of those. Answers the event it makes final, once. Anything but a member's accept
    /// in its own output is passed over: anyone can write an event in any ntwk
    pub fn take(&mut self, e: &Event) -> Option<String> {
        let event = accepted(e)?;
        let n = self.members.iter().position(|(key, output)| *key == e.author && Some(output) == e.ntwk.as_ref())?;
        let by = self.accepts.entry(event.clone()).or_default();
        let new = by.insert(n, e.id.clone()).is_none();
        (new && by.len() == self.threshold).then_some(event)
    }

    /// The member accepts that make an event final, as many as the threshold: the parents of its consensus accept
    pub fn proof(&self, event: &str) -> Option<Vec<String>> {
        let by = self.accepts.get(event).filter(|by| by.len() >= self.threshold)?;
        Some(by.values().take(self.threshold).cloned().collect())
    }

    /// The final events, by id
    pub fn finals(&self) -> impl Iterator<Item = &String> {
        self.accepts.iter().filter(|(_, by)| by.len() >= self.threshold).map(|(event, _)| event)
    }
}

/// The name of the quorum rule over an app's rules, with its version: what a consensus ntwk's genesis
/// ([`accepting`]) says its rules are. Its input is the app's ntwk, whose genesis names the members
pub fn quorum_rules(rules: &str) -> String {
    format!("quorum 1 of {}", rules)
}

/// The text of the consensus accept of an event, in the consensus ntwk `output`. `proof`: the member accepts that
/// make it final, which are its parents, and all of them
pub fn settle(node: &str, output: &str, event: &str, proof: &[String]) -> Result<Vec<u8>, Refused> {
    encode(Some(output), node, proof, format!("kind accept\nevent {}\n", event).as_bytes())
}

/// The event a consensus accept accepts, if this reads as one. Its parents are all in other ntwks, and that
/// event isn't among them, as it is for one node's accept ([`accepted`])
pub fn settled(event: &Event) -> Option<String> {
    event.ntwk.as_ref()?;
    let id = core::str::from_utf8(event.body).ok()?.strip_prefix("kind accept\nevent ")?.strip_suffix('\n')?;
    (is_id(id) && !event.parents.iter().any(|p| p == id)).then(|| id.to_string())
}
