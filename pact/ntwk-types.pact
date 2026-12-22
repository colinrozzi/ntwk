// ntwk's core interface: the node (docs/CORE.md 3.8): a store of signed events that tells its
// clients when it grows. Two interfaces:
//
//   ntwk-node      what the node exports: every app, and every app that syncs, calls these
//   ntwk-watcher   what a client exports to be told when the node stores events
//
// The node reads only an event's core (author, sm, parents) and checks its signature and id. It
// never reads a body. Who may touch which state machine is the node's grants, per calling actor
// (docs/CORE.md 7, question 6); a call outside them answers not-granted.

interface ntwk-types {
    @package: string = "ntwk:core"

    // sha256 of an event's text, 64 lowercase hex
    type event-id = string

    // a state machine is named by its genesis's id
    type sm-id = event-id

    // an ed25519 public key, 64 lowercase hex
    type key = string

    // the node's local log position: every stored event gets the next one. It orders nothing in any
    // state machine and means nothing on another machine; it only lets a client resume (list, watch)
    type pos = u64

    // a signed event as it travels: the signature over its id, and its text
    // (ntwk 1 / author / sm / parent... / body <len> / ...). Bytes, not a string: the id is the
    // sha256 of these exact bytes, and a body need not be UTF-8
    record signed-event {
        sig: list<u8>,
        text: list<u8>,
    }

    // the core the node read from an event's text, so a client needn't parse it to route it
    record event-core {
        id: event-id,
        author: key,
        // none on a genesis: its own id names the state machine
        sm: option<sm-id>,
        parents: list<event-id>,
    }

    // one stored event, as list and watch report it
    record stored {
        pos: pos,
        core: event-core,
    }

    // one page of a list
    record page {
        entries: list<stored>,
        // true while more follow: call again after the last entry's pos
        more: bool,
    }

    variant admit-error {
        // the text isn't an event: which line, and why
        malformed(string),
        // the signature isn't the author's over the id
        bad-signature,
        // the caller may not admit to this state machine
        not-granted(sm-id),
        // over the node's size limit for one event, in bytes
        too-large(u64),
    }

    variant node-error {
        not-granted(sm-id),
        // a watch id the node doesn't have (never made, or ended)
        no-such-watch(string),
        // anything else, said in words
        failed(string),
    }

    record admitted {
        core: event-core,
        // false when the node held it already: a repeat is a no-op that succeeds
        new: bool,
        // where it is in the local log (its first pos, for a repeat)
        pos: pos,
    }
}
