//! An accepting ntwk: what a state machine accepted of its input, as events (README.md).
//!
//! Its genesis says which ntwk it's of and by which rules, and each event after it accepts one of the
//! input's. All are signed by the node that ran the rules.
//!
//! ```text
//! evt 1                            evt 1
//! author <the node's key>          ntwk <that genesis>
//! body <len>                       author <the node's key>
//! kind accepting                   parent <the event>
//! input <the input ntwk>           parent <the accept of each accepted event it follows>
//! rules <their name and version>   body <len>
//!                                  kind accept
//!                                  event <the event>
//! ```
//!
//! Nothing else is in them, so what a node writes follows from its key, the rules and the input alone:
//! written again, in whatever order, they're the same events.
//!
//! `package/` is this as a packr package, which writes them.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use ntwk_event::{encode, is_id, Event, Refused};

/// The text of the genesis of a node's accepting ntwk, of this input by these rules. The rules' name says
/// their version too: ones that accept something else are others, with an output of their own
pub fn accepting(node: &str, input: &str, rules: &str) -> Result<Vec<u8>, Refused> {
    if !is_id(input) {
        return Err(Refused::Malformed("an accepting ntwk names its input: `sha256:<64 lowercase hex>`".to_string()));
    }
    if !is_line(rules) {
        return Err(Refused::Malformed("the rules' name is one line, and not empty".to_string()));
    }
    encode(None, node, &[], format!("kind accepting\ninput {}\nrules {}\n", input, rules).as_bytes())
}

/// The text of the accept of an event, in the accepting ntwk `output`. `follows`: the accepts of the
/// accepted events it follows, its parents or, for one that was rejected, that one's nearest ancestors
/// that weren't. With none, it follows the output's genesis
pub fn accept(node: &str, output: &str, event: &str, follows: &[String]) -> Result<Vec<u8>, Refused> {
    let mut parents = follows.to_vec();
    if parents.is_empty() {
        parents.push(output.to_string());
    }
    parents.push(event.to_string());
    encode(Some(output), node, &parents, format!("kind accept\nevent {}\n", event).as_bytes())
}

/// The input and the rules an accepting ntwk is of, if this is the genesis of one
pub fn accepting_of(event: &Event) -> Option<(String, String)> {
    if event.ntwk.is_some() {
        return None;
    }
    let (input, rules) = core::str::from_utf8(event.body).ok()?.strip_prefix("kind accepting\ninput ")?.strip_suffix('\n')?.split_once("\nrules ")?;
    (is_id(input) && is_line(rules)).then(|| (input.to_string(), rules.to_string()))
}

/// The event an accept accepts, if this is one. Its other parents are in its own ntwk: they're the ones
/// a reader waits for, as this one is elsewhere
pub fn accepted(event: &Event) -> Option<String> {
    event.ntwk.as_ref()?;
    let id = core::str::from_utf8(event.body).ok()?.strip_prefix("kind accept\nevent ")?.strip_suffix('\n')?;
    event.parents.iter().find(|p| *p == id).cloned()
}

fn is_line(s: &str) -> bool {
    !s.is_empty() && !s.contains(['\n', '\r'])
}
