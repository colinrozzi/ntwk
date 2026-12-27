//! A vouch: a person's word that a node is theirs, as an event (docs/NODE-KEYS.md).
//!
//! Every node has a key of its own, which says nothing of whose node it is. The person's key does: it
//! signs a genesis whose body names the node's key.
//!
//! ```text
//! evt 1
//! author <the person's key>
//! body <len>
//! kind node
//! key <the node's key>
//! ```
//!
//! Nothing in it varies, so a person's vouch for a node is one event however often it's written, and
//! whoever knows both keys knows its id. This file says whether an event reads as one; its signature
//! is checked like any event's.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{encode, hex_of_key, Event, Refused};

/// The text of a person's vouch for a node, by their keys
pub fn vouch(person: &str, node: &str) -> Result<Vec<u8>, Refused> {
    if hex_of_key(node).is_none() {
        return Err(Refused::Malformed("a vouch names a node's key: `ed25519:<64 lowercase hex>`".to_string()));
    }
    encode(None, person, &[], format!("kind node\nkey {}\n", node).as_bytes())
}

/// The node's key an event vouches for, if it's a vouch: its author is the person
pub fn vouched(event: &Event) -> Option<String> {
    if event.ntwk.is_some() {
        return None;
    }
    let node = core::str::from_utf8(event.body).ok()?.strip_prefix("kind node\nkey ")?.strip_suffix('\n')?;
    hex_of_key(node).map(|_| node.to_string())
}
