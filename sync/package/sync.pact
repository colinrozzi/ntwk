// ntwk-sync as a package (../src/lib.rs says what the protocol does). It does no I/O and imports
// nothing from the host: link it into an actor, which owns the connections, hands it what arrives
// and sends what it answers, and provides ntwk:sync/app: its key, its node and its policy. An
// event's id is its bare 64 hex here, without `sha256:`; so is a key. The key the app is asked about
// is whose the peer is: the person who vouches for the key it proved, or that key if nobody does.

record send {
    conn: string,
    data: list<u8>,
}

record close {
    conn: string,
    why: string,
}

// a frame that isn't the protocol's: the app's own
record frame {
    conn: string,
    // whether the peer had proved its key when it said this. On an encrypted connection, always
    proved: bool,
    data: list<u8>,
}

// what to do after a call: bytes to send, connections to close, and the frames that are the app's
record out {
    send: list<send>,
    close: list<close>,
    frames: list<frame>,
}

record peer {
    conn: string,
    // whose it is, once it proved its key: the person who vouches for it, or the key itself
    key: option<string>,
    initiator: bool,
    // the scopes active on the connection
    scopes: list<string>,
    encrypted: bool,
}

// an event the node stored, and the scopes it belongs to
record stored-event {
    id: string,
    scopes: list<string>,
}

record fingerprint {
    sum: string,
    count: u64,
}

record event-file {
    id: string,
    // the 64-byte signature, then the text
    file: list<u8>,
}

imports {
    // what the protocol needs of the app it runs for
    ntwk:sync/app {
        // the key this side proves itself with (64 hex), a signature by it, a fresh nonce (hex), and 32 fresh
        // random bytes, which an encrypted connection's key is made of
        key: func() -> string,
        sign: func(data: list<u8>) -> result<list<u8>, string>,
        nonce: func() -> string,
        random: func() -> result<list<u8>, string>,
        // may a peer with this key connect; the scopes this side syncs with it; a peer offered a
        // scope this side doesn't: take it up? (then offer must include it). A ntwk's scope is its id's
        // 64 hex, without the sha256:, as event ids are here
        knows: func(key: string) -> bool,
        offer: func(key: string) -> list<string>,
        take-up: func(key: string, scope: string) -> bool,
        // a scope's ids under a hex prefix ("" for all), sorted; for each prefix, their sum mod
        // 2^256 and count; of these ids, those in any of these scopes; an event text's scopes
        ids: func(scope: string, prefix: string) -> list<string>,
        fingerprints: func(scope: string, prefixes: list<string>) -> list<fingerprint>,
        in-scopes: func(scopes: list<string>, ids: list<string>) -> list<string>,
        scopes-of: func(text: list<u8>) -> list<string>,
        // the node: the events it holds of these ids; admit one, answering its id
        get: func(ids: list<string>) -> list<event-file>,
        admit: func(file: list<u8>) -> result<string, string>,
    }
}

exports {
    // the keys (64 hex) of the nodes that may connect here encrypted: these and no others, from now on. One
    // that's connected so with another is closed
    ntwk:sync/protocol.allow: func(keys: list<string>) -> out,
    // a connection opened, by this side (initiator) or the other. Connecting, expect has the keys (64 hex) the
    // node there may have, and it's encrypted; none, and it's plain. Accepting, the peer's first bytes say which
    ntwk:sync/protocol.open: func(conn: string, initiator: bool, expect: list<string>) -> out,
    ntwk:sync/protocol.closed: func(conn: string) -> bool,
    // bytes arrived on a connection. If sending what this or another answers fails, part of a frame may
    // have gone: close that connection, and say so (closed)
    ntwk:sync/protocol.receive: func(conn: string, data: list<u8>) -> out,
    // the app's own frames (`<length>\n<payload>`, its first word none of the protocol's), as they go on the wire:
    // send them at once, in the order they were sealed. An error for a peer that hasn't proved its key, if
    // the connection is encrypted
    ntwk:sync/protocol.seal: func(conn: string, data: list<u8>) -> result<list<u8>, string>,
    // the node stored these: push them
    ntwk:sync/protocol.stored: func(events: list<stored-event>) -> out,
    // the app's policy changed: subscribe each connection to what it now syncs
    ntwk:sync/protocol.refresh: func() -> out,
    ntwk:sync/protocol.peers: func() -> list<peer>,

    // once, before the first open, for a node with a key of its own: its person's vouch for the key
    // that ntwk:sync/app answers, an event file (ntwk:client/identity.vouch makes it)
    ntwk:sync/identity.vouch: func(file: list<u8>) -> result<_, string>,
}
