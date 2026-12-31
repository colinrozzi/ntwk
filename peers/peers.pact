// ntwk-peers: the connections of an actor that syncs. It connects to its peers and stays connected, takes
// connections in, and does what ntwk-sync answers: send, or drop. Link it, with ntwk-sync, into an actor with
// the tcp handler, whose entry then uses neither itself. Theater calls an actor's entry, so the entry hands on the
// tcp-client calls it gets.
//
// Links are checked on a whole interface's hash: one more function here, and every actor that takes this
// version has to declare it and be built again.

record send {
    conn: string,
    data: list<u8>,
}

record close {
    conn: string,
    why: string,
}

record out {
    send: list<send>,
    close: list<close>,
}

// an event the node stored, and the scopes it belongs to
record stored-event {
    id: string,
    scopes: list<string>,
}

record peer {
    conn: string,
    // whose it is, once it proved its key: the person who vouches for it, or the key itself
    key: option<string>,
    initiator: bool,
    // the scopes active on the connection
    scopes: list<string>,
}

// what a call did
record done {
    // how many messages it sent
    sent: u32,
    // the connections it dropped, for an app that keeps something by connection: they're gone, on-close or not
    dropped: list<string>,
}

// a peer to stay connected to
record address {
    address: string,
    // its connection, or the first connect to it while that's under way, as in peers
    conn: option<string>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/tcp {
        connect-async: func(address: string) -> result<string, string>,
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        set-write-timeout: func(timeout-ms: u64) -> result<_, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
    ntwk:sync/protocol {
        open: func(conn: string, initiator: bool) -> out,
        closed: func(conn: string) -> bool,
        receive: func(conn: string, data: list<u8>) -> out,
        stored: func(events: list<stored-event>) -> out,
        refresh: func() -> out,
        peers: func() -> list<peer>,
    }
}

exports {
    // once, before the rest: where to listen
    ntwk:peers/connections.setup: func(listen: string) -> result<_, string>,
    // stay connected to this address. It answers before it's connected
    ntwk:peers/connections.add-peer: func(address: string) -> bool,
    // start connecting to those it isn't connected to: every few seconds
    ntwk:peers/connections.tick: func() -> bool,
    ntwk:peers/connections.addresses: func() -> list<address>,
    // every connection there is, whichever side made it: ntwk:sync/protocol's peers. And each address whose first
    // connect is under way, as a peer with no key yet: so none at all means there's no one to wait for, though
    // add-peer doesn't wait. One that didn't answer isn't here while it's tried again
    ntwk:peers/connections.peers: func() -> list<peer>,

    // tcp-client's calls, handed on: handle-connection, on-connect, on-data, on-close. An error is for the
    // entry to answer Theater with, which closes the connection: it's gone here already. A connection handed
    // over (handle-connection-transfer) is the app's to refuse, with drop
    ntwk:peers/connections.accepted: func(conn: string) -> result<done, string>,
    ntwk:peers/connections.connected: func(conn: string, outcome: result<_, string>) -> result<done, string>,
    ntwk:peers/connections.received: func(conn: string, data: list<u8>) -> done,
    ntwk:peers/connections.closed: func(conn: string) -> bool,

    // ntwk:sync/protocol's, with what it answers done
    ntwk:peers/connections.stored: func(events: list<stored-event>) -> done,
    ntwk:peers/connections.refresh: func() -> done,

    // for an app with something of its own to say, or a reason of its own to drop a connection
    ntwk:peers/connections.send: func(conn: string, data: list<u8>) -> done,
    ntwk:peers/connections.drop: func(conn: string, why: string) -> done,
}
