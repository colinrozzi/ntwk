// ntwk's core interface: the node (docs/CORE.md 3.8): a store of signed events that tells its
// clients when it grows:
//
//   ntwk-node      what the node exports: every app, and every app that syncs, calls these
//
// The node reads only an event's core (ntwk, author, parents) and checks its encoding, id and
// signature, from the event alone (docs/proposals/NTWKS.md). It never reads a body, or asks for an
// event's parents. Who may touch which ntwk is the node's grants, per calling actor
// (docs/CORE.md 7, question 6); a call outside them answers not-granted.

interface ntwk-types {
    @package: string = "ntwk:core"

    // the hash of an event's text: `sha256:` and 64 lowercase hex
    type event-id = string

    // a ntwk is named by its genesis's id
    type ntwk-id = event-id

    // a public key: `ed25519:` and 64 lowercase hex
    type key = string

    // the node's local log position: every stored event gets the next one. It orders nothing in any
    // ntwk and means nothing on another machine; it only lets a client resume (list, watch)
    type pos = u64

    // a signed event as it travels: the signature over `evt-sig <id>`, and its
    // text (evt 1 / ntwk / author / parent... / body <len> / ...). Bytes, not a string: the id is the
    // sha256 of these exact bytes, and a body need not be UTF-8
    record signed-event {
        sig: list<u8>,
        text: list<u8>,
    }

    // the core the node read from an event's text, so a client needn't parse it to route it
    record event-core {
        id: event-id,
        // none on a genesis: its own id names the ntwk
        ntwk: option<ntwk-id>,
        author: key,
        parents: list<event-id>,
    }

    // one stored event, as list and news report it
    record stored {
        pos: pos,
        core: event-core,
    }

    // one page of a list, or of a watch's news
    record page {
        entries: list<stored>,
        // true while more follow, after the last entry's pos
        more: bool,
    }

    // the node's own key: the keys handler's name for it, and its public half
    record node-key {
        name: string,
        key: key,
    }

    variant admit-error {
        // the text isn't an event: which line, and why
        malformed(string),
        // the signature isn't the author's over `evt-sig <id>`
        bad-signature,
        // the caller may not admit to this ntwk
        not-granted(ntwk-id),
        // over the node's size limit for one event, in bytes
        too-large(u64),
        // a version or an algorithm this node doesn't know: which. Not malformed: a newer node may
        // take it
        unknown(string),
    }

    variant node-error {
        not-granted(ntwk-id),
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
